//! What follows every vault-document change, local or remote (the plan's "After every
//! vault-document change"): the view to its fixed point, note twins merged, the files
//! following the view, the events, the index brought up to date, and the repairs
//! scheduled.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use yrs::{ReadTxn, Transact};

use super::VaultInner;
use super::model::Model;
use super::persist::{DocKey, Row, Source};
use crate::api::{ErrorCode, FileId, FileKind, Origin};
use crate::error::{Error, Result, Target};
use crate::model::client::{self, full_state};
use crate::model::incview::{self, Delta, ViewIndex};
use crate::model::vaultdoc::{By, DelKey, Repair};
use crate::model::view::{self, LocalFacts, View};

/// Passes of view, twin merges and file moves before the step gives up for now; each
/// pass after the first follows an import of a file found in the way.
const PASSES: usize = 4;

/// Computes the view from the snapshot and this device's facts, and returns the repairs
/// that take it to its fixed point. A trashed or deleted note whose stored document cannot
/// be read counts as not edited past its delete, with a `corrupt` warning once: one bad
/// document does not keep the vault from opening. A twin group's member is not looked at
/// (its deletes are not read); its keeper's edits past `gone` leave out the link-rewrite
/// ranges listed for every member of its group, since a rewrite made in a member reaches
/// the keeper with the same item ids (E7a).
///
/// Only what the changes since the last compute reach is computed again (P1-02f): the facts
/// of the notes whose entry, document, group or `rw` ranges changed, and the parts of the
/// view their entries reach. In debug and test builds a full recompute checks the result.
pub(crate) async fn compute_view(m: &mut Model) -> Result<Vec<Repair>> {
    m.vault.inc.prepare(&m.vault.snapshot, m.case);
    let mut due = m.vault.inc.take_facts_dirty();
    due.extend(core::mem::take(&mut m.track.facts_docs));
    for id in due {
        facts_of(m, id).await;
    }
    let mut view = core::mem::take(&mut m.vault.view);
    let (repairs, delta) = m.vault.inc.compute(&m.vault.snapshot, &mut view);
    m.vault.view = view;
    m.vault.index.update(&m.vault.view, &delta);
    if incview::checks() {
        check_view(m, &repairs).await;
    }
    #[cfg(test)]
    for r in &repairs {
        if let Repair::Undelete(id, _) = r
            && m.vault.view.dead.contains_key(id)
        {
            super::testkit::probe("settled delete taken away while another hides the entry");
        }
    }
    m.track.follow.all |= delta.all;
    m.track.follow.files.extend(delta.files.iter().copied());
    m.track.follow.folders.extend(delta.folders.iter().copied());
    m.track.unemitted.add(&delta);
    Ok(repairs)
}

/// Which deletes of note `id` this device finds edited past, kept in the view's state. A
/// twin group's member is not looked at (its deletes are not read); a keeper's edits past
/// `gone` leave out the link-rewrite ranges listed for every member of its group, since
/// a rewrite made in a member reaches the keeper with the same item ids (E7a).
async fn facts_of(m: &mut Model, id: FileId) {
    let rec = m
        .vault
        .snapshot
        .files
        .get(&id)
        .filter(|r| r.has_deletes() && r.blob.is_none() && !m.vault.inc.written().contains_key(&id))
        .cloned();
    let mut keys = BTreeSet::new();
    if let Some(rec) = rec {
        let except = m.vault.inc.rewrites_for(id);
        // Each delete is read on its own (P1-02l).
        for (key, d) in &rec.deletes {
            match super::outside::past_gone(m, id, &rec, &d.gone, &except).await {
                Ok(true) => {
                    keys.insert(*key);
                }
                Ok(false) => {}
                Err(error) => {
                    unreadable(m, id, error);
                    break;
                }
            }
        }
    }
    m.vault.inc.set_facts(id, keys);
}

/// The facts as a full computation finds them, for the check: every trashed or deleted
/// note that is not a member, read from its loaded document or from state into a scratch
/// document, so that nothing is loaded and nothing is drawn from `Env`.
async fn whole_facts(m: &Model) -> BTreeSet<(FileId, DelKey)> {
    let written = view::groups(&m.vault.snapshot);
    let mut rewrites: BTreeMap<FileId, Vec<(u64, u64, u64)>> = BTreeMap::new();
    for (id, ranges) in m.vault.snapshot.rewrites() {
        let keeper = written.get(&id).copied().unwrap_or(id);
        rewrites.entry(keeper).or_default().extend(ranges);
    }
    let mut past_gone = BTreeSet::new();
    for (id, rec) in &m.vault.snapshot.files {
        if !rec.has_deletes() || rec.blob.is_some() || written.contains_key(id) {
            continue;
        }
        let except = rewrites.get(id).map_or(&[][..], Vec::as_slice);
        let mut sv = None;
        for (key, d) in &rec.deletes {
            if rec.kind != FileKind::Note || !m.stored.contains(id) {
                continue;
            }
            let Some(gone) = client::sv_of(&d.gone) else {
                continue;
            };
            if sv.is_none() {
                sv = Some(scratch_sv(m, *id).await);
            }
            match sv.as_ref().expect("read") {
                Some(sv) => {
                    if !client::covers_except(&gone, sv, except) {
                        past_gone.insert((*id, *key));
                    }
                }
                None => break,
            }
        }
    }
    past_gone
}

/// A note's state vector, from its loaded document or read from state without keeping it;
/// `None` where it cannot be read.
async fn scratch_sv(m: &Model, id: FileId) -> Option<yrs::StateVector> {
    if let Some(note) = m.notes.get(&id) {
        return Some(note.doc.transact().state_vector());
    }
    let stored = m
        .state
        .read(move |conn| super::persist::load_doc(conn, DocKey::Note(id)))
        .await
        .ok()??;
    let updates = core::iter::once(stored.base.as_slice())
        .chain(stored.tail.iter().map(|(_, d)| d.as_slice()));
    let merged = client::merge(updates).ok()?;
    let doc = client::new_doc("check", yrs::ClientID::new(1));
    client::apply(&doc, &merged, "check").ok()?;
    Some(doc.transact().state_vector())
}

/// Panics when the kept view, its index or the repairs differ from a full recompute.
async fn check_view(m: &Model, repairs: &[Repair]) {
    #[cfg(test)]
    super::testkit::probe("view checked against a full recompute");
    let facts = LocalFacts {
        case: m.case,
        past_gone: whole_facts(m).await,
    };
    assert!(
        facts.past_gone == *m.vault.inc.past_gone(),
        "facts differ from a full computation: kept {:?}, full {:?}",
        m.vault.inc.past_gone(),
        facts.past_gone
    );
    let (whole, whole_repairs) = view::compute(&m.vault.snapshot, &facts);
    incview::check_view(&m.vault.view, &whole);
    assert!(
        repairs == whole_repairs.as_slice(),
        "repairs differ from a full recompute: kept {repairs:?}, full {whole_repairs:?}"
    );
    assert!(
        m.vault.index == ViewIndex::of(&m.vault.view),
        "the view's index differs from one built from the view"
    );
}

/// A note whose stored document could not be loaded: warned about once, as `corrupt`.
fn unreadable(m: &mut Model, id: FileId, error: Error) {
    if m.track.unreadable.insert(id) {
        m.track.warnings.push(match error {
            Error::Corrupt { .. } => error,
            other => Error::Corrupt {
                code: ErrorCode::YjsUpdate,
                target: Target::File(id),
                source: Some(Box::new(other)),
            },
        });
    }
}

/// A loaded note's state vector; `None` (with the warning) when its document cannot be
/// read.
async fn sv_or_warn(m: &mut Model, id: FileId) -> Option<yrs::StateVector> {
    match m.note_sv(id).await {
        Ok(sv) => Some(sv),
        Err(error) => {
            unreadable(m, id, error);
            None
        }
    }
}

/// Whether the repair task may write `repair`. A note merge is never the task's: the
/// twin merges write it, with the text, as soon as both documents are here.
fn writable(repair: &Repair) -> bool {
    !matches!(repair, Repair::NoteMerge { .. })
}

/// The step itself. `origin` is the change's, for the events.
pub(crate) async fn after_change(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    origin: Origin,
) -> Result<()> {
    // The ids whose view entries changed since the last events went out are kept in
    // `track.unemitted`: a step that failed half way, after the view moved and before its
    // events, has them sent now.
    let mut repairs = Vec::new();
    for _ in 0..PASSES {
        repairs = compute_view(m).await?;
        let merged = twin_merges(cx, m, &repairs).await?;
        repairs.retain(
            |r| !matches!(r, Repair::NoteMerge { loser, .. } if merged.written.contains(loser)),
        );
        // E34: files whose bytes lost a concurrent change become copies; the view is
        // computed again with them.
        let copied = super::attachments::copies(cx, m).await?;
        let again = super::files::follow(cx, m).await? || copied;
        // Text a member brought to a trashed or deleted keeper may be past its `gone`:
        // the view is computed again, so the keeper comes back in this step and not with
        // the next change.
        if !again && !merged.revive {
            break;
        }
    }
    // L3 (P1-08c): this device's link rewrites whose rename does not stand are mended.
    // It edits notes only, so the view stays as computed. Derived, like the index: a
    // failure is reported, and the entries are looked at again with the next change.
    if cx.check_writable(m).is_ok()
        && let Err(error) = super::mend::mend(m).await
    {
        cx.warn(&error);
    }
    // The proposals of notes deleted for good go with them (agent-tools.md).
    if cx.check_writable(m).is_ok()
        && let Err(error) = super::propose::purge_deleted(m).await
    {
        cx.warn(&error);
    }
    let delta = core::mem::take(&mut m.track.unemitted);
    let events = super::events::diff(m, &m.track.emitted, &delta, &origin);
    if incview::checks() {
        let whole = super::events::diff_whole(m, &m.track.emitted, &origin);
        assert!(
            events == whole,
            "events differ from the whole diff: kept {events:?}, whole {whole:?}"
        );
    }
    for event in events {
        cx.emit(&event);
        if let crate::api::Event::FileIdReplaced { old, new } = &event {
            // Sessions on the old id may now belong on the keeper's document, and those
            // the join moved with a re-keyed document take the new id; they hear of it
            // after the client was told the new id.
            m.signal(*old, &super::model::NoteSignal::Retarget);
            m.signal(*new, &super::model::NoteSignal::Retarget);
        }
    }
    report(cx, m, &delta, &repairs);
    super::indexing::view_changed(m, &delta);
    emitted(m, &delta);
    for warning in core::mem::take(&mut m.track.warnings) {
        cx.warn(&warning);
    }
    if let Err(error) = super::indexing::sync(cx, m).await {
        // The index is derived: a failed update is reported, and its files stay pending.
        cx.warn(&error);
    }
    let pending = repairs.iter().any(writable);
    let read_only = cx.config.options.read_only || m.read_only;
    if pending && !read_only {
        cx.arm_repair();
    }
    if super::flush::pending(m) && !read_only {
        cx.arm_flush();
    }
    Ok(())
}

/// Brings the last events' view to the view for the ids in `delta`, once their events are
/// out: its `files`, `folders` and `revived`, which the next diff reads.
fn emitted(m: &mut Model, delta: &Delta) {
    let view = &m.vault.view;
    let old = &mut m.track.emitted;
    if delta.all {
        *old = view.clone();
    } else {
        for id in &delta.files {
            match view.files.get(id) {
                Some(path) => {
                    old.files.insert(*id, path.clone());
                }
                None => {
                    old.files.remove(id);
                }
            }
            if view.revived.contains(id) {
                old.revived.insert(*id);
            } else {
                old.revived.remove(id);
            }
        }
        for id in &delta.folders {
            match view.folders.get(id) {
                Some(path) => {
                    old.folders.insert(*id, path.clone());
                }
                None => {
                    old.folders.remove(id);
                }
            }
        }
    }
    if incview::checks() {
        let old = &m.track.emitted;
        assert!(
            old.files == view.files && old.folders == view.folders && old.revived == view.revived,
            "the last events' view differs from the view once its events are out"
        );
    }
}

/// The warnings a view change brings: an entry renamed by a clash repair
/// (`collisionRenamed`), whether this device computed the repair or received it written;
/// an entry brought back from its delete (`resurrected`): a note edited past it, or an
/// entry held as bytes changed by a write it did not see. A repair still to be written is
/// reported once; a resurrection when it enters the view's `revived`, whether or not it
/// is written back. Only the ids in `delta` can have moved or come back.
fn report(cx: &VaultInner, m: &mut Model, delta: &Delta, repairs: &[Repair]) {
    let old = &m.track.emitted;
    let mut pending = BTreeSet::new();
    for repair in repairs {
        if let Repair::FileName(id, reg) = repair
            && reg.by == By::Repair
        {
            pending.insert(*id);
        }
    }
    let mut renamed: BTreeSet<FileId> = pending
        .iter()
        .filter(|id| !m.reported.contains(id))
        .copied()
        .collect();
    // A repair written elsewhere: the entry moved to a name a repair chose.
    let changed: Vec<FileId> = if delta.all {
        m.vault.view.files.keys().copied().collect()
    } else {
        delta.files.iter().copied().collect()
    };
    for id in &changed {
        let Some(path) = m.vault.view.files.get(id) else {
            continue;
        };
        let moved = old.files.get(id).is_some_and(|p| p != path);
        let by_repair = m
            .vault
            .snapshot
            .files
            .get(id)
            .is_some_and(|r| r.name.by == By::Repair && r.name.value == path.file_name());
        if moved && by_repair && !m.reported.contains(id) {
            renamed.insert(*id);
        }
    }
    for id in &renamed {
        if let Some(path) = m.vault.view.files.get(id) {
            cx.warn(&Error::Conflict {
                code: ErrorCode::CollisionRenamed,
                target: Target::Path(path.clone()),
            });
        }
    }
    let back: Vec<FileId> = changed_revived(&m.vault.view, old, delta);
    for id in &back {
        #[cfg(test)]
        if m.vault
            .snapshot
            .files
            .get(id)
            .is_some_and(|r| r.blob.is_some())
        {
            super::testkit::probe("attachment resurrected");
            if !repairs
                .iter()
                .any(|r| matches!(r, Repair::Undelete(u, _) if u == id))
            {
                super::testkit::probe("attachment shown, not written back");
            }
        }
        cx.warn(&Error::Conflict {
            code: ErrorCode::Resurrected,
            target: Target::File(*id),
        });
    }
    // Once written (by anyone), a later clash reports again.
    m.reported = pending;
}

/// The entries the view brings back that the last events' view did not, in id order.
fn changed_revived(view: &View, old: &View, delta: &Delta) -> Vec<FileId> {
    if delta.all {
        return view.revived.difference(&old.revived).copied().collect();
    }
    delta
        .files
        .iter()
        .filter(|id| view.revived.contains(*id) && !old.revived.contains(*id))
        .copied()
        .collect()
}

/// Whether `id` is a note whose document is here.
fn note_here(m: &Model, id: FileId) -> bool {
    m.stored.contains(&id)
        && m.vault
            .snapshot
            .files
            .get(&id)
            .is_some_and(|r| r.kind == FileKind::Note)
}

/// What [`twin_merges`] did.
#[derive(Default)]
struct Merged {
    /// The losers whose marks it wrote.
    written: BTreeSet<FileId>,
    /// Whether it applied text to a keeper that is trashed or deleted in the view.
    revive: bool,
}

/// Note twins whose two documents are both here. The text merge and the mark are one
/// decision, made once: a merge the view decided and nobody has written yet is written
/// now, in one commit with the loser's state applied to its keeper. Text only ever
/// follows a written mark, so every device ends with the same result in any order: a
/// rename of either twin before the mark ends the clash, and then nothing was merged; a
/// rename after it does not bring the loser back, since a written mark stands whatever the
/// names and states become. Then every member of a group the written marks make (those
/// just written included) has its document applied to that group's keeper: the edits
/// that reached it since, deletes among them, follow it every time (the note's "Twin
/// groups", rule 4).
async fn twin_merges(cx: &Arc<VaultInner>, m: &mut Model, repairs: &[Repair]) -> Result<Merged> {
    let mut out = Merged::default();
    // A vault that cannot write the mark merges nothing: the loser keeps its own text,
    // and reads and edits of it go to its own document meanwhile (`resolve_for_doc`).
    if cx.check_writable(m).is_ok() {
        for repair in repairs {
            let Repair::NoteMerge { loser, keeper, .. } = repair else {
                continue;
            };
            if merge_twin(m, *loser, *keeper, Some(repair))
                .await?
                .is_some()
            {
                out.written.insert(*loser);
            }
        }
    }
    let written = m.vault.inc.written().clone();
    m.vault.view.written_into.clone_from(&written);
    for (member, keeper) in &written {
        if merge_twin(m, *member, *keeper, None).await? == Some(true) {
            let gone = m.vault.view.dead.contains_key(keeper);
            out.revive |= gone && !m.vault.view.files.contains_key(keeper);
        }
    }
    Ok(out)
}

/// Applies a member's state to its keeper; with `mark` (the view's `NoteMerge`), writes
/// the loser's mark in the same commit. Returns `None` when it did nothing (both
/// documents must be here and readable), else whether the keeper's document changed.
async fn merge_twin(
    m: &mut Model,
    loser: FileId,
    keeper: FileId,
    mark: Option<&Repair>,
) -> Result<Option<bool>> {
    if keeper == loser || !note_here(m, loser) || !note_here(m, keeper) {
        return Ok(None);
    }
    let (Some(keeper_sv), Some(_)) = (sv_or_warn(m, keeper).await, sv_or_warn(m, loser).await)
    else {
        return Ok(None);
    };
    // Always the diff: a delete adds nothing to the state vector, so the loser's deletes
    // (of its own text, or of the genesis text both twins share) are carried even when
    // the keeper holds every item the loser has. A diff with nothing new is no commit.
    let diff = m
        .note(loser)
        .await?
        .doc
        .transact()
        .encode_diff_v1(&keeper_sv);
    let text = m.apply_note_update(keeper, &diff, Source::Repair).await?;
    let changed = text.is_some();
    let mut rows: Vec<Row> = text.map(Row::Commit).into_iter().collect();
    if let Some(repair) = mark {
        rows.extend(
            m.change_vault(Source::Repair, |vd, txn| {
                vd.repair(txn, repair);
            })
            .map(Row::Commit),
        );
    }
    rows.extend(carry(m, loser, keeper).await?);
    if !rows.is_empty() {
        m.commit(rows).await?;
    }
    Ok(Some(changed))
}

/// The rows that give a member's disk record to its keeper, when the keeper has none here
/// and the member's file is at the keeper's path already: the file stands for the keeper
/// and keeps its bytes and envelope. A note's base goes with it, since that is what the
/// file holds. Nothing otherwise.
pub(crate) async fn carry(m: &mut Model, member: FileId, keeper: FileId) -> Result<Vec<Row>> {
    let Some(record) = m.files.get(&member).cloned().filter(|r| {
        r.path.is_some()
            && !m.files.contains_key(&keeper)
            && r.path.as_ref() == m.vault.view.files.get(&keeper)
    }) else {
        return Ok(Vec::new());
    };
    let mut rows = vec![Row::DeleteFile(member), Row::PutFile(keeper, record)];
    if note_here(m, member) && note_here(m, keeper) {
        let base = m.note(member).await?.base.clone();
        let tail = full_state(&m.note(keeper).await?.doc);
        rows.push(Row::Rebase {
            doc: DocKey::Note(keeper),
            base,
            tail,
        });
        m.hints.remove(&keeper);
    }
    Ok(rows)
}

/// The repair task's body: the view again, and what is still needed written in one
/// vault transaction (origin `sync`), then the step again.
pub(crate) async fn write_repairs(cx: &Arc<VaultInner>, m: &mut Model) -> Result<()> {
    if cx.check_writable(m).is_err() {
        return Ok(());
    }
    let write: Vec<Repair> = compute_view(m)
        .await?
        .into_iter()
        .filter(writable)
        .collect();
    if write.is_empty() {
        return Ok(());
    }
    let commit = m.change_vault(Source::Repair, |vd, txn| {
        for repair in &write {
            vd.repair(txn, repair);
        }
    });
    m.commit(commit.into_iter().map(Row::Commit).collect())
        .await?;
    after_change(cx, m, Origin::Sync).await
}
