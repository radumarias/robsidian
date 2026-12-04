//! L3 (P1-08c; document-model.md, "Links and renames"): mending the characters this
//! device's renames wrote into links, once the rename does not stand.
//!
//! After every vault-document change, each journal entry whose context changed is read
//! against the registers. A rename **holds** while every register it wrote holds that
//! write and its file is its own group's keeper; otherwise it is **displaced**, and
//! **lost** when the write that displaced it had not seen it. Its spans are read in the
//! document of their note's written group keeper (a member's characters are the same
//! items there), and only spans whose characters all stand, side by side, inside one
//! link's path are touched:
//!
//! - Two spans of one rename in one link (twins joined after the rename rewrote both,
//!   Known limit 12 before P1-08c): all but one are deleted.
//! - A displaced rename, once the rewrites the registers list have reached the document:
//!   a link that names its file is left alone. Where a register that replaced its write
//!   lists its own range (a repair, E38, or a later rename that inherited it), its
//!   characters are rewritten from the link as it wrote it to the file's path now. If the
//!   link holds a user's write's rewrite (E37), its own are replaced by what makes the
//!   link name the file with those, else deleted; a rewrite a repair carries for another
//!   rename means its own are deleted. Other characters in the link allow only a fill
//!   that makes it name the file. A link as it wrote it is filled when the rename is lost,
//!   and left otherwise.
//!
//! Each document's mend is one transaction, committed with the journal entry as it
//! becomes (decision 16). The new characters are spans of the same entry.

use core::hash::{Hash, Hasher};
use core::ops::Range;
use std::collections::{BTreeMap, BTreeSet};

use yrs::types::text::YChange;
use yrs::{Any, ClientID, Doc, Out, ReadTxn, Text, Transact};

use super::journal::{Entry, Span};
use super::model::Model;
use super::persist::{Row, Source};
use super::relink;
use crate::api::{FileId, FileKind, VaultPath};
use crate::error::Result;
use crate::links::{LinkIndex, Relinker, TextEdit, link_at, names, refill, remap};
use crate::model::TEXT_ROOT;
use crate::model::client::{self, full_state, text_of};
use crate::model::vaultdoc::{By, Entry as Renamed, Reg, Rewrites};

/// One item's visible text in a note document: the id of its first unit, and its text.
pub(crate) struct Run {
    client: u64,
    clock: u32,
    text: String,
}

/// One visible character: its byte in the text, its id, and its widths.
struct Unit {
    byte: usize,
    client: u64,
    clock: u32,
    units: u32,
}

/// A note document's visible text, item by item, in order. Read from a scratch copy:
/// `diff_range` splits the items it reads.
pub(crate) fn runs(doc: &Doc) -> Result<Vec<Run>> {
    let scratch = client::new_doc("scratch", ClientID::new(1));
    client::apply(&scratch, &full_state(doc), "scratch")?;
    let text = scratch.get_or_insert_text(TEXT_ROOT);
    let mut txn = scratch.transact_mut();
    let now = txn.snapshot();
    let none = yrs::Snapshot::default();
    // Every visible item is new against the empty snapshot, so each comes as a chunk of
    // its own with its id.
    let chunks = text.diff_range(&mut txn, Some(&now), Some(&none), YChange::identity);
    Ok(chunks
        .into_iter()
        .filter_map(|chunk| {
            let Out::Any(Any::String(s)) = chunk.insert else {
                return None;
            };
            let id = chunk.ychange?.id;
            Some(Run {
                client: id.client.get(),
                clock: id.clock,
                text: s.to_string(),
            })
        })
        .collect())
}

/// The text the runs hold.
pub(crate) fn joined(runs: &[Run]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

fn units(runs: &[Run]) -> Vec<Unit> {
    let mut out = Vec::new();
    let mut at = 0;
    for run in runs {
        let mut clock = run.clock;
        for (i, c) in run.text.char_indices() {
            let units = u32::try_from(c.len_utf16()).unwrap_or(1);
            out.push(Unit {
                byte: at + i,
                client: run.client,
                clock,
                units,
            });
            clock += units;
        }
        at += run.text.len();
    }
    out
}

/// The bytes of the runs' text that the characters `from..to` of `client` are, when they
/// all stand, side by side and in order.
pub(crate) fn locate(runs: &[Run], client: u64, from: u32, to: u32) -> Option<Range<usize>> {
    if from >= to {
        return None;
    }
    let all = units(runs);
    let first = all
        .iter()
        .position(|u| u.client == client && u.clock == from)?;
    let mut next = from;
    let mut i = first;
    while next < to {
        let u = all.get(i)?;
        if u.client != client || u.clock != next {
            return None;
        }
        next += u.units;
        i += 1;
    }
    if next != to {
        return None;
    }
    let end = all
        .get(i)
        .map_or_else(|| runs.iter().map(|r| r.text.len()).sum(), |u| u.byte);
    Some(all[first].byte..end)
}

/// Whether a character inside the bytes `range` has an id in `ids` (`client, from, to`).
pub(crate) fn holds(runs: &[Run], range: &Range<usize>, ids: &[(u64, u32, u32)]) -> bool {
    units(runs).iter().any(|u| {
        range.contains(&u.byte)
            && ids
                .iter()
                .any(|(c, f, t)| u.client == *c && (*f..*t).contains(&u.clock))
    })
}

/// What the registers say of one rename.
struct Standing {
    displaced: bool,
    /// Displaced by a write that had not seen it: a user's write whose `base` is lower
    /// than its `rev`, or its twin group's keeper (Known limit 10).
    lost: bool,
    /// The notes for which a register that replaced the rename's write lists the
    /// rename's own range: a repair, or a later rename that read the register and could
    /// not rewrite those characters. They stand for that register.
    carried: BTreeSet<FileId>,
    /// The other rewrites the registers list, each with whether a user's write made them
    /// (they stay) or a repair carries them (the rename they belong to mends them).
    others: Vec<(FileId, (u64, u32, u32), bool)>,
}

pub(crate) fn range32((client, from, to): (u64, u64, u64)) -> (u64, u32, u32) {
    let clamp = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
    (client, clamp(from), clamp(to))
}

/// How the register `now` stands against `ours`, the write the rename made: `None` when
/// it holds it, else whether a write that had not seen it displaced it.
fn against<T: PartialEq>(ours: Option<Reg<T>>, now: &Reg<T>) -> Option<bool> {
    let ours = ours?;
    (!ours.same_write(now)).then(|| now.by == By::User && now.base < ours.rev)
}

/// A register's rewrites and who wrote it, unless it holds the rename's own write.
fn listed<T: PartialEq>(ours: Option<Reg<T>>, now: &Reg<T>) -> Option<(Rewrites, By)> {
    (!ours.is_some_and(|o| o.same_write(now))).then(|| (now.rewrites(), now.by))
}

/// The rename's standing; `None` when its entry is not in the vault document.
fn standing(m: &Model, entry: &Entry) -> Option<Standing> {
    let ours: Rewrites = entry
        .name()
        .map(|r| r.rewrites())
        .filter(|r| !r.is_empty())
        .or_else(|| entry.parent().map(|r| r.rewrites()))
        .unwrap_or_default();
    let snapshot = &m.vault.snapshot;
    let (name, parent, current) = match entry.renamed {
        Renamed::File(id) => {
            let rec = snapshot.files.get(&id)?;
            let mut current = vec![
                listed(entry.name(), &rec.name),
                listed(entry.parent(), &rec.parent),
            ];
            let keeper = m.vault.view.resolve(id);
            let member = keeper != id;
            if member && let Some(k) = snapshot.files.get(&keeper) {
                current.push(Some((k.name.rewrites(), k.name.by)));
                current.push(Some((k.parent.rewrites(), k.parent.by)));
            }
            // A twin group's member: its rename is dropped, the group has its keeper's
            // path (Known limit 10).
            let name = against(entry.name(), &rec.name).map(|lost| lost || member);
            (
                name.or(member.then_some(true)),
                against(entry.parent(), &rec.parent),
                current,
            )
        }
        Renamed::Folder(id) => {
            let rec = snapshot.folders.get(&id)?;
            (
                against(entry.name(), &rec.name),
                against(entry.parent(), &rec.parent),
                vec![
                    listed(entry.name(), &rec.name),
                    listed(entry.parent(), &rec.parent),
                ],
            )
        }
    };
    let mut carried = BTreeSet::new();
    let mut others = Vec::new();
    for (rw, by) in current.into_iter().flatten() {
        for (note, range) in rw {
            if ours.get(&note) == Some(&range) {
                carried.insert(note);
            } else {
                others.push((note, range32(range), by == By::User));
            }
        }
    }
    Some(Standing {
        displaced: name.is_some() || parent.is_some(),
        lost: name == Some(true) || parent == Some(true),
        carried,
        others,
    })
}

/// Whether L3 may edit `id`: a visible note held as text, whose document is here and
/// whose file is not suspended.
fn ready(m: &Model, id: FileId) -> bool {
    m.vault.view.files.contains_key(&id)
        && m.stored.contains(&id)
        && m.vault
            .snapshot
            .files
            .get(&id)
            .is_some_and(|r| r.kind == FileKind::Note && r.blob.is_none())
        && !m.files.get(&id).is_some_and(|r| r.suspended)
}

/// What an entry's mend reads, as one number: it is looked at again when this changes.
fn context(m: &Model, entry: &Entry) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let view = &m.vault.view;
    let regs = |id: FileId| {
        format!(
            "{:?}",
            m.vault
                .snapshot
                .files
                .get(&id)
                .map(|r| (&r.name, &r.parent))
        )
    };
    match entry.renamed {
        Renamed::File(id) => {
            regs(id).hash(&mut h);
            let keeper = view.resolve(id);
            keeper.hash(&mut h);
            regs(keeper).hash(&mut h);
        }
        Renamed::Folder(id) => {
            format!(
                "{:?}",
                m.vault
                    .snapshot
                    .folders
                    .get(&id)
                    .map(|r| (&r.name, &r.parent))
            )
            .hash(&mut h);
        }
    }
    for s in &entry.spans {
        let doc = view.written(s.note);
        doc.hash(&mut h);
        ready(m, doc).hash(&mut h);
        view.files.get(&doc).hash(&mut h);
        let target = view.resolve(s.target);
        target.hash(&mut h);
        view.files.get(&target).hash(&mut h);
    }
    h.finish()
}

/// The visible paths with `target`'s path `now` put back at `then`, where a rename left
/// it; a file at `then` now is left out, as it was not there then.
pub(crate) fn put_back(m: &Model, now: &VaultPath, then: &VaultPath) -> Vec<VaultPath> {
    let key = then.key();
    let mut out: Vec<VaultPath> = m
        .vault
        .view
        .files
        .values()
        .filter(|p| *p != now && p.key() != key)
        .cloned()
        .collect();
    out.push(then.clone());
    out
}

/// L3, after a vault-document change: every journal entry whose context changed.
pub(crate) async fn mend(m: &mut Model) -> Result<()> {
    let keys: Vec<String> = m.journal.entries.keys().cloned().collect();
    for key in keys {
        let Some(entry) = m.journal.entries.get(&key).cloned() else {
            continue;
        };
        if m.journal.seen.get(&key) == Some(&context(m, &entry)) {
            continue;
        }
        let waiting = mend_entry(m, &key, entry).await?;
        if let Some(entry) = m.journal.entries.get(&key)
            && !waiting
        {
            let ctx = context(m, entry);
            m.journal.seen.insert(key, ctx);
        }
    }
    Ok(())
}

/// Whether the rewrites of the writes that displaced the rename, for the notes of
/// `doc`'s written group, have all reached `doc`.
async fn arrived(m: &mut Model, doc: FileId, standing: &Standing) -> Result<bool> {
    let wanted: Vec<(u64, u32)> = standing
        .others
        .iter()
        .filter(|(note, _, _)| m.vault.view.written(*note) == doc)
        .map(|(_, (client, _, to), _)| (*client, *to))
        .collect();
    if wanted.is_empty() {
        return Ok(true);
    }
    let sv = m.note_sv(doc).await?;
    Ok(wanted
        .iter()
        .all(|(client, to)| sv.get(&ClientID::new(*client)) >= *to))
}

/// Mends one entry; returns whether it waits for rewrites still to come.
async fn mend_entry(m: &mut Model, key: &str, mut entry: Entry) -> Result<bool> {
    let Some(standing) = standing(m, &entry) else {
        m.commit(vec![Row::DropJournal(key.to_owned())]).await?;
        return Ok(false);
    };
    let mut docs: BTreeMap<FileId, Vec<Span>> = BTreeMap::new();
    for s in &entry.spans {
        docs.entry(m.vault.view.written(s.note))
            .or_default()
            .push(s.clone());
    }
    let mut waiting = false;
    for (doc, spans) in docs {
        if !ready(m, doc) {
            continue;
        }
        if standing.displaced && !arrived(m, doc, &standing).await? {
            waiting = true;
            continue;
        }
        // Twins first, then the rename's own standing, each its own transaction.
        let mut spans = spans;
        let twins = spans.iter().any(|s| spans.iter().any(|t| t.note != s.note));
        for twins_only in [true, false] {
            if (twins_only && !twins) || (!twins_only && !standing.displaced) {
                continue;
            }
            let Some((kept, commit)) = mend_doc(m, doc, &spans, &standing, twins_only).await?
            else {
                continue;
            };
            entry.spans.retain(|s| !spans.contains(s));
            entry.spans.extend(kept.iter().cloned());
            spans = kept;
            let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
            rows.push(if entry.is_empty() {
                Row::DropJournal(key.to_owned())
            } else {
                Row::PutJournal(key.to_owned(), entry.to_bytes())
            });
            m.commit(rows).await?;
        }
    }
    Ok(waiting)
}

/// A span found in its document: its bytes, and the bytes of the link path it is in.
struct Found {
    span: Span,
    range: Range<usize>,
    link: Range<usize>,
}

/// One document's mend: with `twins_only`, the twins' duplicates; else the displaced
/// rename's spans. Returns the document's spans as they become and the edit's commit,
/// or `None` when nothing changes.
async fn mend_doc(
    m: &mut Model,
    doc: FileId,
    spans: &[Span],
    standing: &Standing,
    twins_only: bool,
) -> Result<Option<(Vec<Span>, Option<crate::vault::persist::Commit>)>> {
    let runs = runs(&m.note(doc).await?.doc)?;
    let text = text_of(&m.note(doc).await?.doc);
    if joined(&runs) != text {
        return Ok(None);
    }
    let mut found = Vec::new();
    let mut lost = false;
    for s in spans {
        let place = locate(&runs, s.client, s.from, s.to)
            .and_then(|range| Some((link_at(&text, &range)?.path, range)));
        match place {
            Some((link, range)) => found.push(Found {
                span: s.clone(),
                range,
                link,
            }),
            // The user edited the link, or another rewrite replaced the characters.
            None => lost = true,
        }
    }
    // Each edit with its span, and whether it rewrites the link as the span wrote it.
    let mut edits: Vec<(usize, TextEdit, bool)> = Vec::new();
    if twins_only {
        let mut by_link: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, f) in found.iter().enumerate() {
            by_link.entry(f.link.start).or_default().push(i);
        }
        for group in by_link.values().filter(|g| g.len() > 1) {
            let keep = group
                .iter()
                .copied()
                .min_by_key(|i| {
                    let s = &found[*i].span;
                    (s.note != doc, s.note, s.client, s.from)
                })
                .unwrap_or(group[0]);
            for i in group {
                if found[*i].span.note != found[keep].span.note {
                    #[cfg(test)]
                    super::testkit::probe("L3 deleted a twin's duplicate rewrite");
                    edits.push((*i, delete(&found[*i].range), false));
                }
            }
        }
    } else {
        for (i, f) in found.iter().enumerate() {
            if let Some((edit, remapped)) = fix(m, doc, &runs, &text, f, standing) {
                edits.push((i, edit, remapped));
            }
        }
    }
    if edits.is_empty() {
        return Ok(lost.then(|| (found.into_iter().map(|f| f.span).collect(), None)));
    }
    edits.sort_by_key(|(_, e, _)| e.start);
    let plain: Vec<TextEdit> = edits.iter().map(|(_, e, _)| e.clone()).collect();
    let made = relink::apply_edits(m, doc, &text, &plain, Source::Repair).await?;
    let mut kept: Vec<Span> = Vec::new();
    let edited: Vec<usize> = edits.iter().map(|(i, _, _)| *i).collect();
    for (i, f) in found.iter().enumerate() {
        if !edited.contains(&i) {
            kept.push(f.span.clone());
        }
    }
    for ins in &made.inserted {
        let (i, edit, remapped) = &edits[ins.edit];
        let f = &found[*i];
        let target = m.vault.view.resolve(f.span.target);
        let (Some(spot), Some(path)) = (
            link_at(&made.text, &ins.range),
            m.vault.view.files.get(&target).cloned(),
        ) else {
            continue;
        };
        let (link, at) = if *remapped {
            // The link as the span's rewrite wrote it, with the new characters in it.
            let at = f.span.at as usize + edit.start - f.range.start;
            let end = f.span.at as usize + edit.end - f.range.start;
            let (Some(head), Some(tail)) = (f.span.link.get(..at), f.span.link.get(end..)) else {
                continue;
            };
            (format!("{head}{}{tail}", edit.text), at)
        } else {
            (
                made.text[spot.path.clone()].to_owned(),
                ins.range.start - spot.path.start,
            )
        };
        kept.push(Span {
            note: doc,
            client: made.client,
            from: ins.from,
            to: ins.to,
            target: f.span.target,
            path,
            link,
            at: u32::try_from(at).unwrap_or(0),
        });
    }
    Ok(Some((kept, made.commit)))
}

fn delete(range: &Range<usize>) -> TextEdit {
    TextEdit {
        start: range.start,
        end: range.end,
        text: String::new(),
    }
}

/// The edit one span of a displaced rename needs, if any, and whether it rewrites the
/// link as the span's rewrite wrote it (so that the link the new span records is that
/// one, not the text around it).
fn fix(
    m: &Model,
    doc: FileId,
    runs: &[Run],
    text: &str,
    f: &Found,
    standing: &Standing,
) -> Option<(TextEdit, bool)> {
    let view = &m.vault.view;
    let target = view.resolve(f.span.target);
    let now = view.files.get(&target)?;
    let from = view.files.get(&doc)?;
    let paths: Vec<&VaultPath> = view.files.values().collect();
    let index = LinkIndex::new(paths.iter().copied());
    let spot = link_at(text, &f.range)?;
    if names(&index, from, text, &spot, now) {
        return None;
    }
    let current = text.get(f.range.clone())?;
    let replace = |x: String| {
        (x != current).then(|| {
            let edit = TextEdit {
                start: f.range.start,
                end: f.range.end,
                text: x,
            };
            (edit, false)
        })
    };
    if standing.carried.contains(&f.span.note) {
        // The rename's characters stand for the register: rewritten from the link as it
        // wrote it to the path now (E38). The note itself may be the file.
        let then = &f.span.path;
        let before = put_back(m, now, then);
        let relinker = Relinker::between(
            before.iter(),
            paths.iter().copied(),
            [(then.clone(), now.clone())],
        );
        let from_then = if view.resolve(doc) == target {
            then
        } else {
            from
        };
        #[cfg(test)]
        super::testkit::probe("L3 rewrote a rename a repair carries");
        return remap(
            &relinker,
            from_then,
            text,
            &f.range,
            &f.span.link,
            f.span.at as usize,
        )
        .map(|edit| (edit, true));
    }
    let here = |stable: bool| -> Vec<(u64, u32, u32)> {
        standing
            .others
            .iter()
            .filter(|(note, _, s)| *s == stable && view.written(*note) == doc)
            .map(|(_, range, _)| *range)
            .collect()
    };
    let intended = decoded_link(&f.span.link);
    let refilled = || refill(&index, from, text, &f.range, now, &intended);
    if holds(runs, &f.link, &here(true)) {
        // The rewrite of the write that displaced it is in the link (E37): its own
        // characters go, or make the link name the file with the winner's.
        #[cfg(test)]
        super::testkit::probe("L3 met the winner's rewrite in the link");
        return replace(refilled().unwrap_or_default());
    }
    if holds(runs, &f.link, &here(false)) {
        // A repair carries another rename's rewrite: that rename mends it.
        return replace(String::new());
    }
    if text.get(f.link.clone()) != Some(f.span.link.as_str()) {
        // Other characters came into the link since the rename wrote it: another
        // rewrite's, whose write no register lists any more (a repair's rename mended
        // them), or the user's. Only a fill that makes the link name the file is made.
        #[cfg(test)]
        super::testkit::probe("L3 met other characters in the link");
        return refilled().and_then(replace);
    }
    if !standing.lost {
        // A later write that may have seen the rename: that device chose what its links
        // say.
        return None;
    }
    #[cfg(test)]
    super::testkit::probe("L3 rewrote a link alone");
    refilled().and_then(replace)
}

/// A link path as resolution reads it: wikilinks as written, Markdown percent-decoded.
fn decoded_link(link: &str) -> String {
    crate::markdown::percent_decode(link).trim().to_owned()
}
