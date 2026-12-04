//! Link rewriting on a rename or move with `update_links` (P1-08a; document-model.md,
//! "Links and renames", rule L1; link-resolution.md, "Rewriting links").
//!
//! The rename's flow calls [`rewrite_links`] before it writes the rename: each note whose
//! links need it gets one transaction of whole-segment replacements in its document, with
//! origin `local`, made by the core's client in that document. The returned rows are
//! committed in the same private-state transaction as the rename's vault-document commit,
//! whose register lists the rewrites in `rw`. Nothing is written before that commit, so a
//! crash leaves the rename and its rewrites together or neither (decision 16), and the
//! sessions and the index see the rewrites only once they are stored.
//!
//! P1-08c adds the journal's spans (the rename's flow stores them with the rename), the
//! carry-forward of this device's waiting rewrites of the moved files, and the guard on
//! links that hold a rewrite made for another file; L3 itself is in `mend`.

use core::ops::Range;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use yrs::{Any, ClientID, ReadTxn, Transact};

use super::VaultInner;
use super::journal::{Kept, Span};
use super::mend;
use super::model::Model;
use super::outside::{has_doc, not_editable};
use super::persist::{self, Commit, Row, Source};
use crate::api::{FileId, FileKind, VaultPath};
use crate::error::{Error, Result};
use crate::index::name_key;
use crate::links::{LinkIndex, Relinker, TextEdit, link_at, named, names, remap};
use crate::model::client::text_of;
use crate::model::text::{self, Op, Tag};
use crate::model::utf16_len;
use crate::model::vaultdoc::{By, Entry as Renamed, Reg, Rewrites, rewrites_any, rewrites_of};

/// One file of a move: its id, its path before and its path after.
pub(crate) type Move = (FileId, VaultPath, VaultPath);

/// The visible files under the folder `from`, each with where it goes when the folder
/// becomes `to`.
pub(crate) fn folder_moves(m: &Model, from: &VaultPath, to: &VaultPath) -> Result<Vec<Move>> {
    let prefix = format!("{}/", from.as_str());
    m.vault
        .view
        .files
        .iter()
        .filter_map(|(id, path)| {
            let rest = path.as_str().strip_prefix(&prefix)?;
            Some(to.join(rest).map(|new| (*id, path.clone(), new)))
        })
        .collect()
}

/// The notes whose index rows hold a link under one of `keys`. `None` when the index
/// cannot say (not built yet, or the query failed): every note is then looked at.
async fn indexed(
    cx: &Arc<VaultInner>,
    m: &Model,
    keys: BTreeSet<String>,
) -> Option<BTreeSet<FileId>> {
    if !m.track.index_built {
        return None;
    }
    let index = cx.index.clone();
    let ids = crate::env::blocking(cx.env(), move || {
        index.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT DISTINCT file.file_id FROM link JOIN file ON file.id = link.note
                 WHERE link.key = ?1",
            )?;
            let mut out = Vec::new();
            for key in &keys {
                for id in stmt.query_map([key], |r| r.get::<_, String>(0))? {
                    out.push(id?);
                }
            }
            Ok(out)
        })
    })
    .await
    .ok()?
    .ok()?;
    let mut out: BTreeSet<FileId> = ids.iter().filter_map(|s| FileId::parse(s).ok()).collect();
    // Rows not brought up to date yet may be stale: those notes are looked at too.
    out.extend(m.track.index_pending.iter().copied());
    Some(out)
}

/// The notes that may hold a link the move changes: those with a link under the old or
/// new name of a moved file (the index's `key`), and the moved notes themselves, whose
/// links read from a new folder.
async fn candidates(cx: &Arc<VaultInner>, m: &Model, moves: &[Move]) -> BTreeSet<FileId> {
    let mut keys: BTreeSet<String> = moves
        .iter()
        .flat_map(|(_, old, new)| [name_key(old), name_key(new)])
        .collect();
    // `[[..]]` names a folder's note by the folder's name; its key is `..`.
    keys.extend([".".to_owned(), "..".to_owned()]);
    let mut out = match indexed(cx, m, keys).await {
        Some(ids) => ids,
        None => m.vault.view.files.keys().copied().collect(),
    };
    out.extend(moves.iter().map(|(id, _, _)| *id));
    out.retain(|id| has_doc(m, *id) && m.vault.view.files.get(id).is_some_and(VaultPath::is_note));
    out
}

/// The texts of `ids`: from the loaded document, else decoded from state without keeping
/// the document. A note whose text cannot be read is warned about and left out.
async fn texts(m: &mut Model, ids: &BTreeSet<FileId>) -> Result<Vec<(FileId, String)>> {
    let mut out = Vec::with_capacity(ids.len());
    let mut load = Vec::new();
    for id in ids {
        match m.notes.get(id) {
            Some(note) => out.push((*id, text_of(&note.doc))),
            None => load.push(*id),
        }
    }
    if !load.is_empty() {
        let decoded = m
            .state
            .read(move |conn| {
                let mut updates = persist::load_note_updates(conn, &load)?;
                let out: Vec<(FileId, Option<Result<String>>)> = load
                    .iter()
                    .map(|id| (*id, updates.remove(id).map(|u| super::indexing::decode(&u))))
                    .collect();
                Ok::<_, Error>(out)
            })
            .await?;
        for (id, text) in decoded {
            match text {
                Some(Ok(text)) => out.push((id, text)),
                Some(Err(error)) => m.track.warnings.push(error),
                None => {}
            }
        }
    }
    out.sort_by_key(|(id, _)| *id);
    Ok(out)
}

/// The diff ops that make `edits` on `text`: kept text, then each removal and insertion.
fn ops(text: &str, edits: &[TextEdit]) -> Vec<Op> {
    let mut out = Vec::new();
    let mut at = 0;
    for edit in edits {
        for (tag, part) in [
            (Tag::Equal, text[at..edit.start].to_owned()),
            (Tag::Remove, text[edit.start..edit.end].to_owned()),
            (Tag::Insert, edit.text.clone()),
        ] {
            if !part.is_empty() {
                out.push(Op { tag, text: part });
            }
        }
        at = edit.end;
    }
    out
}

/// What one note's edits made: the commit, the text after, the core's client in the
/// note's document with the clocks the transaction used, and each inserted text.
pub(crate) struct Made {
    pub(crate) commit: Option<Commit>,
    pub(crate) text: String,
    pub(crate) client: u64,
    pub(crate) clocks: (u32, u32),
    pub(crate) inserted: Vec<Inserted>,
}

/// One edit's inserted text: the edit, by its index in the edits given, the bytes of the
/// text after that it is, and its ids (the client's clocks `from..to`).
pub(crate) struct Inserted {
    pub(crate) edit: usize,
    pub(crate) range: Range<usize>,
    pub(crate) from: u32,
    pub(crate) to: u32,
}

/// Makes `edits` (sorted, apart) on the note `id`, whose text is `text`, in one
/// transaction with `source`, in memory; the caller commits the commit.
pub(crate) async fn apply_edits(
    m: &mut Model,
    id: FileId,
    text: &str,
    edits: &[TextEdit],
    source: Source,
) -> Result<Made> {
    let ops = ops(text, edits);
    let client = m.note(id).await?.doc.client_id();
    let (clocks, commit) = m
        .change_note(id, source, |t, txn| {
            let from = txn.state_vector().get(&client);
            text::apply(t, txn, &ops);
            (from, txn.state_vector().get(&client))
        })
        .await?;
    let mut after = String::with_capacity(text.len());
    let mut inserted = Vec::new();
    let mut clock = clocks.0;
    let mut at = 0;
    for (i, edit) in edits.iter().enumerate() {
        after.push_str(&text[at..edit.start]);
        let begin = after.len();
        after.push_str(&edit.text);
        at = edit.end;
        if !edit.text.is_empty() {
            let len = utf16_len(&edit.text);
            inserted.push(Inserted {
                edit: i,
                range: begin..after.len(),
                from: clock,
                to: clock + len,
            });
            clock += len;
        }
    }
    after.push_str(&text[at..]);
    if clock != clocks.1 {
        // Not the ids counted: no span is recorded.
        inserted.clear();
    }
    Ok(Made {
        commit,
        text: after,
        client: client.get(),
        clocks,
        inserted,
    })
}

/// What [`rewrite_links`] made: the rows to commit with the rename (the rewrites, and the
/// journal entries whose spans it carried forward), the `rw` value for the rename's
/// register, and the rename's journal spans.
#[derive(Default)]
pub(crate) struct Rewritten {
    pub(crate) rows: Vec<Row>,
    pub(crate) rw: Option<Any>,
    pub(crate) spans: Vec<Span>,
}

/// One of this device's journal spans whose file the move moves: its entry, the span,
/// and the file, with its path before the move and after.
struct Carry {
    key: String,
    span: Span,
    file: FileId,
    now: VaultPath,
    new: VaultPath,
}

/// The journal spans of the files that `moves` moves.
fn carries(m: &Model, moves: &[Move]) -> Vec<Carry> {
    let by_file: HashMap<FileId, (&VaultPath, &VaultPath)> =
        moves.iter().map(|(id, a, b)| (*id, (a, b))).collect();
    let mut out = Vec::new();
    for (key, entry) in &m.journal.entries {
        for span in &entry.spans {
            let file = m.vault.view.resolve(span.target);
            if let Some((now, new)) = by_file.get(&file) {
                out.push(Carry {
                    key: key.clone(),
                    span: span.clone(),
                    file,
                    now: (*now).clone(),
                    new: (*new).clone(),
                });
            }
        }
    }
    out
}

/// An edit the move adds for a carried span, with the link as the span's rewrite then
/// reads it and the byte of it where the new characters start.
struct Carried {
    carry: usize,
    edit: TextEdit,
    link: String,
    at: u32,
}

/// The carry-forward (P1-08c): in the note `id` (at `path`, text `text`), each of this
/// device's spans for a moved file that stands in a link that the move's own edits leave
/// alone and that does not name the file (a displaced rename waiting for L3, or a rename
/// whose loser's fix has not come) is rewritten as the move rewrites the link as that span
/// wrote it. One span per link.
fn carry_edits(
    m: &Model,
    mv: &Moving,
    id: FileId,
    path: &VaultPath,
    runs: &[mend::Run],
    text: &str,
    edits: &[TextEdit],
) -> Vec<Carried> {
    let view = &m.vault.view;
    let before = LinkIndex::new(view.files.values());
    let mut out: Vec<Carried> = Vec::new();
    let mut links: Vec<usize> = Vec::new();
    for (i, c) in mv.carries.iter().enumerate() {
        if view.written(c.span.note) != id {
            continue;
        }
        let Some(range) = mend::locate(runs, c.span.client, c.span.from, c.span.to) else {
            continue;
        };
        let Some(spot) = link_at(text, &range) else {
            continue;
        };
        let touched = edits
            .iter()
            .any(|e| e.start <= spot.path.end && spot.path.start <= e.end);
        if touched || links.contains(&spot.path.start) || names(&before, path, text, &spot, &c.now)
        {
            continue;
        }
        let then = &c.span.path;
        let put_back = mend::put_back(m, &c.now, then);
        let shifts: Vec<(VaultPath, VaultPath)> = mv
            .moves
            .iter()
            .filter(|(f, _, _)| *f != c.file)
            .map(|(_, a, b)| (a.clone(), b.clone()))
            .chain([(then.clone(), c.new.clone())])
            .collect();
        let relinker = Relinker::between(put_back.iter(), mv.after_paths.iter(), shifts);
        let from = if view.resolve(id) == c.file {
            then
        } else {
            path
        };
        let at = c.span.at as usize;
        let Some(edit) = remap(&relinker, from, text, &range, &c.span.link, at) else {
            continue;
        };
        let (Some(head), Some(tail)) = (
            c.span.link.get(..at + edit.start - range.start),
            c.span.link.get(at + edit.end - range.start..),
        ) else {
            continue;
        };
        links.push(spot.path.start);
        out.push(Carried {
            carry: i,
            link: format!("{head}{}{tail}", edit.text),
            at: u32::try_from(head.len()).unwrap_or(0),
            edit,
        });
    }
    out
}

/// The characters, by the document they are in, that a rewrite wrote to name a visible
/// file the move does not move (P1-08c): this device's journal spans, and the rewrites a
/// clash repair's register lists, with the name the repair moved its file away from. A
/// link that holds them was written for that file. When it names another file now (a
/// concurrent rename moved one of the two, or the repair's keeper took the name, and L3
/// has not mended it yet), the move leaves it alone. A register's own `rw` also lists
/// links to other files the rename rewrote, so only a repair's guards, and only a link
/// that names a file of the repaired-away name.
fn guarded(m: &Model, moves: &[Move]) -> BTreeMap<FileId, Vec<Guard>> {
    let going: BTreeSet<FileId> = moves.iter().map(|(id, _, _)| *id).collect();
    let view = &m.vault.view;
    let keep = |id: FileId| view.files.contains_key(&id) && !going.contains(&id);
    let mut out: BTreeMap<FileId, Vec<Guard>> = BTreeMap::new();
    for (id, rec) in &m.vault.snapshot.files {
        if !keep(*id) || rec.name.by != By::Repair {
            continue;
        }
        let was = unrepaired(&rec.name.value);
        for (note, range) in rec.name.rewrites() {
            out.entry(view.written(note)).or_default().push(Guard {
                file: *id,
                ids: mend::range32(range),
                was: Some(was.clone()),
            });
        }
    }
    for entry in m.journal.entries.values() {
        for s in &entry.spans {
            let file = view.resolve(s.target);
            if keep(file) {
                out.entry(view.written(s.note)).or_default().push(Guard {
                    file,
                    ids: (s.client, s.from, s.to),
                    was: None,
                });
            }
        }
        // A repair's rewrites, kept by the rename that replaced its name.
        let Renamed::File(id) = entry.renamed else {
            continue;
        };
        let file = view.resolve(id);
        if keep(file) {
            for k in &entry.kept {
                out.entry(view.written(k.note)).or_default().push(Guard {
                    file,
                    ids: (k.client, k.from, k.to),
                    was: Some(k.was.clone()),
                });
            }
        }
    }
    out
}

/// The rewrites a clash repair's name register lists, kept by a rename that replaces it
/// (P1-08c): the guard goes on keeping them through the rename's journal entry.
pub(super) fn kept_of(name: &Reg<String>) -> Vec<Kept> {
    if name.by != By::Repair {
        return Vec::new();
    }
    let was = unrepaired(&name.value);
    name.rewrites()
        .into_iter()
        .map(|(note, range)| {
            let (client, from, to) = mend::range32(range);
            Kept {
                note,
                client,
                from,
                to,
                was: was.clone(),
            }
        })
        .collect()
}

/// Characters a rewrite wrote for a file: the file, their ids, and for a repair's, the
/// name's stem before the repair, lower-cased.
struct Guard {
    file: FileId,
    ids: (u64, u32, u32),
    was: Option<String>,
}

/// The stem of a name a clash repair wrote, without its ` N` suffix, lower-cased.
fn unrepaired(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let stem = match stem.rsplit_once(' ') {
        Some((head, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => head,
        _ => stem,
    };
    stem.to_lowercase()
}

/// The stem of `path`'s file name, lower-cased.
fn stem_of(path: &VaultPath) -> String {
    let name = path.file_name();
    name.rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .to_lowercase()
}

/// The rewrites every register lists, by the document they are in (P1-08c). A note whose
/// listed rewrites have not all arrived here may read a link another rename rewrote, as
/// it was before: the rewrite waits for them.
fn listed(m: &Model) -> BTreeMap<FileId, Vec<(u64, u32, u32)>> {
    let snapshot = &m.vault.snapshot;
    let files = snapshot
        .files
        .values()
        .flat_map(|r| [&r.name.rw, &r.parent.rw]);
    let folders = snapshot
        .folders
        .values()
        .flat_map(|r| [&r.name.rw, &r.parent.rw]);
    let mut out: BTreeMap<FileId, Vec<(u64, u32, u32)>> = BTreeMap::new();
    for rw in files.chain(folders).flatten() {
        for (note, range) in rewrites_of(rw) {
            out.entry(m.vault.view.written(note))
                .or_default()
                .push(mend::range32(range));
        }
    }
    out
}

/// Makes, in memory, the link rewrites that `moves` need (L1) and returns their commits
/// with the `rw` value for the rename's register and the rename's journal spans; the
/// caller commits them in one transaction. Notes not visible (trashed, deleted) are never
/// touched; a note whose file is no longer UTF-8 (suspended) is skipped with a
/// `notEditable` warning. This device's journal spans for the moved files are carried
/// forward ([`carry_edits`]).
///
/// # Errors
///
/// [`Error::Busy`] (retryable) when a live note's document has not arrived yet: the
/// rewrite needs every note (L1); a failed state read.
pub(crate) async fn rewrite_links(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    moves: &[Move],
) -> Result<Rewritten> {
    let moves: Vec<Move> = moves.iter().filter(|(_, a, b)| a != b).cloned().collect();
    if moves.is_empty() {
        return Ok(Rewritten::default());
    }
    let waiting = m.vault.view.files.keys().any(|id| {
        m.vault.snapshot.files.get(id).is_some_and(|rec| {
            rec.kind == FileKind::Note && rec.blob.is_none() && !m.stored.contains(id)
        })
    });
    if waiting {
        return Err(Error::Busy);
    }
    let mv = Moving::new(m, moves);
    let mut ids = candidates(cx, m, &mv.moves).await;
    ids.extend(mv.carried_in.iter().copied());
    let mut plans = Vec::new();
    for (id, text) in texts(m, &ids).await? {
        let Some(path) = m.vault.view.files.get(&id).cloned() else {
            continue;
        };
        if mv.relinker.rewrite(&path, &text).edits.is_empty() && !mv.carried_in.contains(&id) {
            continue;
        }
        if m.files.get(&id).is_some_and(|r| r.suspended) {
            m.track.warnings.push(not_editable(id));
            continue;
        }
        plans.extend(plan_note(m, &mv, id, path).await?);
    }
    // Nothing is changed before every note is planned: a refusal leaves memory as it was.
    let mut out = Rewritten::default();
    let mut rw = Rewrites::new();
    let mut dropped: BTreeMap<String, Vec<Span>> = BTreeMap::new();
    for plan in plans {
        apply_plan(m, &mv, plan, &mut out, &mut rw, &mut dropped).await?;
    }
    // The carried spans' characters are gone: their entries no longer hold them.
    for (key, spans) in dropped {
        let Some(mut entry) = m.journal.entries.get(&key).cloned() else {
            continue;
        };
        entry.spans.retain(|s| !spans.contains(s));
        out.rows.push(if entry.is_empty() {
            Row::DropJournal(key)
        } else {
            Row::PutJournal(key, entry.to_bytes())
        });
    }
    out.rw = (!rw.is_empty()).then(|| rewrites_any(&rw));
    Ok(out)
}

/// What one move rewrites with: the files it moves, the relinker, the vault after it by
/// path, this device's journal spans it carries forward and the notes they are in, the
/// characters the guard keeps, and the rewrites the registers list.
struct Moving {
    moves: Vec<Move>,
    relinker: Relinker,
    after_ids: HashMap<VaultPath, FileId>,
    after_paths: Vec<VaultPath>,
    carries: Vec<Carry>,
    carried_in: BTreeSet<FileId>,
    guarded: BTreeMap<FileId, Vec<Guard>>,
    listed: BTreeMap<FileId, Vec<(u64, u32, u32)>>,
}

impl Moving {
    fn new(m: &Model, moves: Vec<Move>) -> Self {
        let relinker = Relinker::new(
            m.vault.view.files.values(),
            moves.iter().map(|(_, a, b)| (a.clone(), b.clone())),
        );
        let after_ids: HashMap<VaultPath, FileId> = m
            .vault
            .view
            .files
            .iter()
            .map(|(id, p)| (relinker.moved_to(p).clone(), *id))
            .collect();
        let after_paths = after_ids.keys().cloned().collect();
        let carries = carries(m, &moves);
        let carried_in = carries
            .iter()
            .map(|c| m.vault.view.written(c.span.note))
            .filter(|id| {
                has_doc(m, *id) && m.vault.view.files.get(id).is_some_and(VaultPath::is_note)
            })
            .collect();
        Self {
            guarded: guarded(m, &moves),
            listed: listed(m),
            moves,
            relinker,
            after_ids,
            after_paths,
            carries,
            carried_in,
        }
    }
}

/// One note's edits, planned: the relinker's first (`ours` of them), then the carried.
struct Plan {
    id: FileId,
    path: VaultPath,
    current: String,
    edits: Vec<TextEdit>,
    ours: usize,
    forward: Vec<Carried>,
}

/// The edits the move makes in the note `id`, at `path`, read from its document.
///
/// # Errors
///
/// [`Error::Busy`] when a rewrite a register lists in the note has not arrived.
async fn plan_note(
    m: &mut Model,
    mv: &Moving,
    id: FileId,
    path: VaultPath,
) -> Result<Option<Plan>> {
    // The document is the text; planned again on it in case the decoded text differed.
    let note = m.note(id).await?;
    let current = text_of(&note.doc);
    let mut edits = mv.relinker.rewrite(&path, &current).edits;
    if !edits.is_empty()
        && let Some(ranges) = mv.listed.get(&id)
    {
        // Retryable: the rewrites a register lists here come with sync.
        let sv = note.doc.transact().state_vector();
        if ranges
            .iter()
            .any(|(client, _, to)| sv.get(&ClientID::new(*client)) < *to)
        {
            return Err(Error::Busy);
        }
    }
    let guards = mv.guarded.get(&id).filter(|_| !edits.is_empty());
    let runs = if mv.carried_in.contains(&id) || guards.is_some() {
        mend::runs(&note.doc)?
    } else {
        Vec::new()
    };
    let read = mend::joined(&runs) == current;
    if let Some(guards) = guards
        && read
    {
        // A link that names the guard's file is the move's to keep on it.
        let view = &m.vault.view;
        let before = LinkIndex::new(view.files.values());
        edits.retain(|e| {
            link_at(&current, &(e.start..e.end)).is_none_or(|spot| {
                let now = named(&before, &path, &current, &spot);
                !guards.iter().any(|g| {
                    let other = view.files.get(&g.file) != now;
                    let name = g
                        .was
                        .as_ref()
                        .is_none_or(|was| now.map(stem_of).as_ref() == Some(was));
                    other && name && mend::holds(&runs, &spot.path, &[g.ids])
                })
            })
        });
    }
    let ours = edits.len();
    let forward = if read {
        carry_edits(m, mv, id, &path, &runs, &current, &edits)
    } else {
        Vec::new()
    };
    edits.extend(forward.iter().map(|c| c.edit.clone()));
    Ok((!edits.is_empty()).then_some(Plan {
        id,
        path,
        current,
        edits,
        ours,
        forward,
    }))
}

/// Makes one note's planned edits, in memory, and records them: the commit, the note's
/// `rw` range, the spans, and the carried spans their entries lose.
async fn apply_plan(
    m: &mut Model,
    mv: &Moving,
    plan: Plan,
    out: &mut Rewritten,
    rw: &mut Rewrites,
    dropped: &mut BTreeMap<String, Vec<Span>>,
) -> Result<()> {
    let Plan {
        id,
        path,
        current,
        edits,
        ours,
        forward,
    } = plan;
    // Edit indices sorted by where they are: the relinker's first, then the carried.
    let mut order: Vec<usize> = (0..edits.len()).collect();
    order.sort_by_key(|i| edits[*i].start);
    let sorted: Vec<TextEdit> = order.iter().map(|i| edits[*i].clone()).collect();
    let mut made = apply_edits(m, id, &current, &sorted, Source::Local).await?;
    let Some(commit) = made.commit.take() else {
        return Ok(());
    };
    let (from, to) = made.clocks;
    rw.insert(id, (made.client, u64::from(from), u64::from(to)));
    out.rows.push(Row::Commit(commit));
    for c in &forward {
        let carry = &mv.carries[c.carry];
        dropped
            .entry(carry.key.clone())
            .or_default()
            .push(carry.span.clone());
    }
    let from_new = mv.relinker.moved_to(&path).clone();
    for ins in &made.inserted {
        let i = order[ins.edit];
        let span = if i < ours {
            rewritten_span(&mv.relinker, &mv.after_ids, &from_new, id, &made, ins)
        } else {
            let c = &forward[i - ours];
            let carry = &mv.carries[c.carry];
            Some(Span {
                note: id,
                client: made.client,
                from: ins.from,
                to: ins.to,
                target: carry.span.target,
                path: carry.new.clone(),
                link: c.link.clone(),
                at: c.at,
            })
        };
        out.spans.extend(span);
    }
    Ok(())
}

/// The journal span of one inserted text of the relinker's: the link it is in, read after
/// the move, and the file that link names.
fn rewritten_span(
    relinker: &Relinker,
    after_ids: &HashMap<VaultPath, FileId>,
    from: &VaultPath,
    id: FileId,
    made: &Made,
    ins: &Inserted,
) -> Option<Span> {
    let spot = link_at(&made.text, &ins.range)?;
    let path = named(relinker.after(), from, &made.text, &spot)?;
    Some(Span {
        note: id,
        client: made.client,
        from: ins.from,
        to: ins.to,
        target: *after_ids.get(path)?,
        path: path.clone(),
        link: made.text.get(spot.path.clone())?.to_owned(),
        at: u32::try_from(ins.range.start - spot.path.start).ok()?,
    })
}
