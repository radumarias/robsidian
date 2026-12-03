//! A change to a file made outside the app (the note's "Merging a change", steps 1 to 7),
//! and the same steps for `write_file` onto a note (E23).

use std::sync::Arc;

use yrs::updates::decoder::Decode;
use yrs::{ReadTxn, StateVector, Transact, Update};

use super::VaultInner;
use super::model::{DiskRecord, Model};
use super::persist::{Commit, Row, Source, TailCut};
use crate::api::{ErrorCode, Event, FileId, FileKind, VaultPath};
use crate::error::{Error, Result, Target};
use crate::model::client::{self, corrupt, fresh_client, full_state, new_doc, text_of};
use crate::model::date::conflict_suffix;
use crate::model::envelope::{self, Decoded};
use crate::model::text::{self, apply_hunks, merge_text};
use crate::model::vaultdoc::{Blob, FileRec, FileState};
use crate::model::view::{conflict_name, free_name, name_key};
use crate::model::{Hash, TEXT_ROOT};
use crate::storage::{FileStat, StorageErrorKind};

/// What the steps did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Outcome {
    /// Same stat: nothing to do.
    Unchanged,
    /// Step 1: same bytes, the stat recorded.
    StatOnly,
    /// Step 3, 5 or 6. `write`: the merged text differs from the file's, so the file is
    /// written at once.
    Merged { write: bool },
    /// Step 2: not UTF-8; the note is read-only and its flush suspended.
    NotUtf8,
    /// Step 4: the caller drops the lock, fetches the note's pending updates, and starts
    /// again.
    NeedFetch,
    /// The base did not match the disk record: the file's text went to a conflict copy.
    ConflictCopy,
    /// An attachment or a note held as bytes changed; or E22's trash plus create.
    Bytes,
    /// The file is gone.
    Gone,
}

pub(crate) fn not_editable(id: FileId) -> Error {
    Error::Denied {
        code: ErrorCode::NotEditable,
        target: Target::File(id),
    }
}

/// Whether the entry is a note with a document (not held as bytes).
pub(crate) fn has_doc(m: &Model, id: FileId) -> bool {
    m.stored.contains(&id)
        && m.vault
            .snapshot
            .files
            .get(&id)
            .is_none_or(|rec| rec.kind == FileKind::Note)
}

/// Runs the steps for the file of `id`, as it is now on storage, then brings the index up
/// to date with what they merged (a merge that needs no after-change step still changes
/// the note's text).
pub(crate) async fn merge_file(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    source: Source,
    fetched: bool,
) -> Result<Outcome> {
    let outcome = merge_steps(cx, m, id, source, fetched).await?;
    if let Err(error) = super::indexing::sync(cx, m).await {
        cx.warn(&error);
    }
    Ok(outcome)
}

async fn merge_steps(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    source: Source,
    fetched: bool,
) -> Result<Outcome> {
    // A write of this file whose closing commit failed is recovered first: else the
    // core's own write would be merged as an outside change.
    super::heal(cx, m).await;
    let Some(record) = m.files.get(&id).cloned() else {
        return Ok(Outcome::Gone);
    };
    let Some(path) = record.path.clone() else {
        return Ok(Outcome::Gone);
    };
    let Some(stat) = cx.files().stat(&path).await? else {
        return Ok(Outcome::Gone);
    };
    if record.stat.unchanged(&stat) {
        return Ok(Outcome::Unchanged);
    }
    let bytes = match cx.files().read(&path).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind == StorageErrorKind::NotFound => return Ok(Outcome::Gone),
        Err(e) => return Err(e.into()),
    };
    merge_bytes(cx, m, id, &record, path, stat, bytes, source, fetched).await
}

/// The steps with the file's new bytes and stat.
#[allow(
    clippy::too_many_arguments,
    reason = "one call site per caller, all named"
)]
async fn merge_bytes(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    record: &DiskRecord,
    path: VaultPath,
    stat: FileStat,
    bytes: Vec<u8>,
    source: Source,
    fetched: bool,
) -> Result<Outcome> {
    let hash = Hash::of(&bytes);
    // Step 1.
    if hash == record.hash {
        let mut kept = record.clone();
        kept.stat = stat;
        m.commit(vec![Row::PutFile(id, kept)]).await?;
        return Ok(Outcome::StatOnly);
    }
    if !has_doc(m, id) {
        return bytes_changed(cx, m, id, record, path, stat, bytes, source).await;
    }
    // Step 2.
    let Decoded::Text {
        text: new_text,
        envelope,
    } = envelope::decode(&bytes)
    else {
        let held = DiskRecord {
            path: Some(path),
            stat,
            hash,
            envelope: None,
            trash_path: None,
            suspended: true,
        };
        m.commit(vec![Row::PutFile(id, held)]).await?;
        cx.warn(&not_editable(id));
        return Ok(Outcome::NotUtf8);
    };
    let new_record = DiskRecord {
        path: Some(path.clone()),
        stat,
        hash,
        envelope: Some(envelope),
        trash_path: None,
        suspended: false,
    };
    let doc_text = text_of(&m.note(id).await?.doc);
    // Step 3.
    if doc_text == new_text {
        let state = full_state(&m.note(id).await?.doc);
        m.commit(vec![
            Row::PutFile(id, new_record),
            Row::SetBase {
                doc: super::persist::DocKey::Note(id),
                base: state,
                cut: TailCut::All,
            },
        ])
        .await?;
        return Ok(Outcome::Merged { write: false });
    }
    // Step 4.
    if m.attached && !fetched && cx.has_fetch() {
        return Ok(Outcome::NeedFetch);
    }
    let dirty = m.note(id).await?.tail_last.is_some();
    let key = super::persist::DocKey::Note(id);
    // Step 5.
    if !dirty {
        let ops = text::diff(&doc_text, &new_text);
        return take_file_text(cx, m, id, new_record, &ops, source).await;
    }
    // Step 6: merge by hunks.
    let base_text = m.base_text(id).await?;
    if let Ok(hunks) = merge_text(&base_text, &doc_text, &new_text) {
        let (_, commit) = m
            .change_note(id, source, |t, txn| apply_hunks(t, txn, &doc_text, &hunks))
            .await?;
        let merged = text_of(&m.note(id).await?.doc);
        let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
        rows.push(Row::PutFile(id, new_record.clone()));
        let write = merged != new_text;
        if !write {
            rows.push(Row::SetBase {
                doc: key,
                base: full_state(&m.note(id).await?.doc),
                cut: TailCut::All,
            });
        }
        m.commit(rows).await?;
        if write {
            // The file is written at once, with the envelope of the file as it is now.
            m.hints.insert(
                id,
                (new_record.envelope.clone().unwrap_or_default(), new_text),
            );
        }
        changed(cx, id, source);
        return Ok(Outcome::Merged { write });
    }
    // Step 6: the scratch merge, when the base still matches the disk record.
    let base_matches = record
        .envelope
        .as_ref()
        .is_some_and(|env| Hash::of(&envelope::encode(&base_text, &base_text, env)) == record.hash);
    if !base_matches {
        return conflict_copy(cx, m, id, &path, Some(new_record), &bytes, &new_text).await;
    }
    scratch_merge(cx, m, id, new_record, new_text, &base_text, source).await
}

/// Step 6's scratch merge: the file's change from the base made on a scratch copy of the
/// base by a fresh client, and that update applied to the document.
async fn scratch_merge(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    new_record: DiskRecord,
    new_text: String,
    base_text: &str,
    source: Source,
) -> Result<Outcome> {
    let key = super::persist::DocKey::Note(id);
    let base = m.note(id).await?.base.clone();
    let doc_sv = m.note(id).await?.doc.transact().state_vector();
    let scratch = new_doc("scratch", fresh_client(cx.env(), &doc_sv));
    client::apply(&scratch, &base, "base")?;
    let base_sv: StateVector = scratch.transact().state_vector();
    {
        let root = scratch.get_or_insert_text(TEXT_ROOT);
        let mut txn = scratch.transact_mut();
        text::apply(&root, &mut txn, &text::diff(base_text, &new_text));
    }
    let update = scratch.transact().encode_diff_v1(&base_sv);
    let new_base = full_state(&scratch);
    let (applied, commit) = m
        .change_note(id, source, move |_, txn| {
            Update::decode_v1(&update)
                .map_err(corrupt)
                .and_then(|u| txn.apply_update(u).map_err(corrupt))
        })
        .await?;
    applied?;
    let merged = text_of(&m.note(id).await?.doc);
    let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    let envelope = new_record.envelope.clone().unwrap_or_default();
    rows.push(Row::PutFile(id, new_record));
    rows.push(Row::SetBase {
        doc: key,
        base: new_base,
        cut: TailCut::Keep,
    });
    m.commit(rows).await?;
    let write = merged != new_text;
    m.hints.insert(id, (envelope, new_text));
    changed(cx, id, source);
    Ok(Outcome::Merged { write })
}

/// Step 5: a note with no edits since its base takes the file's text, and the result is
/// the new base.
async fn take_file_text(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    new_record: DiskRecord,
    ops: &[text::Op],
    source: Source,
) -> Result<Outcome> {
    let (_, commit) = m
        .change_note(id, source, |t, txn| text::apply(t, txn, ops))
        .await?;
    let state = full_state(&m.note(id).await?.doc);
    let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    rows.push(Row::PutFile(id, new_record));
    rows.push(Row::SetBase {
        doc: super::persist::DocKey::Note(id),
        base: state,
        cut: TailCut::All,
    });
    m.commit(rows).await?;
    changed(cx, id, source);
    Ok(Outcome::Merged { write: false })
}

fn changed(cx: &VaultInner, id: FileId, source: Source) {
    cx.emit(&Event::FileChanged {
        id,
        origin: source.origin(),
    });
}

/// The file's text could not be merged safely: it is kept as a new note next to the
/// original, the disk record (when given) takes the file's stat in the same transaction,
/// and the document is left alone, so the next flush writes it over the file. A copy name
/// that already holds the same bytes is not made twice (E31).
async fn conflict_copy(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    path: &VaultPath,
    new_record: Option<DiskRecord>,
    bytes: &[u8],
    text: &str,
) -> Result<Outcome> {
    let name = conflict_name(path.file_name(), &conflict_suffix(cx.env().now()));
    let parent = path.parent();
    let at = |name: &str| match &parent {
        Some(p) => p.join(name),
        None => VaultPath::new(name),
    };
    let mut copy = at(&name)?;
    let mut rows: Vec<Row> = new_record
        .map(|r| Row::PutFile(id, r))
        .into_iter()
        .collect();
    let same = match cx.files().stat(&copy).await? {
        None => false,
        Some(_) => cx.files().read(&copy).await.is_ok_and(|b| b == bytes),
    };
    if !same {
        if cx.files().stat(&copy).await?.is_some() || m.vault.view.file_at(&copy, m.case).is_some()
        {
            let taken = m
                .vault
                .view
                .files
                .values()
                .filter(|p| p.parent() == parent)
                .map(|p| name_key(p.file_name()))
                .collect();
            copy = at(&free_name(&name, false, &taken))?;
        }
        let (copy_id, mut create) = super::ops::new_note_rows(cx, m, &copy, text, Source::Local)?;
        rows.append(&mut create);
        if let Decoded::Text { envelope, text } = envelope::decode(bytes) {
            m.hints.insert(copy_id, (envelope, text));
        }
    }
    if !rows.is_empty() {
        m.commit(rows).await?;
    }
    cx.warn(&Error::Conflict {
        code: ErrorCode::ConflictCopy,
        target: Target::Path(copy),
    });
    Ok(Outcome::ConflictCopy)
}

/// An attachment, or a note held as bytes, changed. A note held as bytes that is UTF-8
/// now is trashed and a new note made at its path (E22 b).
#[allow(clippy::too_many_arguments, reason = "one call site, all named")]
async fn bytes_changed(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    record: &DiskRecord,
    path: VaultPath,
    stat: FileStat,
    bytes: Vec<u8>,
    source: Source,
) -> Result<Outcome> {
    let hash = Hash::of(&bytes);
    let Some(rec) = m.vault.snapshot.files.get(&id).cloned() else {
        return Ok(Outcome::Gone);
    };
    let size = stat.size;
    let new_record = DiskRecord {
        path: Some(path.clone()),
        stat,
        hash,
        envelope: None,
        trash_path: None,
        suspended: false,
    };
    if rec.kind == FileKind::Note
        && let Decoded::Text { text, envelope } = envelope::decode(&bytes)
    {
        // E22 (b): the old entry is trashed, a new note takes the path and the file. Its
        // `gone` is the version its `blob` register names, as for any delete of bytes.
        let gone = rec.blob.as_ref().map_or(record.hash, |b| b.hash).0.to_vec();
        let (new_id, mut rows) = super::ops::new_note_at(m, &rec, &text, source, |vd, txn| {
            vd.set_file_state(txn, id, &FileState::Trashed(gone));
        });
        rows.push(Row::DeleteFile(id));
        rows.push(Row::PutFile(
            new_id,
            DiskRecord {
                envelope: Some(envelope),
                ..new_record
            },
        ));
        m.commit(rows).await?;
        return Ok(Outcome::Bytes);
    }
    let blob = Blob::after(rec.blob.as_ref(), hash, size);
    let commit = m.change_vault(source, |vd, txn| {
        vd.set_blob(txn, id, &blob);
        // A change of bytes on an entry that is trashed or deleted is past its delete,
        // whatever bytes it writes: it brings the entry back (the note's Attachments,
        // rule 6).
        if rec.state != FileState::Live {
            #[cfg(test)]
            super::testkit::probe("change of a brought-back entry writes live");
            vd.set_file_state(txn, id, &FileState::Live);
        }
    });
    let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    rows.push(Row::PutFile(id, new_record));
    m.commit(rows).await?;
    changed(cx, id, source);
    Ok(Outcome::Bytes)
}

/// `write_file` onto a note (E23): the bytes are merged in as an outside change would be,
/// with the given origin, and then written at once. They were made from the file as it is
/// (`merge_before_write` merged it first), so the merge by hunks takes the file's text as
/// its base. That is the base's text, unless the file moved past the base: a merge by
/// hunks whose write is pending, or a conflict copy. Then a scratch merge from the base
/// would bring the file's change since a second time, and bytes that do not merge by
/// hunks go to a conflict copy instead (Known limit 7).
pub(crate) async fn write_onto_note(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    bytes: &[u8],
    source: Source,
) -> Result<()> {
    if m.files.get(&id).is_some_and(|r| r.suspended) || !has_doc(m, id) {
        return Err(not_editable(id));
    }
    let Decoded::Text {
        text: new_text,
        envelope,
    } = envelope::decode(bytes)
    else {
        return Err(Error::Invalid {
            code: ErrorCode::NotANote,
            target: Target::File(id),
        });
    };
    let doc_text = text_of(&m.note(id).await?.doc);
    if doc_text != new_text {
        let dirty = m.note(id).await?.tail_last.is_some();
        let base_text = m.base_text(id).await?;
        let file_text = if dirty {
            recorded_text(cx, m, id).await?
        } else {
            None
        };
        let moved = file_text.as_ref().is_some_and(|f| *f != base_text);
        let from = file_text.as_deref().unwrap_or(&base_text);
        let hunks = if dirty {
            merge_text(from, &doc_text, &new_text).ok()
        } else {
            None
        };
        let commit: Option<Commit> = if !dirty {
            let ops = text::diff(&doc_text, &new_text);
            m.change_note(id, source, |t, txn| text::apply(t, txn, &ops))
                .await?
                .1
        } else if let Some(hunks) = hunks {
            m.change_note(id, source, |t, txn| apply_hunks(t, txn, &doc_text, &hunks))
                .await?
                .1
        } else if moved {
            let path = m
                .files
                .get(&id)
                .and_then(|r| r.path.clone())
                .ok_or_else(Error::not_yet)?;
            conflict_copy(cx, m, id, &path, None, bytes, &new_text).await?;
            return Ok(());
        } else {
            // The scratch merge against the base, as for a file.
            let base = m.note(id).await?.base.clone();
            let doc_sv = m.note(id).await?.doc.transact().state_vector();
            let scratch = new_doc("scratch", fresh_client(cx.env(), &doc_sv));
            client::apply(&scratch, &base, "base")?;
            let base_sv = scratch.transact().state_vector();
            {
                let root = scratch.get_or_insert_text(TEXT_ROOT);
                let mut txn = scratch.transact_mut();
                text::apply(&root, &mut txn, &text::diff(&base_text, &new_text));
            }
            let update = scratch.transact().encode_diff_v1(&base_sv);
            m.apply_note_update(id, &update, source).await?
        };
        if let Some(commit) = commit {
            m.commit(vec![Row::Commit(commit)]).await?;
            changed(cx, id, source);
        }
    }
    // The write keeps the given bytes' envelope.
    m.hints.insert(id, (envelope, new_text));
    Ok(())
}

/// The text of the note's file as it is now, when it still holds what its disk record
/// says; `None` with no file here, or one that changed since or is not text.
async fn recorded_text(cx: &Arc<VaultInner>, m: &Model, id: FileId) -> Result<Option<String>> {
    let Some(record) = m.files.get(&id).filter(|r| !r.suspended) else {
        return Ok(None);
    };
    let Some(path) = &record.path else {
        return Ok(None);
    };
    let bytes = match cx.files().read(path).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind == StorageErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if Hash::of(&bytes) != record.hash {
        return Ok(None);
    }
    Ok(match envelope::decode(&bytes) {
        Decoded::Text { text, .. } => Some(text),
        Decoded::NotUtf8 => None,
    })
}

/// Whether a trashed or deleted note's stored document has edits past `gone`. The clock
/// ranges `rewrites` lists for the note (a link rewrite's, from `rw`) do not count (E7a).
pub(crate) async fn past_gone(
    m: &mut Model,
    id: FileId,
    rec: &FileRec,
    rewrites: &[(u64, u64, u64)],
) -> Result<bool> {
    let (FileState::Trashed(gone) | FileState::Deleted(gone)) = &rec.state else {
        return Ok(false);
    };
    if rec.kind != FileKind::Note || !m.stored.contains(&id) {
        return Ok(false);
    }
    let Ok(gone) = StateVector::decode_v1(gone) else {
        return Ok(false);
    };
    let sv = m.note_sv(id).await?;
    Ok(!client::covers_except(&gone, &sv, rewrites))
}
