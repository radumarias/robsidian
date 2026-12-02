//! What follows every vault-document change, local or remote (the plan's "After every
//! vault-document change"): the view to its fixed point, note twins merged, the files
//! following the view, the events, the index brought up to date, and the repairs
//! scheduled.

use std::collections::BTreeSet;
use std::sync::Arc;

use yrs::{ReadTxn, Transact};

use super::VaultInner;
use super::model::Model;
use super::persist::{DocKey, Row, Source};
use crate::api::{ErrorCode, FileId, FileKind, Origin};
use crate::error::{Error, Result, Target};
use crate::model::client::{covers, full_state};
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

/// Whether this device may write `repair` now. A note merge needs both documents here,
/// readable, with the keeper holding all of the loser's state.
async fn writable(m: &mut Model, repair: &Repair) -> bool {
    let Repair::NoteMerge { loser, keeper } = repair else {
        return true;
    };
    if !(m.stored.contains(loser) && m.stored.contains(keeper)) {
        return false;
    }
    let (Some(keeper_sv), Some(loser_sv)) =
        (sv_or_warn(m, *keeper).await, sv_or_warn(m, *loser).await)
    else {
        return false;
    };
    covers(&keeper_sv, &loser_sv)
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
        twin_merges(m).await?;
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
    let mut pending = false;
    for repair in &repairs {
        if writable(m, repair).await {
            pending = true;
            break;
        }
    }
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

/// Note twins whose two documents are both here: the loser's state goes into the keeper,
/// and the loser's file record goes to the keeper when the keeper has none (the file is
/// at the keeper's path already), with the loser's base, since that is what the file
/// holds.
async fn twin_merges(m: &mut Model) -> Result<()> {
    let pairs: Vec<(FileId, FileId)> = m
        .vault
        .view
        .merged_into
        .keys()
        .map(|loser| (*loser, m.vault.view.resolve(*loser)))
        .filter(|(loser, keeper)| {
            loser != keeper
                && m.stored.contains(loser)
                && m.stored.contains(keeper)
                && [loser, keeper].iter().all(|id| {
                    m.vault
                        .snapshot
                        .files
                        .get(id)
                        .is_some_and(|r| r.kind == FileKind::Note)
                })
        })
        .collect();
    for (loser, keeper) in pairs {
        let (Some(keeper_sv), Some(_)) = (sv_or_warn(m, keeper).await, sv_or_warn(m, loser).await)
        else {
            continue;
        };
        let diff = m
            .note(loser)
            .await?
            .doc
            .transact()
            .encode_diff_v1(&keeper_sv);
        let mut rows: Vec<Row> = m
            .apply_note_update(keeper, &diff, Source::Repair)
            .await?
            .into_iter()
            .map(Row::Commit)
            .collect();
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
    }
    Ok(())
}

/// The repair task's body: the view again, and what is still needed written in one
/// vault transaction (origin `sync`), then the step again.
pub(crate) async fn write_repairs(cx: &Arc<VaultInner>, m: &mut Model) -> Result<()> {
    if cx.check_writable(m).is_err() {
        return Ok(());
    }
    let repairs = compute_view(m).await?;
    let mut write = Vec::new();
    for repair in repairs {
        if writable(m, &repair).await {
            write.push(repair);
        }
    }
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
