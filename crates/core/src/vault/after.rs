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
use crate::model::client::full_state;
use crate::model::vaultdoc::{By, FileRec, FileState, Repair};
use crate::model::view::{self, LocalFacts, View};

/// Passes of view, twin merges and file moves before the step gives up for now; each
/// pass after the first follows an import of a file found in the way.
const PASSES: usize = 4;

/// Computes the view from the snapshot and this device's facts, and returns the repairs
/// that take it to its fixed point. A trashed or deleted note whose stored document cannot
/// be read counts as not edited past its delete, with a `corrupt` warning once: one bad
/// document does not keep the vault from opening.
pub(crate) async fn compute_view(m: &mut Model) -> Result<Vec<Repair>> {
    let gone: Vec<(FileId, FileRec)> = m
        .vault
        .snapshot
        .files
        .iter()
        .filter(|(_, r)| matches!(r.state, FileState::Trashed(_) | FileState::Deleted(_)))
        .map(|(id, r)| (*id, r.clone()))
        .collect();
    let rewrites = m.vault.snapshot.rewrites();
    let mut past_gone = BTreeSet::new();
    for (id, rec) in gone {
        let except = rewrites.get(&id).map_or(&[][..], Vec::as_slice);
        match super::outside::past_gone(m, id, &rec, except).await {
            Ok(true) => {
                past_gone.insert(id);
            }
            Ok(false) => {}
            Err(error) => unreadable(m, id, error),
        }
    }
    let facts = LocalFacts {
        case: m.case,
        past_gone,
    };
    let (view, repairs) = view::compute(&m.vault.snapshot, &facts);
    m.vault.view = view;
    Ok(repairs)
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
    // The view the last events went out for: a step that failed half way, after the view
    // moved and before its events, has them sent now.
    let old = m.track.emitted.clone();
    let mut repairs = Vec::new();
    for _ in 0..PASSES {
        repairs = compute_view(m).await?;
        let written = twin_merges(cx, m, &repairs).await?;
        repairs
            .retain(|r| !matches!(r, Repair::NoteMerge { loser, .. } if written.contains(loser)));
        if !super::files::follow(cx, m).await? {
            break;
        }
    }
    for event in super::events::diff(m, &old, &origin) {
        if let crate::api::Event::FileIdReplaced { old, .. } = &event {
            // Sessions on the old id may now belong on the keeper's document.
            m.signal(*old, &super::model::NoteSignal::Retarget);
        }
        cx.emit(&event);
    }
    report(cx, m, &old, &repairs);
    m.track.emitted = m.vault.view.clone();
    for warning in core::mem::take(&mut m.track.warnings) {
        cx.warn(&warning);
    }
    super::indexing::view_changed(m, &old);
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

/// The warnings a view change brings: an entry renamed by a clash repair
/// (`collisionRenamed`), whether this device computed the repair or received it written;
/// a note brought back by an edit past its delete (`resurrected`). A repair still to be
/// written is reported once.
fn report(cx: &VaultInner, m: &mut Model, old: &View, repairs: &[Repair]) {
    let mut pending = BTreeSet::new();
    let mut revived = BTreeSet::new();
    for repair in repairs {
        match repair {
            Repair::FileName(id, reg) if reg.by == By::Repair => {
                pending.insert(*id);
            }
            Repair::Resurrect(id) => {
                revived.insert(*id);
            }
            _ => {}
        }
    }
    let mut renamed: BTreeSet<FileId> = pending
        .iter()
        .filter(|id| !m.reported.contains(id))
        .copied()
        .collect();
    // A repair written elsewhere: the entry moved to a name a repair chose.
    for (id, path) in &m.vault.view.files {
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
    for id in revived.difference(&m.revived) {
        cx.warn(&Error::Conflict {
            code: ErrorCode::Resurrected,
            target: Target::File(*id),
        });
    }
    // Once written (by anyone), a later clash or delete reports again.
    m.reported = pending;
    m.revived = revived;
}

/// Follows the `merged` marks written in the vault document from `id` to their end.
/// Pending merges (decided by the view, not written yet) are not followed. Keepers come
/// first in the view's order, so written marks never loop.
pub(crate) fn written_keeper(m: &Model, id: FileId) -> FileId {
    let files = &m.vault.snapshot.files;
    let mut cur = id;
    for _ in 0..64 {
        match files.get(&cur).map(|r| &r.state) {
            Some(FileState::Merged(into)) if *into != cur && files.contains_key(into) => {
                cur = *into;
            }
            _ => break,
        }
    }
    cur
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

/// Note twins whose two documents are both here. The text merge and the `merged` mark are
/// one decision, made once: a merge the view decided and nobody has written yet is
/// written now, in one commit with the loser's state applied to its keeper. Text only
/// ever follows a written mark, so every device ends with the same result in any order:
/// a rename of either twin before the mark ends the clash, and then nothing was merged;
/// a rename after it does not bring the loser back, since a written mark stands whatever
/// the names become. A mark written earlier, here or elsewhere, carries the edits that
/// reached the loser since into its keeper. So does a mark that a concurrent delete of the
/// loser then overwrote (the `state` register keeps one of the two): the keeper holds the
/// loser's text from before, and the edits made to it before the delete (deletes among
/// them) follow it once, when this device sees the mark give way. The loser's file record
/// goes to the keeper when the keeper has none (the file is at the keeper's path
/// already), with the loser's base, since that is what the file holds. Returns the losers
/// whose marks it wrote.
async fn twin_merges(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    repairs: &[Repair],
) -> Result<BTreeSet<FileId>> {
    let mut written = BTreeSet::new();
    // A vault that cannot write the mark merges nothing: the loser keeps its own text,
    // and reads and edits of it go to its own document meanwhile (`resolve_for_doc`).
    if cx.check_writable(m).is_ok() {
        for repair in repairs {
            let Repair::NoteMerge { loser, keeper } = repair else {
                continue;
            };
            if merge_twin(m, *loser, *keeper, true).await? {
                written.insert(*loser);
            }
        }
    }
    let marked: BTreeMap<FileId, FileId> = m
        .vault
        .snapshot
        .files
        .iter()
        .filter_map(|(id, r)| match r.state {
            FileState::Merged(into) => Some((*id, into)),
            _ => None,
        })
        .collect();
    for (loser, into) in &marked {
        merge_twin(m, *loser, *into, false).await?;
    }
    // Marks a delete overwrote since the last pass; one whose documents are not both here
    // yet waits for them.
    let mut waiting = BTreeMap::new();
    for (loser, into) in core::mem::take(&mut m.track.merged) {
        let gone = m
            .vault
            .snapshot
            .files
            .get(&loser)
            .is_some_and(|r| matches!(r.state, FileState::Trashed(_) | FileState::Deleted(_)));
        if gone && !merge_twin(m, loser, into, false).await? {
            waiting.insert(loser, into);
        }
    }
    waiting.extend(marked);
    m.track.merged = waiting;
    Ok(written)
}

/// Applies a loser's state to the end of the written keeper chain from `into`; with
/// `mark`, writes the loser's `merged` mark (into `into`) in the same commit. Returns
/// whether it did: both documents must be here and readable.
async fn merge_twin(m: &mut Model, loser: FileId, into: FileId, mark: bool) -> Result<bool> {
    let keeper = written_keeper(m, into);
    if keeper == loser || !note_here(m, loser) || !note_here(m, keeper) {
        return Ok(false);
    }
    let (Some(keeper_sv), Some(_)) = (sv_or_warn(m, keeper).await, sv_or_warn(m, loser).await)
    else {
        return Ok(false);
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
    let mut rows: Vec<Row> = m
        .apply_note_update(keeper, &diff, Source::Repair)
        .await?
        .map(Row::Commit)
        .into_iter()
        .collect();
    if mark {
        let repair = Repair::NoteMerge {
            loser,
            keeper: into,
        };
        rows.extend(
            m.change_vault(Source::Repair, |vd, txn| {
                vd.repair(txn, &repair);
            })
            .map(Row::Commit),
        );
    }
    let carry = m.files.get(&loser).cloned().filter(|r| {
        r.path.is_some()
            && !m.files.contains_key(&keeper)
            && r.path.as_ref() == m.vault.view.files.get(&keeper)
    });
    if let Some(record) = carry {
        let base = m.note(loser).await?.base.clone();
        let tail = full_state(&m.note(keeper).await?.doc);
        rows.push(Row::DeleteFile(loser));
        rows.push(Row::PutFile(keeper, record));
        rows.push(Row::Rebase {
            doc: DocKey::Note(keeper),
            base,
            tail,
        });
        m.hints.remove(&keeper);
    }
    if !rows.is_empty() {
        m.commit(rows).await?;
    }
    Ok(true)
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
