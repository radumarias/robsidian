//! Op-log recovery at open (storage.md's tables), before anything else touches files, and
//! in session for a row whose closing commit failed ([`super::heal`]).
//!
//! A `Write` whose file matches neither hash (an outside edit raced the write) takes as its
//! base the old base or the candidate, whichever text is nearer the file's by grapheme
//! distance (a tie goes to the candidate), merges the file against it as an outside change
//! and writes the result as a new op (P1-02a's row, E25).

use std::sync::Arc;

use super::VaultInner;
use super::files::{moved_record, moved_rows, same_path};
use super::model::{DiskRecord, Model};
use super::outside::{self, Outcome, has_doc};
use super::persist::{self, DocKey, FileOp, Row, Source, TailCut};
use crate::api::FileId;
use crate::api::Timestamp;
use crate::api::VaultPath;
use crate::error::{Error, Result};
use crate::model::client::{self, text_of};
use crate::model::envelope::Envelope;
use crate::model::envelope::{self, Decoded};
use crate::model::text::grapheme_distance;
use crate::model::vaultdoc::Delete;
use crate::model::{FolderId, Hash};
use crate::storage::{EntryKind, FileStat, StorageErrorKind};

/// What is at a path now: its bytes, or nothing.
async fn content(cx: &VaultInner, path: &VaultPath) -> Result<Option<Vec<u8>>> {
    match cx.files().read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e)
            if matches!(
                e.kind,
                StorageErrorKind::NotFound | StorageErrorKind::IsADirectory
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// Recovers every row left over at open, in order. A row that fails is warned about and
/// stays for the next open.
pub(crate) async fn recover(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    ops: Vec<(i64, FileOp)>,
) -> Result<()> {
    for error in recover_rows(cx, m, ops).await {
        cx.warn(&error);
    }
    Ok(())
}

/// Recovers `ops` in order, and returns the errors of the rows that failed.
pub(crate) async fn recover_rows(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    ops: Vec<(i64, FileOp)>,
) -> Vec<Error> {
    let mut failed = Vec::new();
    for (seq, op) in ops {
        let result = match op {
            FileOp::Write {
                file_id,
                path,
                old_hash,
                new_hash,
            } => write(cx, m, seq, file_id, &path, old_hash, new_hash).await,
            FileOp::Rename {
                file_id,
                from,
                to,
                hash,
            } => rename(cx, m, seq, file_id, &from, &to, hash).await,
            FileOp::Remove {
                file_id,
                path,
                old_hash,
            } => remove(cx, m, seq, file_id, &path, old_hash).await,
            FileOp::RenameDir {
                folder_id,
                from,
                to,
            } => rename_dir(cx, m, seq, folder_id, &from, &to).await,
        };
        if let Err(error) = result {
            failed.push(error);
        }
    }
    failed
}

#[allow(clippy::too_many_arguments, reason = "the row's fields, named")]
async fn write(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    seq: i64,
    id: FileId,
    path: &VaultPath,
    old_hash: Option<Hash>,
    new_hash: Hash,
) -> Result<()> {
    let key = DocKey::Note(id);
    let bytes = content(cx, path).await?;
    let hash = bytes.as_deref().map(Hash::of);
    let note = has_doc(m, id);
    if !note {
        return bytes_write(cx, m, seq, id, path, (old_hash, new_hash), hash).await;
    }
    let stored = if note {
        m.state
            .read(move |conn| persist::load_doc(conn, key))
            .await?
    } else {
        None
    };
    let candidate = stored.as_ref().and_then(|s| s.candidate.clone());
    if hash == Some(new_hash) {
        let written = Written {
            seq,
            id,
            path,
            hash: new_hash,
        };
        return record_write(cx, m, &written, bytes.as_deref(), note, candidate).await;
    }
    let mut rows = vec![Row::OpEnd(seq)];
    if note {
        rows.push(Row::SetCandidate {
            doc: key,
            candidate: None,
        });
    }
    // Crashed before step 2, or the file went between the steps: the flush writes it again
    // (a file that went has its record dropped, so it is written as new).
    if hash == old_hash || (hash.is_none() && old_hash.is_some()) {
        if hash.is_none() {
            rows.push(Row::DeleteFile(id));
        }
        m.commit(rows).await?;
        return Ok(());
    }
    // An outside edit raced the write. A new file has no record yet: it gets one as the
    // candidate wrote it, with a stat that cannot match, so the file is merged.
    let new_file = (!m.files.contains_key(&id)).then(|| DiskRecord {
        path: Some(path.clone()),
        stat: never_seen(),
        hash: new_hash,
        envelope: Some(Envelope::default()),
        trash_path: None,
        suspended: false,
    });
    let (Some(bytes), true, Some(record)) = (
        bytes,
        note,
        m.files.get(&id).cloned().or_else(|| new_file.clone()),
    ) else {
        // Bytes: the scan sees to it.
        m.commit(rows).await?;
        return Ok(());
    };
    let file_text = match envelope::decode(&bytes) {
        Decoded::Text { text, .. } => Some(text),
        Decoded::NotUtf8 => None,
    };
    if let (Some(file_text), Some((cand, upto))) = (&file_text, &candidate) {
        let base_text = m.base_text(id).await?;
        let cand_text = text_of(&client::load(cx.env(), "candidate", [cand.as_slice()])?);
        let nearer =
            grapheme_distance(&cand_text, file_text) <= grapheme_distance(&base_text, file_text);
        if nearer || new_file.is_some() {
            // The candidate is the base: the file was written from it, then edited.
            rows = vec![
                Row::OpEnd(seq),
                Row::SetBase {
                    doc: key,
                    base: cand.clone(),
                    cut: TailCut::Upto(*upto),
                },
                Row::PutFile(
                    id,
                    DiskRecord {
                        hash: new_hash,
                        ..record
                    },
                ),
            ];
        }
    } else if new_file.is_some() {
        m.commit(rows).await?;
        return Ok(());
    }
    m.commit(rows).await?;
    m.hints.remove(&id);
    match outside::merge_file(cx, m, id, Source::Recovery, false).await? {
        Outcome::NotUtf8 | Outcome::Gone | Outcome::NeedFetch => Ok(()),
        _ => super::flush::flush_note(cx, m, id).await.map(|_| ()),
    }
}

/// A `Write` row of an attachment or a note held as bytes. A new file's entry was
/// committed with the row, and an overwrite's new `blob` (or E22 b) goes in the row's
/// closing commit, so the file decides: the new bytes are recorded (a new file) or taken
/// as an outside change of the old ones (an overwrite); a new file that is not there, or
/// that someone else's file stands in for, leaves an entry with no bytes anywhere, which
/// is deleted (the scan imports the other file).
async fn bytes_write(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    seq: i64,
    id: FileId,
    path: &VaultPath,
    (old_hash, new_hash): (Option<Hash>, Hash),
    hash: Option<Hash>,
) -> Result<()> {
    let created = old_hash.is_none();
    if hash == Some(new_hash)
        && let Some(stat) = cx.files().stat(path).await?
    {
        let mut record = DiskRecord {
            path: Some(path.clone()),
            stat,
            hash: new_hash,
            envelope: None,
            trash_path: None,
            suspended: false,
        };
        if created {
            m.commit(vec![Row::PutFile(id, record), Row::OpEnd(seq)])
                .await?;
            return Ok(());
        }
        // The record still has the old bytes, with a stat that cannot match.
        record.hash = old_hash.unwrap_or(new_hash);
        record.stat = never_seen();
        if let Some(old) = m.files.get(&id) {
            record.envelope.clone_from(&old.envelope);
        }
        m.commit(vec![Row::PutFile(id, record), Row::OpEnd(seq)])
            .await?;
        outside::merge_file(cx, m, id, Source::Recovery, false).await?;
        return Ok(());
    }
    let mut rows = vec![Row::OpEnd(seq)];
    let unbacked = m.vault.snapshot.files.get(&id).and_then(|rec| {
        let live = !rec.has_deletes() || m.vault.view.revived.contains(&id);
        rec.blob.clone().filter(|b| live && b.hash == new_hash)
    });
    if created
        && let Some(blob) = unbacked
        && !m.files.contains_key(&id)
    {
        let del = Delete::of_bytes(true, Some(&blob), new_hash);
        let commit = m.change_vault(Source::Recovery, |vd, txn| {
            vd.delete_file(txn, id, &del);
        });
        rows.extend(commit.map(Row::Commit));
    }
    m.commit(rows).await?;
    Ok(())
}

/// A stat no file has: the record is merged at the next look.
fn never_seen() -> FileStat {
    FileStat {
        kind: EntryKind::File,
        size: 0,
        modified: Timestamp::from_millis(0),
        version: None,
        identity: None,
    }
}

/// A `Write` row whose file holds the new bytes.
struct Written<'a> {
    seq: i64,
    id: FileId,
    path: &'a VaultPath,
    hash: Hash,
}

/// Crashed before step 3: the write is recorded, with the candidate as the base.
async fn record_write(
    cx: &VaultInner,
    m: &mut Model,
    w: &Written<'_>,
    bytes: Option<&[u8]>,
    note: bool,
    candidate: Option<(Vec<u8>, i64)>,
) -> Result<()> {
    let stat = cx
        .files()
        .stat(w.path)
        .await?
        .ok_or_else(crate::error::Error::not_yet)?;
    let envelope = match bytes.map(envelope::decode) {
        Some(Decoded::Text { envelope, .. }) if note => Some(envelope),
        _ => None,
    };
    let mut rows = vec![Row::PutFile(
        w.id,
        DiskRecord {
            path: Some(w.path.clone()),
            stat,
            hash: w.hash,
            envelope,
            trash_path: None,
            suspended: false,
        },
    )];
    if let Some((base, upto)) = candidate {
        rows.push(Row::SetBase {
            doc: DocKey::Note(w.id),
            base,
            cut: TailCut::Upto(upto),
        });
    }
    rows.push(Row::OpEnd(w.seq));
    m.commit(rows).await?;
    m.hints.remove(&w.id);
    Ok(())
}

/// The record of a moved file, as step 3 leaves it.
async fn record_at(cx: &VaultInner, m: &Model, id: FileId, to: &VaultPath) -> Result<Option<Row>> {
    let Some(record) = m.files.get(&id).cloned() else {
        return Ok(None);
    };
    let Some(stat) = cx.files().stat(to).await? else {
        return Ok(None);
    };
    Ok(Some(Row::PutFile(
        id,
        moved_record(record, to.clone(), stat),
    )))
}

async fn rename(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    seq: i64,
    id: FileId,
    from: &VaultPath,
    to: &VaultPath,
    hash: Hash,
) -> Result<()> {
    let at_from = content(cx, from).await?;
    let at_to = content(cx, to).await?;
    let mut rows = Vec::new();
    match (&at_from, &at_to) {
        (Some(bytes), None) if Hash::of(bytes) == hash => {
            if let Some(parent) = to.parent() {
                cx.files().create_dir_all(&parent).await?;
            }
            cx.files().rename(from, to, false).await?;
            rows.extend(record_at(cx, m, id, to).await?);
        }
        (None, Some(bytes)) if Hash::of(bytes) == hash => {
            rows.extend(record_at(cx, m, id, to).await?);
        }
        // The file moved, and its bytes changed outside the app before or after the move:
        // it keeps its recorded stat at the new path, as a move does, so the change is
        // still seen and merged. Left recorded at `from`, it was imported at `to` as a new
        // note holding this note's text a second time.
        (None, Some(_)) => {
            if let Some(record) = m.files.get(&id).cloned() {
                let stat = record.stat.clone();
                rows.push(Row::PutFile(id, moved_record(record, to.clone(), stat)));
            }
        }
        // Both present: `to` is someone else's and the scan imports it; or neither.
        _ => {}
    }
    rows.push(Row::OpEnd(seq));
    m.commit(rows).await?;
    Ok(())
}

async fn remove(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    seq: i64,
    id: FileId,
    path: &VaultPath,
    old_hash: Hash,
) -> Result<()> {
    // Someone wrote a new file there: kept, and the scan adds it under a new id.
    if let Some(bytes) = content(cx, path).await?
        && Hash::of(&bytes) == old_hash
    {
        match cx.files().remove_file(path).await {
            Ok(()) => {}
            Err(e) if e.kind == StorageErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    m.commit(vec![Row::DeleteFile(id), Row::OpEnd(seq)]).await?;
    Ok(())
}

async fn rename_dir(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    seq: i64,
    _id: FolderId,
    from: &VaultPath,
    to: &VaultPath,
) -> Result<()> {
    // A rename by case only on storage that ignores case: both names stat as one folder,
    // so it is done again (harmless if it was done) rather than taken as half done.
    let case_only = same_path(m.case, from, to);
    let at_from = cx.files().stat(from).await?.is_some();
    let at_to = !case_only && cx.files().stat(to).await?.is_some();
    let mut rows = Vec::new();
    match (at_from, at_to) {
        (false, true) => rows = moved_rows(m, from, to),
        (true, false) => {
            if let Some(parent) = to.parent() {
                cx.files().create_dir_all(&parent).await?;
            }
            cx.files().rename(from, to, false).await?;
            rows = moved_rows(m, from, to);
        }
        (true, true) => {
            // Stopped half way: the tracked files left under `from` move one by one.
            let left: Vec<(FileId, VaultPath)> = m
                .files
                .iter()
                .filter_map(|(id, r)| {
                    let p = r.path.as_ref()?;
                    let rest = p.as_str().strip_prefix(from.as_str())?.strip_prefix('/')?;
                    Some((*id, VaultPath::new(format!("{}/{rest}", to.as_str())).ok()?))
                })
                .collect();
            for (id, dest) in &left {
                let Some(src) = m.files.get(id).and_then(|r| r.path.clone()) else {
                    continue;
                };
                if cx.files().stat(dest).await?.is_none() {
                    if let Some(parent) = dest.parent() {
                        cx.files().create_dir_all(&parent).await?;
                    }
                    cx.files().rename(&src, dest, false).await?;
                }
            }
            rows = moved_rows(m, from, to);
            let _ = cx.files().remove_dir(from, false).await;
        }
        (false, false) => {}
    }
    rows.push(Row::OpEnd(seq));
    m.commit(rows).await?;
    Ok(())
}
