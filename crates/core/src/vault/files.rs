//! This device's files following the view (the plan's "Files following the view").
//!
//! Desired paths come from the view, current paths from the disk records and the folder
//! records. Every file I/O goes by the recorded path, never by the view's path; every
//! move goes through the op log with `overwrite: false`. A step that fails stays a
//! difference the next pass retries, with a `Warning`. A target held by a file the core
//! does not track is imported, and the caller computes the view again.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::VaultInner;
use super::flush::{self, Written};
use super::model::{DiskRecord, Model};
use super::outside::{self, Outcome, has_doc};
use super::persist::{FileOp, Row, Source};
use crate::api::{DeleteMode, FileId, FileKind, VaultPath};
use crate::error::Result;
use crate::model::FolderId;
use crate::model::incview;
use crate::model::view::{CaseMode, free_name, name_key};
use crate::storage::StorageErrorKind;

/// The prefix of a temporary name a file takes to break a cycle of moves. Outside the
/// backends' `.rbs-` namespace; backends never touch it.
pub(crate) const MOVE_PREFIX: &str = ".robsidian-move-";

/// Where this device puts trashed files.
pub(crate) const TRASH: &str = ".trash";

fn depth(path: &VaultPath) -> usize {
    path.as_str().matches('/').count()
}

/// Whether `a` and `b` name one file on this device's storage.
pub(crate) fn same_path(case: CaseMode, a: &VaultPath, b: &VaultPath) -> bool {
    match case {
        CaseMode::Exact => a == b,
        CaseMode::Key => a.key() == b.key(),
    }
}

fn moved(path: &VaultPath, from: &VaultPath, to: &VaultPath) -> Option<VaultPath> {
    let rest = path.as_str().strip_prefix(from.as_str())?;
    if !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    VaultPath::new(format!("{}{rest}", to.as_str())).ok()
}

/// Whether `path` is in this device's trash.
pub(crate) fn in_trash(path: &VaultPath) -> bool {
    path.as_str().split('/').next() == Some(TRASH)
}

/// Runs every step once. Returns whether an untracked file was imported or an outside
/// change merged, so the view must be computed again.
pub(crate) async fn follow(cx: &Arc<VaultInner>, m: &mut Model) -> Result<bool> {
    super::heal(cx, m).await;
    if cx.config.options.read_only || m.read_only {
        return Ok(false);
    }
    folders(cx, m).await?;
    let mut again = left_view(cx, m).await?;
    again |= restores(cx, m).await?;
    again |= moves(cx, m).await?;
    again |= writes(cx, m).await?;
    remove_folders(cx, m).await?;
    settle(m);
    Ok(again)
}

/// Every file id a step could look at: those of the records and of the view.
fn every_file(m: &Model) -> BTreeSet<FileId> {
    m.files
        .keys()
        .chain(m.vault.view.files.keys())
        .copied()
        .collect()
}

/// Every folder id a step could look at: those of the records and of the view.
fn every_folder(m: &Model) -> BTreeSet<FolderId> {
    m.folders
        .keys()
        .chain(m.vault.view.folders.keys())
        .copied()
        .collect()
}

/// The files a step works on: those `test` picks, in id order. Only the pending ids are
/// looked at (P1-02f): an id leaves them only once no step picks it, and every change to
/// the view, a record or a document puts it back. Debug and test builds check the list
/// against one made from every id.
pub(crate) fn pick_files(m: &Model, test: impl Fn(&Model, FileId) -> bool) -> Vec<FileId> {
    let ids: Vec<FileId> = if m.track.follow.all {
        every_file(m)
            .into_iter()
            .filter(|id| test(m, *id))
            .collect()
    } else {
        m.track
            .follow
            .files
            .iter()
            .copied()
            .filter(|id| test(m, *id))
            .collect()
    };
    if incview::checks() {
        let whole: Vec<FileId> = every_file(m)
            .into_iter()
            .filter(|id| test(m, *id))
            .collect();
        assert!(
            ids == whole,
            "pending files missed some: picked {ids:?}, whole {whole:?}"
        );
    }
    ids
}

/// The folders a step works on, as [`pick_files`] picks files.
fn pick_folders(m: &Model, test: impl Fn(&Model, FolderId) -> bool) -> Vec<FolderId> {
    let ids: Vec<FolderId> = if m.track.follow.all {
        every_folder(m)
            .into_iter()
            .filter(|id| test(m, *id))
            .collect()
    } else {
        m.track
            .follow
            .folders
            .iter()
            .copied()
            .filter(|id| test(m, *id))
            .collect()
    };
    if incview::checks() {
        let whole: Vec<FolderId> = every_folder(m)
            .into_iter()
            .filter(|id| test(m, *id))
            .collect();
        assert!(
            ids == whole,
            "pending folders missed some: picked {ids:?}, whole {whole:?}"
        );
    }
    ids
}

/// A file that has left the view and still has a file here (step 2).
fn left(m: &Model, id: FileId) -> bool {
    m.files.get(&id).is_some_and(|r| r.path.is_some()) && !m.vault.view.files.contains_key(&id)
}

/// A file in `.trash/` whose entry is back in the view (step 3).
fn restorable(m: &Model, id: FileId) -> bool {
    m.files
        .get(&id)
        .is_some_and(|r| r.path.is_none() && r.trash_path.is_some())
        && m.vault.view.files.contains_key(&id)
}

/// A visible file whose path here is not its path in the view (step 4).
fn misplaced(m: &Model, id: FileId) -> bool {
    match (
        m.vault.view.files.get(&id),
        m.files.get(&id).and_then(|r| r.path.as_ref()),
    ) {
        (Some(want), Some(current)) => current != want,
        _ => false,
    }
}

/// A visible note with a document here and no file (step 5).
fn unwritten(m: &Model, id: FileId) -> bool {
    m.vault.view.files.contains_key(&id) && !m.files.contains_key(&id) && has_doc(m, id)
}

/// A visible folder whose path here is not its path in the view (step 1).
fn folder_misplaced(m: &Model, id: FolderId) -> bool {
    m.vault
        .view
        .folders
        .get(&id)
        .is_some_and(|want| m.folders.get(&id) != Some(want))
}

/// A folder that has left the view and still has a record here (step 6).
fn folder_left(m: &Model, id: FolderId) -> bool {
    m.folders.contains_key(&id) && !m.vault.view.folders.contains_key(&id)
}

/// Keeps pending only the ids a step would still pick: those it could not finish, or
/// that wait for something else.
fn settle(m: &mut Model) {
    let files = if m.track.follow.all {
        every_file(m)
    } else {
        core::mem::take(&mut m.track.follow.files)
    };
    let folders = if m.track.follow.all {
        every_folder(m)
    } else {
        core::mem::take(&mut m.track.follow.folders)
    };
    let files = files
        .into_iter()
        .filter(|id| {
            left(m, *id)
                || restorable(m, *id)
                || misplaced(m, *id)
                || unwritten(m, *id)
                || super::attachments::loses(m, *id)
        })
        .collect();
    let folders = folders
        .into_iter()
        .filter(|id| folder_misplaced(m, *id) || folder_left(m, *id))
        .collect();
    m.track.follow = super::model::Pending {
        all: false,
        files,
        folders,
    };
}

/// Step 1: folders in target order, shallowest first. A folder with a local path moves
/// there with `RenameDir`; one without is created.
async fn folders(cx: &Arc<VaultInner>, m: &mut Model) -> Result<()> {
    // Folders that move may move others with them: once one is out of place, every
    // folder is looked at.
    if pick_folders(m, folder_misplaced).is_empty() {
        return Ok(());
    }
    let mut want: Vec<(FolderId, VaultPath)> = m
        .vault
        .view
        .folders
        .iter()
        .map(|(id, p)| (*id, p.clone()))
        .collect();
    want.sort_by_key(|(_, p)| depth(p));
    // A folder whose path a moving folder still holds waits for it, and one that must
    // move under its own path steps through a free name first: passes repeat while one
    // makes progress (at most twice per folder), so neither waits for the next run of the
    // steps.
    for _ in 0..(2 * want.len()).max(1) {
        let mut progress = false;
        let mut waiting = false;
        for (id, path) in &want {
            let before = m.folders.get(id).cloned();
            if before.as_ref() == Some(path) {
                continue;
            }
            if let Err(error) = folder_to(cx, m, *id, path).await {
                cx.warn(&error);
            }
            let after = m.folders.get(id);
            if after == Some(path) {
                progress = true;
            } else {
                waiting = true;
                progress |= after != before.as_ref();
            }
        }
        if !(progress && waiting) {
            break;
        }
    }
    Ok(())
}

/// Whether `path` lies strictly under the folder `dir` on this device's storage.
fn under(case: CaseMode, path: &VaultPath, dir: &VaultPath) -> bool {
    let (path, dir) = match case {
        CaseMode::Exact => (path.as_str().to_owned(), dir.as_str().to_owned()),
        CaseMode::Key => (
            path.key().as_str().to_owned(),
            dir.key().as_str().to_owned(),
        ),
    };
    path.strip_prefix(&dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// A free hidden name next to `from` (in its folder), for a move that must step aside.
fn temp_next_to(cx: &VaultInner, from: &VaultPath) -> Result<VaultPath> {
    let mut hex = [0u8; 8];
    cx.env().fill_random(&mut hex);
    let name: String = core::iter::once(MOVE_PREFIX.to_owned())
        .chain(hex.iter().map(|b| format!("{b:02x}")))
        .collect();
    Ok(match from.parent() {
        Some(p) => p.join(&name)?,
        None => VaultPath::new(name)?,
    })
}

async fn folder_to(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FolderId,
    path: &VaultPath,
) -> Result<()> {
    // A visible folder still at the path moves away first (next pass).
    let holders: Vec<FolderId> = m
        .folders
        .iter()
        .filter(|(f, p)| **f != id && *p == path)
        .map(|(f, _)| *f)
        .collect();
    if holders
        .iter()
        .any(|f| m.vault.view.folders.get(f).is_some_and(|p| p != path))
    {
        return Ok(());
    }
    let current = m.folders.get(&id).cloned();
    // A rename by case only, on storage that ignores case, finds its own folder at the
    // target: it is still a rename.
    let case_only = current
        .as_ref()
        .is_some_and(|from| same_path(m.case, from, path));
    let target_free = case_only || cx.files().stat(path).await?.is_none();
    if let Some(from) = current.clone().filter(|_| target_free) {
        // A move under its own path (`x` to `x/x`, the view giving `x` to another folder)
        // is not one rename: storage refuses to move a folder into itself. It steps aside
        // to a free hidden name first, through the op log like any move, and the next
        // pass moves it on once the folder that takes its path is there.
        let to = if under(m.case, path, &from) {
            temp_next_to(cx, &from)?
        } else {
            path.clone()
        };
        if let Some(parent) = to.parent() {
            cx.files().create_dir_all(&parent).await?;
        }
        let done = m
            .commit(vec![Row::OpBegin(FileOp::RenameDir {
                folder_id: id,
                from: from.clone(),
                to: to.clone(),
            })])
            .await?;
        let seq = done.ops[0];
        match cx.files().rename(&from, &to, false).await {
            Ok(()) => {
                let mut rows = moved_rows(m, &from, &to);
                rows.push(Row::OpEnd(seq));
                m.commit(rows).await?;
                return Ok(());
            }
            Err(e) if e.kind == StorageErrorKind::NotFound => {
                m.commit(vec![Row::OpEnd(seq)]).await?;
            }
            Err(e) => {
                m.commit(vec![Row::OpEnd(seq)]).await?;
                return Err(e.into());
            }
        }
    }
    cx.files().create_dir_all(path).await?;
    let mut rows: Vec<Row> = holders.into_iter().map(Row::DeleteFolder).collect();
    rows.push(Row::PutFolder(id, path.clone()));
    // The target was there already: the files move one by one, and the old folder is
    // kept as a record no entry has, so step 6 removes it once it is empty (the scan
    // would import it again otherwise).
    if let Some(from) = current.filter(|from| !same_path(m.case, from, path)) {
        rows.push(Row::PutFolder(FolderId::generate(cx.env()), from));
    }
    m.commit(rows).await?;
    Ok(())
}

/// The records of everything under `from` (the folder itself included) moved to `to`.
pub(crate) fn moved_rows(m: &Model, from: &VaultPath, to: &VaultPath) -> Vec<Row> {
    let mut rows = Vec::new();
    for (id, path) in &m.folders {
        if let Some(new) = moved(path, from, to) {
            rows.push(Row::PutFolder(*id, new));
        }
    }
    for (id, record) in &m.files {
        if let Some(new) = record.path.as_ref().and_then(|p| moved(p, from, to)) {
            rows.push(Row::PutFile(
                *id,
                DiskRecord {
                    path: Some(new),
                    ..record.clone()
                },
            ));
        }
    }
    rows
}

/// Confirms the file at a record's path still has the recorded bytes. A changed file is
/// merged first (`Ok(false)`: the caller waits for the next pass); a vanished one has its
/// record dropped.
async fn confirm(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<bool> {
    let Some(record) = m.files.get(&id).cloned() else {
        return Ok(false);
    };
    let Some(path) = record.path.clone() else {
        return Ok(false);
    };
    let Some(stat) = cx.files().stat(&path).await? else {
        m.commit(vec![Row::DeleteFile(id)]).await?;
        return Ok(false);
    };
    if record.stat.unchanged(&stat) {
        return Ok(true);
    }
    match outside::merge_file(cx, m, id, Source::Disk, false).await? {
        Outcome::StatOnly | Outcome::Unchanged => Ok(true),
        _ => Ok(false),
    }
}

/// Step 2: entries that left the view. A trashed one's file goes to `.trash/`, a deleted
/// one's is removed, a merge loser's goes to its keeper or is removed once the keeper
/// holds its text; a loser waiting for the keeper's document keeps its file (E5).
async fn left_view(cx: &Arc<VaultInner>, m: &mut Model) -> Result<bool> {
    let ids = pick_files(m, left);
    let mut again = false;
    for id in ids {
        match leave(cx, m, id).await {
            Ok(a) => again |= a,
            Err(error) => cx.warn(&error),
        }
    }
    Ok(again)
}

async fn leave(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<bool> {
    let Some(rec) = m.vault.snapshot.files.get(&id).cloned() else {
        return Ok(false);
    };
    let keeper = m.vault.view.resolve(id);
    if keeper != id {
        // A note's file waits until its text is in the keeper: both documents here and
        // the merge written down to the keeper (the twin merges apply the text with it).
        if rec.kind == FileKind::Note
            && !(m.stored.contains(&keeper)
                && m.stored.contains(&id)
                && m.vault.view.written(id) == keeper)
        {
            return stand_in(cx, m, id, keeper).await;
        }
        if !confirm(cx, m, id).await? {
            return Ok(true);
        }
        // An attachment member whose bytes this device changed before it saw the merge,
        // and its keeper never saw: they are kept as a copy (E34), not removed and not
        // standing for the keeper, whatever the keeper's state (E34c).
        if rec.kind == FileKind::Attachment
            && let Some(kept) = keep_lost(cx, m, id, keeper).await?
        {
            return Ok(kept);
        }
        // A keeper that is live but shows nowhere yet (its folder has not arrived), or
        // that a change brought back, still has this file to stand for it.
        let keeper_live = m.vault.view.revived.contains(&keeper)
            || m.vault
                .snapshot
                .files
                .get(&keeper)
                .is_some_and(|r| !r.has_deletes());
        if keeper_live && !m.vault.view.files.contains_key(&keeper) {
            #[cfg(test)]
            super::testkit::probe("member keeps its file while its keeper is hidden");
            return Ok(false);
        }
        // Where the keeper has no file here, this one stands for it: it moves to the
        // keeper's path and its record becomes the keeper's, so the file keeps its bytes
        // and envelope, and Obsidian sees a rename (E5a on B).
        if stand_in(cx, m, id, keeper).await? {
            return Ok(true);
        }
        let rows = super::after::carry(m, id, keeper).await?;
        if !rows.is_empty() {
            m.commit(rows).await?;
            return Ok(false);
        }
        // A suspended member's bytes are in no document: its text is in the keeper, but
        // not those bytes. They become a copy beside the keeper, as E22a's (P1-02r).
        if let Some(kept) = keep_suspended(cx, m, id, keeper).await? {
            return Ok(kept);
        }
        return remove(cx, m, id).await.map(|()| false);
    }
    // Brought back by the view, or live, but not visible: its folder has not arrived.
    if m.vault.view.revived.contains(&id) {
        #[cfg(test)]
        super::testkit::probe(if has_doc(m, id) {
            "brought-back note keeps its file while hidden"
        } else {
            "brought-back attachment keeps its file while hidden"
        });
        return Ok(false);
    }
    // The deletes that still apply decide the mode (P1-02l): for good when one of them is.
    match m.vault.view.dead.get(&id).copied() {
        Some(DeleteMode::Trash) => {
            if has_doc(m, id) && m.dirty.contains(&id) {
                if flush::flush_note(cx, m, id).await? {
                    return Ok(true);
                }
            } else if !confirm(cx, m, id).await? {
                return Ok(true);
            } else if give_back(m, id).await? {
                return Ok(false);
            } else if let Some(kept) = keep_lost(cx, m, id, id).await? {
                return Ok(kept);
            }
            to_trash(cx, m, id).await?;
            Ok(false)
        }
        Some(_) => {
            if !confirm(cx, m, id).await? {
                return Ok(true);
            }
            if give_back(m, id).await? {
                return Ok(false);
            }
            if let Some(kept) = keep_lost(cx, m, id, id).await? {
                return Ok(kept);
            }
            if let Some(kept) = keep_suspended(cx, m, id, id).await? {
                return Ok(kept);
            }
            remove(cx, m, id).await?;
            Ok(false)
        }
        None => Ok(false),
    }
}

/// A trashed or deleted attachment whose file is at the path of a visible attachment with
/// the same bytes and no file here: the file is that entry's, and its record goes to it.
/// This is a twin's file that stood for its keeper while the view merged the two (E5),
/// left without a keeper when the keeper was trashed or deleted before the mark was
/// written: the group dissolved, and the member shows again at that path (P1-02n, once
/// Known limit 20). The file stays where it is; the keeper has none here, as a trashed
/// keeper whose member's file was removed has none (Known limit 19), and its bytes are
/// the member's. Returns whether it gave the record away.
async fn give_back(m: &mut Model, id: FileId) -> Result<bool> {
    if has_doc(m, id) {
        return Ok(false);
    }
    let Some(record) = m.files.get(&id).cloned() else {
        return Ok(false);
    };
    let Some(path) = record.path.clone() else {
        return Ok(false);
    };
    let attachment = |m: &Model, f: FileId| {
        m.vault
            .snapshot
            .files
            .get(&f)
            .is_some_and(|r| r.kind == FileKind::Attachment)
    };
    let Some(member) = m
        .vault
        .view
        .file_at(&path, m.case)
        .filter(|f| *f != id && !m.files.contains_key(f))
    else {
        return Ok(false);
    };
    let same = m
        .vault
        .snapshot
        .files
        .get(&member)
        .and_then(|r| r.blob.as_ref())
        .is_some_and(|b| b.hash == record.hash);
    if !same || !attachment(m, id) || !attachment(m, member) || record.suspended {
        return Ok(false);
    }
    #[cfg(test)]
    super::testkit::probe("member takes its file back from a trashed or deleted keeper");
    m.commit(vec![Row::DeleteFile(id), Row::PutFile(member, record)])
        .await?;
    Ok(true)
}

/// A note whose file is not UTF-8 any more has a suspended record: those bytes are in no
/// document, and a delete for good made on another device named only the note's text. So
/// they are not removed: they become a copy held as bytes next to the entry `beside`
/// (`id` itself, or its group's keeper), as E34's bytes do, and stay where they are when
/// the copy cannot be written now (E22a). A twin member's text is in its keeper, but
/// those bytes are not, so its file is kept the same way (P1-02r). `Some(again)` when the
/// file was kept, `None` when it may go. A delete made on this device removes the file
/// itself ([`remove_suspended`]), and comes here only when that removal did not happen.
async fn keep_suspended(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    beside: FileId,
) -> Result<Option<bool>> {
    if !m
        .files
        .get(&id)
        .is_some_and(|r| r.suspended && r.path.is_some())
    {
        return Ok(None);
    }
    if cx.check_writable(m).is_ok() && super::attachments::copy(m, id, beside).await? {
        return Ok(Some(true));
    }
    Ok(Some(false))
}

/// A delete for good made on this device removes the file of a suspended note with the
/// delete, after its commit: the user deleted that note on the device that holds those
/// bytes. A file changed since its record is left to the next step, which merges it
/// first; one that cannot be removed now stays, and becomes a copy there (E22a).
pub(crate) async fn remove_suspended(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) {
    let Some(record) = m.files.get(&id).filter(|r| r.suspended).cloned() else {
        return;
    };
    let Some(path) = record.path.clone() else {
        return;
    };
    let removed = match cx.files().stat(&path).await {
        Ok(Some(stat)) if record.stat.unchanged(&stat) => {
            super::ops::remove_file(cx, m, id, &path, record.hash).await
        }
        Ok(_) => Ok(()),
        Err(e) => Err(e.into()),
    };
    if let Err(error) = removed {
        cx.warn(&error);
    }
}

/// E34's check where a file held as bytes would leave: bytes that lost the `blob`
/// register of `beside` (`id` itself, or its group's keeper) to a write that had not seen
/// them exist only here, so they become a copy, and stay where they are when the copy
/// cannot be written now (the note's Attachments, rule 3). `Some(again)` when the file
/// was kept, `None` when it may go. A delete removes only bytes its replica named, or
/// bytes a change it named had replaced.
async fn keep_lost(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    beside: FileId,
) -> Result<Option<bool>> {
    if has_doc(m, id) {
        return Ok(None);
    }
    let blob = m
        .vault
        .snapshot
        .files
        .get(&beside)
        .and_then(|r| r.blob.clone());
    if !m
        .files
        .get(&id)
        .is_some_and(|r| super::attachments::lost(r, blob.as_ref()))
    {
        return Ok(None);
    }
    #[cfg(test)]
    let hidden = !m.vault.view.files.contains_key(&beside);
    if cx.check_writable(m).is_ok() && super::attachments::copy(m, id, beside).await? {
        #[cfg(test)]
        super::testkit::probe(match (id == beside, hidden) {
            (true, _) => "copy of a trashed or deleted entry",
            (false, true) => "copy of a member of a hidden keeper",
            (false, false) => "copy of a member",
        });
        return Ok(Some(true));
    }
    #[cfg(test)]
    super::testkit::probe("lost file kept, its copy not written");
    Ok(Some(false))
}

/// A twin group's member keeps its file while the keeper has none here: the file stands
/// for the keeper on this device (E5) and follows the keeper's path. A keeper renamed
/// meanwhile must not leave it holding a path the view gave to another entry, whose file
/// could then never be written; and once the member's text is in the keeper, the file at
/// the keeper's path becomes the keeper's (E5a). `Ok(true)`: an untracked file in the way
/// was imported.
async fn stand_in(cx: &Arc<VaultInner>, m: &mut Model, id: FileId, keeper: FileId) -> Result<bool> {
    let Some(want) = m.vault.view.files.get(&keeper).cloned() else {
        return Ok(false);
    };
    let Some(from) = m.files.get(&id).and_then(|r| r.path.clone()) else {
        return Ok(false);
    };
    // The keeper has its own file here, or another stand-in has its path already.
    if m.files.contains_key(&keeper)
        || same_path(m.case, &from, &want)
        || m.record_at(&want).is_some()
    {
        return Ok(false);
    }
    move_file(cx, m, id, &from, &want).await
}

async fn remove(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<()> {
    let Some(record) = m.files.get(&id).cloned() else {
        return Ok(());
    };
    let Some(path) = record.path else {
        return Ok(());
    };
    super::ops::remove_file(cx, m, id, &path, record.hash).await
}

/// A free name in `.trash/` for `name`.
async fn trash_name(cx: &VaultInner, name: &str) -> Result<VaultPath> {
    let dir = VaultPath::new(TRASH)?;
    cx.files().create_dir_all(&dir).await?;
    let first = dir.join(name)?;
    if cx.files().stat(&first).await?.is_none() {
        return Ok(first);
    }
    let taken = cx
        .files()
        .list(Some(&dir), false)
        .await?
        .iter()
        .map(|e| name_key(e.path.file_name()))
        .collect();
    dir.join(&free_name(name, false, &taken))
}

async fn to_trash(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<()> {
    let Some(record) = m.files.get(&id).cloned() else {
        return Ok(());
    };
    let Some(from) = record.path.clone() else {
        return Ok(());
    };
    let to = trash_name(cx, from.file_name()).await?;
    move_file(cx, m, id, &from, &to).await.map(|_| ())
}

/// One file move through the op log. `Ok(true)`: the target was held by an untracked
/// file, which is imported now.
async fn move_file(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    from: &VaultPath,
    to: &VaultPath,
) -> Result<bool> {
    let Some(record) = m.files.get(&id).cloned() else {
        return Ok(false);
    };
    let case_only = same_path(m.case, from, to);
    if !case_only && cx.files().stat(to).await?.is_some() {
        return taken(cx, m, to).await;
    }
    if let Some(parent) = to.parent() {
        cx.files().create_dir_all(&parent).await?;
    }
    // Whether the file still holds what its record says. A file changed outside the app
    // keeps its recorded stat at the new path, so the change is still seen and merged:
    // recording the moved file's stat would hide it from the scan, and the flush would
    // find the bytes changed with no outside change to merge, again and again.
    let known = cx
        .files()
        .stat(from)
        .await?
        .is_some_and(|s| record.stat.unchanged(&s));
    let done = m
        .commit(vec![Row::OpBegin(FileOp::Rename {
            file_id: id,
            from: from.clone(),
            to: to.clone(),
            hash: record.hash,
        })])
        .await?;
    let seq = done.ops[0];
    match cx.files().rename(from, to, false).await {
        Ok(()) => {
            let stat = if known {
                cx.files().stat(to).await?.unwrap_or(record.stat.clone())
            } else {
                record.stat.clone()
            };
            m.commit(vec![
                Row::PutFile(id, moved_record(record, to.clone(), stat)),
                Row::OpEnd(seq),
            ])
            .await?;
            Ok(false)
        }
        Err(e) if e.kind == StorageErrorKind::AlreadyExists => {
            m.commit(vec![Row::OpEnd(seq)]).await?;
            taken(cx, m, to).await
        }
        Err(e) if e.kind == StorageErrorKind::NotFound => {
            // The file went meanwhile: the scan sees to it.
            m.commit(vec![Row::OpEnd(seq)]).await?;
            Ok(false)
        }
        Err(e) => {
            m.commit(vec![Row::OpEnd(seq)]).await?;
            Err(e.into())
        }
    }
}

/// The record of a file now at `to`: in `.trash/` it has no vault path.
pub(crate) fn moved_record(
    record: DiskRecord,
    to: VaultPath,
    stat: crate::storage::FileStat,
) -> DiskRecord {
    if in_trash(&to) {
        DiskRecord {
            path: None,
            trash_path: Some(to),
            stat,
            ..record
        }
    } else {
        DiskRecord {
            path: Some(to),
            trash_path: None,
            stat,
            ..record
        }
    }
}

/// A target held by a file the core does not track: imported, with a `Warning`.
async fn taken(cx: &Arc<VaultInner>, m: &mut Model, to: &VaultPath) -> Result<bool> {
    if to.is_hidden() || m.record_at(to).is_some() {
        return Ok(false);
    }
    cx.warn(&crate::error::Error::AlreadyExists {
        code: crate::api::ErrorCode::File,
        target: crate::error::Target::Path(to.clone()),
    });
    super::scan::import_paths(cx, m, vec![to.clone()]).await?;
    Ok(true)
}

/// Step 3: an entry back in the view whose file this device put in `.trash/` gets it
/// back when it still has the recorded bytes (envelope kept); otherwise the record goes
/// and the file is written from the document.
async fn restores(cx: &Arc<VaultInner>, m: &mut Model) -> Result<bool> {
    let back: Vec<(FileId, VaultPath, VaultPath)> = pick_files(m, restorable)
        .into_iter()
        .filter_map(|id| {
            Some((
                id,
                m.files.get(&id)?.trash_path.clone()?,
                m.vault.view.files.get(&id)?.clone(),
            ))
        })
        .collect();
    let mut again = false;
    for (id, trash, want) in back {
        match restore_one(cx, m, id, &trash, &want).await {
            Ok(a) => again |= a,
            Err(error) => cx.warn(&error),
        }
        // Bytes taken back for an entry a change brought back may have lost its `blob`
        // register: the step runs again, so E34's check sees them at their path.
        let bytes = !has_doc(m, id) && m.files.get(&id).is_some_and(|r| r.path.is_some());
        #[cfg(test)]
        if bytes {
            super::testkit::probe("bytes taken back from the trash");
        }
        again |= bytes;
    }
    Ok(again)
}

async fn restore_one(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    trash: &VaultPath,
    want: &VaultPath,
) -> Result<bool> {
    let hash = m.files.get(&id).map(|r| r.hash);
    let same = match cx.files().read(trash).await {
        Ok(bytes) => Some(crate::model::Hash::of(&bytes)) == hash,
        Err(e) if e.kind == StorageErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    if !same {
        m.commit(vec![Row::DeleteFile(id)]).await?;
        return Ok(false);
    }
    move_file(cx, m, id, trash, want).await
}

/// Step 4: visible files whose local path differs. A move waits while another tracked
/// file that moves too holds its target; a cycle is broken by moving one file to a
/// hidden temporary name in its folder first.
async fn moves(cx: &Arc<VaultInner>, m: &mut Model) -> Result<bool> {
    let mut todo: Vec<(FileId, VaultPath)> = pick_files(m, misplaced)
        .into_iter()
        .filter_map(|id| Some((id, m.vault.view.files.get(&id)?.clone())))
        .collect();
    let mut again = false;
    let mut rounds = todo.len() * 3 + 4;
    while !todo.is_empty() && rounds > 0 {
        rounds -= 1;
        let holder = |m: &Model, id: FileId, want: &VaultPath| {
            m.files
                .iter()
                .find(|(other, r)| {
                    **other != id && r.path.as_ref().is_some_and(|p| same_path(m.case, p, want))
                })
                .map(|(other, _)| *other)
        };
        // Moves blocked by a file that is not moving are left for later.
        let moving: std::collections::BTreeSet<FileId> = todo.iter().map(|(id, _)| *id).collect();
        todo.retain(|(id, want)| holder(m, *id, want).is_none_or(|h| moving.contains(&h)));
        let ready = todo
            .iter()
            .position(|(id, want)| holder(m, *id, want).is_none());
        let (id, to) = if let Some(i) = ready {
            todo.remove(i)
        } else {
            let Some((id, _)) = todo.first().cloned() else {
                break;
            };
            let Some(from) = m.files.get(&id).and_then(|r| r.path.clone()) else {
                todo.remove(0);
                continue;
            };
            (id, temp_next_to(cx, &from)?)
        };
        let Some(from) = m.files.get(&id).and_then(|r| r.path.clone()) else {
            continue;
        };
        match move_file(cx, m, id, &from, &to).await {
            Ok(a) => again |= a,
            Err(error) => {
                cx.warn(&error);
                todo.retain(|(t, _)| *t != id);
            }
        }
    }
    Ok(again)
}

/// Step 5: visible notes with a document here and no file record are written.
async fn writes(cx: &Arc<VaultInner>, m: &mut Model) -> Result<bool> {
    let ids = pick_files(m, unwritten);
    let mut again = false;
    for id in ids {
        match flush::write_note(cx, m, id).await {
            Ok(Written::Exists) => {
                if let Some(path) = m.vault.view.files.get(&id).cloned() {
                    match taken(cx, m, &path).await {
                        Ok(a) => again |= a,
                        Err(error) => cx.warn(&error),
                    }
                }
            }
            Ok(_) => {}
            Err(error) => cx.warn(&error),
        }
    }
    Ok(again)
}

/// Step 6: folders that left the view are removed when empty, deepest first; a record
/// another visible folder now has the path of gives way.
async fn remove_folders(cx: &Arc<VaultInner>, m: &mut Model) -> Result<()> {
    let mut gone: Vec<(FolderId, VaultPath)> = pick_folders(m, folder_left)
        .into_iter()
        .filter_map(|id| Some((id, m.folders.get(&id)?.clone())))
        .collect();
    gone.sort_by_key(|(_, p)| core::cmp::Reverse(depth(p)));
    for (id, path) in gone {
        if let Err(error) = remove_folder(cx, m, id, &path).await {
            cx.warn(&error);
        }
    }
    Ok(())
}

async fn remove_folder(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FolderId,
    path: &VaultPath,
) -> Result<()> {
    if let Some(other) = m.vault.folder_at(path) {
        let mut rows = vec![Row::DeleteFolder(id)];
        if !m.folders.contains_key(&other) {
            rows.push(Row::PutFolder(other, path.clone()));
        }
        m.commit(rows).await?;
        return Ok(());
    }
    match cx.files().remove_dir(path, false).await {
        Ok(()) => {}
        Err(e) if e.kind == StorageErrorKind::NotFound => {}
        Err(e) if e.kind == StorageErrorKind::NotEmpty => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    m.commit(vec![Row::DeleteFolder(id)]).await?;
    Ok(())
}
