//! The scan: files found on storage that the core does not track are imported, tracked
//! files whose stat changed are merged as outside changes, and tracked files that are
//! gone are trashed, behind the mass-delete guard.
//!
//! The listing is read without the lock. Each batch then takes the lock, confirms every
//! decision with a fresh `stat`, skips paths an op-log row is changing, releases the lock
//! and yields. A note whose merge needs the remote fetch (step 4) is merged after its
//! batch, through [`merge_with_fetch`], which never awaits the fetch under the lock.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

use super::VaultInner;
use super::model::{DiskRecord, Model};
use super::outside::{self, Outcome};
use super::persist::{self, DocKey, FileOp, Row, Source};
use crate::api::{ErrorCode, Event, FileId, FileKind, LineageId, Origin, VaultPath};
use crate::error::{Error, Result, Target};
use crate::model::envelope::{self, Decoded};
use crate::model::genesis::{genesis_id, genesis_update};
use crate::model::vaultdoc::{Blob, Delete, FileRec, FolderState, Reg};
use crate::model::{FolderId, Hash};
use crate::storage::{EntryKind, FileStat, StorageErrorKind};
use yrs::updates::encoder::Encode;

/// Files per batch: one vault transaction and one lock hold each.
pub(crate) const BATCH: usize = 200;

/// The guard: more than this many files gone at once ...
pub(crate) const MASS_DELETE_FILES: usize = 50;
/// ... and more than this share of the tracked files (in percent) are held, not trashed.
pub(crate) const MASS_DELETE_PERCENT: usize = 20;

/// When every tracked file of more than this many is gone, they are held too.
pub(crate) const MASS_DELETE_FEW: usize = 3;

/// The paths an op-log row left in state is changing (only `op_log` is read).
async fn in_flight(m: &Model) -> Result<BTreeSet<VaultPath>> {
    let ops = m.state.read(persist::load_ops).await?;
    Ok(ops
        .iter()
        .flat_map(|(_, op): &(i64, FileOp)| op.paths().into_iter().cloned())
        .collect())
}

/// The entry whose disk record is at `path`, by key when storage ignores case.
fn tracked(m: &Model, path: &VaultPath) -> Option<FileId> {
    m.record_at(path)
}

/// The whole scan.
pub(crate) async fn scan(cx: &Arc<VaultInner>) -> Result<()> {
    scan_weak(&Arc::downgrade(cx)).await
}

/// The scan, holding the vault only for each step: a vault that is closing or dropped
/// stops it (`Closed`) between steps.
pub(crate) async fn scan_weak(weak: &Weak<VaultInner>) -> Result<()> {
    let upgrade = || -> Result<Arc<VaultInner>> {
        let cx = weak.upgrade().ok_or(Error::Closed)?;
        cx.check_open()?;
        Ok(cx)
    };
    let (files, listed, listed_dirs) = {
        let cx = upgrade()?;
        {
            let m = cx.model.lock().await;
            if cx.config.options.read_only || m.read_only {
                return Ok(());
            }
        }
        let entries = cx.files().list(None, true).await?;
        let mut dirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries {
            if entry.path.is_hidden() {
                continue;
            }
            match entry.stat.kind {
                EntryKind::Dir => dirs.push(entry.path),
                _ => files.push(entry.path),
            }
        }
        dirs.sort_by_key(|p| p.as_str().matches('/').count());
        files.sort();
        let listed: BTreeSet<VaultPath> = files.iter().cloned().collect();
        let listed_dirs: BTreeSet<VaultPath> = dirs.iter().cloned().collect();
        let mut m = cx.lock_model().await;
        let known: BTreeSet<String> = m.folders.values().map(|p| m.path_key(p)).collect();
        let new: Vec<VaultPath> = dirs
            .into_iter()
            .filter(|d| !known.contains(&m.path_key(d)))
            .collect();
        if !new.is_empty() {
            import_paths(&cx, &mut m, new).await?;
            super::after::after_change(&cx, &mut m, Origin::Disk).await?;
        }
        (files, listed, listed_dirs)
    };
    let total = u32::try_from(files.len()).unwrap_or(u32::MAX);
    let mut done = 0u32;
    for batch in files.chunks(BATCH) {
        let cx = upgrade()?;
        let fetch = {
            let mut m = cx.lock_model().await;
            let busy = in_flight(&m).await?;
            let mut new = Vec::new();
            let mut fetch = Vec::new();
            for path in batch {
                if busy.contains(path) {
                    continue;
                }
                match look_at(&cx, &mut m, path).await {
                    Ok(Found::New) => new.push(path.clone()),
                    Ok(Found::NeedFetch(id)) => fetch.push(id),
                    Ok(Found::Done) => {}
                    Err(error) => cx.warn(&error),
                }
            }
            if !new.is_empty() {
                import_paths(&cx, &mut m, new).await?;
            }
            super::after::after_change(&cx, &mut m, Origin::Disk).await?;
            fetch
        };
        for id in fetch {
            if let Err(error) = merge_with_fetch(&cx, id, Source::Disk).await {
                cx.warn(&error);
            }
        }
        done = done.saturating_add(u32::try_from(batch.len()).unwrap_or(u32::MAX));
        cx.emit(&Event::ScanProgress { done, total });
        let env = Arc::clone(&cx.config.env);
        drop(cx);
        env.yield_now().await;
    }
    let cx = upgrade()?;
    let mut m = cx.lock_model().await;
    let empty = listed.is_empty() && listed_dirs.is_empty();
    vanished(&cx, &mut m, &listed, &listed_dirs, empty).await
}

enum Found {
    Done,
    New,
    NeedFetch(FileId),
}

/// One listed file, under the lock, with a fresh `stat`.
async fn look_at(cx: &Arc<VaultInner>, m: &mut Model, path: &VaultPath) -> Result<Found> {
    let Some(stat) = cx.files().stat(path).await? else {
        return Ok(Found::Done);
    };
    if stat.kind == EntryKind::Dir {
        return Ok(Found::Done);
    }
    if let Some(id) = tracked(m, path) {
        if m.files.get(&id).and_then(|r| r.path.as_ref()) != Some(path) {
            respell(m, id, path).await?;
        }
        return merge_tracked(cx, m, id).await;
    }
    // An entry held with no file (the guard) whose file is back: reattached and merged.
    let held = m.vault.view.file_at(path, m.case).filter(|id| {
        m.files
            .get(id)
            .is_some_and(|r| r.path.is_none() && r.trash_path.is_none())
    });
    if let Some(id) = held
        && let Some(record) = m.files.get(&id).cloned()
    {
        m.commit(vec![Row::PutFile(
            id,
            DiskRecord {
                path: Some(path.clone()),
                ..record
            },
        )])
        .await?;
        return merge_tracked(cx, m, id).await;
    }
    Ok(Found::New)
}

/// A tracked file listed under another spelling of its path: storage ignores case and the
/// file was renamed outside, by case only. The record takes the listed spelling, and the
/// entry the listed name, as for a rename made in the app.
async fn respell(m: &mut Model, id: FileId, path: &VaultPath) -> Result<()> {
    let Some(record) = m.files.get(&id).cloned() else {
        return Ok(());
    };
    let mut rows = Vec::new();
    let name = path.file_name().to_owned();
    let renamed = m
        .vault
        .view
        .files
        .get(&id)
        .is_some_and(|p| p.file_name() != name);
    if renamed && let Some(rec) = m.vault.snapshot.files.get(&id).cloned() {
        let rev = m.vault.snapshot.max_rev() + 1;
        let commit = m.change_vault(Source::Disk, |vd, txn| {
            vd.set_file_name(txn, id, &Reg::user(name, rev, rec.name.rev));
        });
        rows.extend(commit.map(Row::Commit));
    }
    rows.push(Row::PutFile(
        id,
        DiskRecord {
            path: Some(path.clone()),
            ..record
        },
    ));
    m.commit(rows).await?;
    Ok(())
}

async fn merge_tracked(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<Found> {
    match outside::merge_file(cx, m, id, Source::Disk, false).await? {
        Outcome::NeedFetch => Ok(Found::NeedFetch(id)),
        Outcome::Merged { write: true } => {
            if super::flush::flush_note(cx, m, id).await? {
                super::after::after_change(cx, m, Origin::Disk).await?;
            }
            Ok(Found::Done)
        }
        Outcome::Unchanged if m.dirty.contains(&id) => {
            cx.arm_flush();
            Ok(Found::Done)
        }
        Outcome::Bytes | Outcome::ConflictCopy => {
            super::after::after_change(cx, m, Origin::Disk).await?;
            Ok(Found::Done)
        }
        _ => Ok(Found::Done),
    }
}

/// The outside change of one note, with step 4's fetch: the lock is dropped while the
/// fetch runs, then the steps start again from step 1.
pub(crate) async fn merge_with_fetch(
    cx: &Arc<VaultInner>,
    id: FileId,
    source: Source,
) -> Result<()> {
    let mut fetched = false;
    for _ in 0..4 {
        let outcome = {
            let mut m = cx.lock_model().await;
            let outcome = outside::merge_file(cx, &mut m, id, source, fetched).await?;
            match outcome {
                Outcome::Merged { write: true } => {
                    if super::flush::flush_note(cx, &mut m, id).await? {
                        super::after::after_change(cx, &mut m, source.origin()).await?;
                    }
                }
                Outcome::Bytes | Outcome::ConflictCopy => {
                    super::after::after_change(cx, &mut m, source.origin()).await?;
                }
                _ => {}
            }
            outcome
        };
        if outcome != Outcome::NeedFetch {
            return Ok(());
        }
        let Some(fetch) = cx.fetcher() else {
            fetched = true;
            continue;
        };
        let items = fetch.fetch(id).await;
        let mut m = cx.lock_model().await;
        super::replica::apply_items(cx, &mut m, items).await?;
        fetched = true;
    }
    Ok(())
}

/// Merges the file of the note at `path` as it is now, for `write_file` (E23): bytes a
/// caller made from that file carry a change made outside the app, and taken over a
/// document without it, they would bring it a second time when the write meets the
/// changed file. The merged text is not written: the write's own merge takes the file's
/// text as its base (`write_onto_note`), and a flush between would make the document's
/// in-app edits look like the base the caller removed them from. Returns the model locked,
/// so that nothing writes the file before the write's merge; only step 4's fetch is
/// awaited without the lock.
pub(crate) async fn merge_before_write<'a>(
    cx: &'a Arc<VaultInner>,
    path: &VaultPath,
) -> Result<async_lock::MutexGuard<'a, Model>> {
    let mut m = cx.lock_model().await;
    let mut fetched = false;
    for _ in 0..4 {
        if cx.check_writable(&m).is_err() {
            break;
        }
        let Some(id) = m
            .vault
            .view
            .file_at(path, m.case)
            .filter(|id| outside::has_doc(&m, *id))
        else {
            break;
        };
        match outside::merge_file(cx, &mut m, id, Source::Disk, fetched).await? {
            Outcome::NeedFetch => {
                drop(m);
                let items = match cx.fetcher() {
                    Some(fetch) => Some(fetch.fetch(id).await),
                    None => None,
                };
                m = cx.lock_model().await;
                if let Some(items) = items {
                    super::replica::apply_items(cx, &mut m, items).await?;
                }
                fetched = true;
            }
            Outcome::Bytes | Outcome::ConflictCopy => {
                super::after::after_change(cx, &mut m, Origin::Disk).await?;
                break;
            }
            _ => break,
        }
    }
    Ok(m)
}

/// Imports files and folders the core does not track, in one vault transaction with one
/// `rev`. A note gets its genesis written straight to state (no document is kept); an
/// attachment, or a note that is not UTF-8, gets a `blob`.
pub(crate) async fn import_paths(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    paths: Vec<VaultPath>,
) -> Result<()> {
    let rev = m.vault.snapshot.max_rev() + 1;
    let mut folders = Vec::new();
    let mut files: Vec<(FileId, FileRec)> = Vec::new();
    let mut rows = Vec::new();
    for path in paths {
        if path.is_hidden() || tracked(m, &path).is_some() {
            continue;
        }
        let Some(stat) = cx.files().stat(&path).await? else {
            continue;
        };
        if stat.kind == EntryKind::Dir {
            if m.vault.view.folder_at(&path).is_none() {
                super::ops::ensure_folders(m, Some(&path), rev, false, &mut folders)?;
            }
            continue;
        }
        let bytes = match cx.files().read(&path).await {
            Ok(bytes) => bytes,
            Err(e) if e.kind == StorageErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        let parent =
            super::ops::ensure_folders(m, path.parent().as_ref(), rev, false, &mut folders)?;
        let (rec, record, base) = new_entry(&path, stat, &bytes, rev, parent);
        let id = FileId::generate(&*m.env);
        if rec.kind == FileKind::Note && rec.genesis.is_none() && rec.blob.is_some() {
            cx.warn(&outside::not_editable(id));
        }
        if let Some(base) = base {
            rows.push(Row::EnsureDoc {
                doc: DocKey::Note(id),
                lineage: Some(LineageId::generate(&*m.env)),
                base,
            });
        }
        rows.push(Row::PutFile(id, record));
        files.push((id, rec));
    }
    for (id, _, path) in &folders {
        if cx
            .files()
            .stat(path)
            .await?
            .is_some_and(|s| s.kind == EntryKind::Dir)
        {
            rows.push(Row::PutFolder(*id, path.clone()));
        }
    }
    if files.is_empty() && folders.is_empty() {
        return Ok(());
    }
    let commit = m.change_vault(Source::Import, |vd, txn| {
        for (id, rec, _) in &folders {
            vd.insert_folder(txn, *id, rec);
        }
        for (id, rec) in &files {
            vd.insert_file(txn, *id, rec);
        }
    });
    let mut all: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    all.append(&mut rows);
    m.commit(all).await?;
    Ok(())
}

/// The entry, disk record and genesis base for an imported file.
fn new_entry(
    path: &VaultPath,
    stat: FileStat,
    bytes: &[u8],
    rev: u64,
    parent: crate::model::vaultdoc::Parent,
) -> (FileRec, DiskRecord, Option<Vec<u8>>) {
    let hash = Hash::of(bytes);
    let size = stat.size;
    let decoded = path.is_note().then(|| envelope::decode(bytes));
    let (genesis, blob, envelope, base) = match decoded {
        Some(Decoded::Text { text, envelope }) => (
            genesis_id(&text),
            None,
            Some(envelope),
            Some(genesis_update(&text)),
        ),
        _ => (None, Some(Blob::after(None, hash, size)), None, None),
    };
    let rec = FileRec {
        kind: if path.is_note() {
            FileKind::Note
        } else {
            FileKind::Attachment
        },
        name: Reg::user(path.file_name().to_owned(), rev, 0),
        parent: Reg::user(parent, rev, 0),
        deletes: std::collections::BTreeMap::new(),
        first: genesis.is_some().then(|| path.clone()),
        genesis,
        blob,
        marks: std::collections::BTreeMap::new(),
    };
    let record = DiskRecord {
        path: Some(path.clone()),
        stat,
        hash,
        envelope,
        trash_path: None,
        suspended: false,
    };
    (rec, record, base)
}

/// The trash this device writes for an entry whose file went: the note document's state
/// vector, or the version its `blob` register holds (hash and `seen`: the version this
/// replica names, whether or not its bytes are here: the note's Attachments, rule 6), or
/// the recorded hash.
async fn gone_here(m: &mut Model, id: FileId) -> Result<Delete> {
    if outside::has_doc(m, id) {
        return Ok(Delete::new(false, m.note_sv(id).await?.encode_v1()));
    }
    let blob = m.vault.snapshot.files.get(&id).and_then(|r| r.blob.clone());
    if let Some(blob) = blob {
        return Ok(Delete::of_bytes(false, Some(&blob), blob.hash));
    }
    Ok(Delete::new(
        false,
        m.files
            .get(&id)
            .map_or_else(Vec::new, |r| r.hash.0.to_vec()),
    ))
}

/// Tracked files and folders the listing did not show, each confirmed gone with a fresh
/// `stat`. A dirty note's file is written again. The rest is trashed, unless the guard
/// holds them: more than [`MASS_DELETE_FILES`] files and more than
/// [`MASS_DELETE_PERCENT`] percent of the tracked ones, or every tracked file of more than
/// [`MASS_DELETE_FEW`], or anything at all when the whole listing came back empty
/// (`empty`). Held entries stay live with no file (`dm_file.path` NULL), a `Warning`
/// (`massDeleteHeld`) is sent, and the next scan decides again.
async fn vanished(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    listed: &BTreeSet<VaultPath>,
    listed_dirs: &BTreeSet<VaultPath>,
    empty: bool,
) -> Result<()> {
    let busy = in_flight(m).await?;
    let mut gone: Vec<FileId> = Vec::new();
    let candidates: Vec<(FileId, Option<VaultPath>)> = m
        .files
        .iter()
        .filter_map(|(id, r)| match &r.path {
            Some(p) if !listed.contains(p) && !busy.contains(p) => Some((*id, Some(p.clone()))),
            None if r.trash_path.is_none() && m.vault.view.files.contains_key(id) => {
                Some((*id, None))
            }
            _ => None,
        })
        .collect();
    for (id, path) in candidates {
        if let Some(path) = path
            && cx.files().stat(&path).await?.is_some()
        {
            continue;
        }
        if outside::has_doc(m, id) && m.dirty.contains(&id) {
            // Never trashed: the file is written again.
            if let Err(error) = super::flush::flush_note(cx, m, id).await {
                cx.warn(&error);
            }
            continue;
        }
        gone.push(id);
    }
    let tracked = m.files.values().filter(|r| r.trash_path.is_none()).count();
    let held = !gone.is_empty()
        && ((gone.len() > MASS_DELETE_FILES && gone.len() * 100 > tracked * MASS_DELETE_PERCENT)
            || (gone.len() >= tracked && tracked > MASS_DELETE_FEW)
            || empty);
    if held {
        let rows = gone
            .iter()
            .filter_map(|id| {
                let record = m.files.get(id)?.clone();
                Some(Row::PutFile(
                    *id,
                    DiskRecord {
                        path: None,
                        ..record
                    },
                ))
            })
            .collect();
        m.commit(rows).await?;
        cx.warn(&Error::Conflict {
            code: ErrorCode::MassDeleteHeld,
            target: Target::None,
        });
        return Ok(());
    }
    let mut states = Vec::new();
    for id in &gone {
        if m.vault.view.files.contains_key(id) {
            states.push((*id, gone_here(m, *id).await?));
        }
    }
    // Tracked folders that are gone: their entries are deleted (a folder with a live
    // entry still shows, and is made again).
    let dirs: Vec<(FolderId, VaultPath)> = m
        .folders
        .iter()
        .filter(|(_, p)| !listed_dirs.contains(*p))
        .map(|(id, p)| (*id, p.clone()))
        .collect();
    let mut dirs_gone = Vec::new();
    for (id, path) in dirs {
        if cx.files().stat(&path).await?.is_none() {
            dirs_gone.push(id);
        }
    }
    if states.is_empty() && dirs_gone.is_empty() && gone.is_empty() {
        return Ok(());
    }
    let commit = m.change_vault(Source::Disk, |vd, txn| {
        for (id, del) in &states {
            vd.delete_file(txn, *id, del);
        }
        for id in &dirs_gone {
            vd.set_folder_state(txn, *id, FolderState::Deleted);
        }
    });
    let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    rows.extend(gone.iter().map(|id| Row::DeleteFile(*id)));
    rows.extend(dirs_gone.iter().map(|id| Row::DeleteFolder(*id)));
    m.commit(rows).await?;
    super::after::after_change(cx, m, Origin::Disk).await
}

/// One path now (the watcher's and the focus rescan's seam): an outside change, a new
/// file, or a file gone.
pub(crate) async fn check_path(cx: &Arc<VaultInner>, path: &VaultPath) -> Result<()> {
    if path.is_hidden() {
        return Ok(());
    }
    let fetch = {
        let mut m = cx.lock_model().await;
        if cx.config.options.read_only || m.read_only {
            return Ok(());
        }
        if in_flight(&m).await?.contains(path) {
            return Ok(());
        }
        if cx.files().stat(path).await?.is_some() {
            match look_at(cx, &mut m, path).await? {
                Found::New => {
                    import_paths(cx, &mut m, vec![path.clone()]).await?;
                    super::after::after_change(cx, &mut m, Origin::Disk).await?;
                    None
                }
                Found::NeedFetch(id) => Some(id),
                Found::Done => None,
            }
        } else {
            let key = m.path_key(path);
            let dirs: BTreeSet<VaultPath> = m
                .folders
                .values()
                .filter(|p| m.path_key(p) != key)
                .cloned()
                .collect();
            if tracked(&m, path).is_some() || dirs.len() < m.folders.len() {
                // Only this path is looked at: everything else counts as listed.
                let others: BTreeSet<VaultPath> = m
                    .files
                    .values()
                    .filter_map(|r| r.path.clone())
                    .filter(|p| m.path_key(p) != key)
                    .collect();
                vanished(cx, &mut m, &others, &dirs, false).await?;
            }
            None
        }
    };
    if let Some(id) = fetch {
        merge_with_fetch(cx, id, Source::Disk).await?;
    }
    Ok(())
}
