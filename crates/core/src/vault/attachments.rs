//! Attachment conflict copies (E34; the note's Attachments, rule 3): a device whose bytes
//! lost a concurrent change keeps them as a new attachment. The `blob` register settles on
//! one writer; a device knows its write lost when its disk record's hash is neither the
//! register's hash nor in the winner's `seen` (the winner had not seen its version). Only
//! that device holds those bytes for certain, so only it makes the copy.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::VaultInner;
use super::model::{DiskRecord, Model};
use super::outside::has_doc;
use super::persist::{Row, Source};
use crate::api::{ErrorCode, FileId, VaultPath};
use crate::error::{Error, Result, Target};
use crate::model::date::conflict_suffix;
use crate::model::vaultdoc::{Blob, FileRec, Parent, Reg};
use crate::model::view::{conflict_name, free_name, name_key, path_in};

/// Whether the bytes `record` holds lost to the register `blob`.
pub(crate) fn lost(record: &DiskRecord, blob: Option<&Blob>) -> bool {
    !record.suspended
        && record.path.is_some()
        && blob.is_some_and(|b| b.hash != record.hash && !b.seen.contains(&record.hash))
}

/// The rows that make `id`'s file a copy next to the entry `beside` (`id` itself, or its
/// group's keeper): a new entry `stem (conflict YYYY-MM-DD).ext` with the file's bytes as
/// its `blob`, and the record moved to it, so files following the view move the file. A
/// visible `beside` gives its path; one that shows nowhere (trashed, deleted, or its
/// folder not arrived) gives its `name` register, and the folder its `parent` register
/// names, which then shows again (E12), or the root when that folder is not known here.
/// The vault-document change is made in memory; the caller commits the rows. The file of
/// a suspended note becomes a note held as bytes (E22a): its record is no longer
/// suspended, and has no envelope.
fn copy_rows(m: &mut Model, id: FileId, beside: FileId) -> Result<Option<(VaultPath, Vec<Row>)>> {
    let Some(record) = m.files.get(&id).cloned() else {
        return Ok(None);
    };
    let (Some(rec), Some(by)) = (
        m.vault.snapshot.files.get(&id).cloned(),
        m.vault.snapshot.files.get(&beside).cloned(),
    ) else {
        return Ok(None);
    };
    let (parent, dir, name) = if let Some(at) = m.vault.view.files.get(&beside) {
        let dir = at.parent();
        let parent = dir
            .as_ref()
            .and_then(|d| m.vault.folder_at(d))
            .map_or(Parent::Root, Parent::Folder);
        (parent, dir, at.file_name().to_owned())
    } else {
        let parent = match by.parent.value {
            Parent::Folder(f) => {
                Parent::Folder(m.vault.view.folder_into.get(&f).copied().unwrap_or(f))
            }
            Parent::Root => Parent::Root,
        };
        match path_in(&m.vault.snapshot, parent, &by.name.value) {
            Some(at) => (parent, at.parent(), by.name.value.clone()),
            None => (Parent::Root, None, by.name.value.clone()),
        }
    };
    let taken: BTreeSet<String> = m
        .vault
        .view
        .files
        .values()
        .chain(m.vault.view.folders.values())
        .filter(|p| p.parent() == dir)
        .map(|p| name_key(p.file_name()))
        .collect();
    let mut name = conflict_name(&name, &conflict_suffix(m.env.now()));
    if taken.contains(&name_key(&name)) {
        name = free_name(&name, false, &taken);
    }
    let path = match &dir {
        Some(d) => d.join(&name)?,
        None => VaultPath::new(name.clone())?,
    };
    let rev = m.vault.snapshot.max_rev() + 1;
    let copy = FileId::generate(&*m.env);
    let new = FileRec {
        kind: rec.kind,
        name: Reg::user(name, rev, 0),
        parent: Reg::user(parent, rev, 0),
        deletes: std::collections::BTreeMap::new(),
        genesis: None,
        blob: Some(Blob {
            hash: record.hash,
            size: record.stat.size,
            seen: Vec::new(),
        }),
        marks: std::collections::BTreeMap::new(),
        first: None,
    };
    let commit = m.change_vault(Source::Repair, |vd, txn| vd.insert_file(txn, copy, &new));
    let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    rows.push(Row::DeleteFile(id));
    rows.push(Row::PutFile(
        copy,
        DiskRecord {
            envelope: None,
            suspended: false,
            ..record
        },
    ));
    Ok(Some((path, rows)))
}

/// Whether `id` is a visible file held as bytes here whose bytes lost.
pub(crate) fn loses(m: &Model, id: FileId) -> bool {
    let blob = m
        .vault
        .snapshot
        .files
        .get(&id)
        .and_then(|r| r.blob.as_ref());
    m.vault.view.files.contains_key(&id)
        && !has_doc(m, id)
        && m.files.get(&id).is_some_and(|r| lost(r, blob))
}

/// Makes `id`'s file a copy beside `beside`, with its `conflictCopy` warning (sent after
/// the step's events). Returns whether it did.
pub(crate) async fn copy(m: &mut Model, id: FileId, beside: FileId) -> Result<bool> {
    let Some((path, rows)) = copy_rows(m, id, beside)? else {
        return Ok(false);
    };
    m.commit(rows).await?;
    m.track.warnings.push(Error::Conflict {
        code: ErrorCode::ConflictCopy,
        target: Target::Path(path),
    });
    Ok(true)
}

/// One pass over the visible files held as bytes: each whose bytes lost becomes a copy.
/// Returns whether one did, so the view is computed again.
pub(crate) async fn copies(cx: &Arc<VaultInner>, m: &mut Model) -> Result<bool> {
    if cx.check_writable(m).is_err() {
        return Ok(false);
    }
    let ids = super::files::pick_files(m, loses);
    let mut any = false;
    for id in ids {
        any |= copy(m, id, id).await?;
    }
    Ok(any)
}
