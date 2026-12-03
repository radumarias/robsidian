//! Writing a note's file (the note's "Writing the file"), the retry loop around it, and the
//! debounced flush of dirty notes.

use std::sync::Arc;

use super::VaultInner;
use super::model::{DiskRecord, Model};
use super::outside::{self, Outcome};
use super::persist::{DocKey, FileOp, Row, Source, TailCut};
use crate::api::{FileId, Origin, VaultPath};
use crate::error::{Error, Result};
use crate::model::Hash;
use crate::model::client::{full_state, text_of};
use crate::model::envelope::{self, Decoded, Envelope};
use crate::storage::{SqliteStorage, StorageErrorKind, WriteCondition};

/// What a write did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Written {
    /// The file holds the note's text now.
    Done,
    /// The file already holds these bytes: only the base moved.
    Same,
    /// The file changed since the disk record: merge it first.
    Conflict,
    /// A new file's path is taken by a file the core does not track.
    Exists,
    /// Nothing to write here: suspended, in the trash, or not visible.
    Skipped,
}

/// A write about to happen: the note's state and the file's new bytes and record.
struct Write {
    id: FileId,
    state: Vec<u8>,
    upto: Option<i64>,
    record: DiskRecord,
    bytes: Vec<u8>,
    when: WriteCondition,
}

impl Write {
    fn set_base(&self) -> Row {
        Row::SetBase {
            doc: DocKey::Note(self.id),
            base: self.state.clone(),
            cut: self.upto.map_or(TailCut::All, TailCut::Upto),
        }
    }
}

/// Where a note's file is written: its disk record's path, or its view path for a note
/// with no file yet. `None` for a suspended note or one whose file is in the trash.
fn target(m: &Model, id: FileId, record: Option<&DiskRecord>) -> Option<VaultPath> {
    match record {
        Some(r) if r.suspended => None,
        Some(r) => r.path.clone(),
        None => m.vault.view.files.get(&id).cloned(),
    }
}

/// The envelope of the file as it is and the text it holds; `None` when the file changed
/// since its disk record (or is gone, or is not UTF-8 any more).
async fn current_envelope(
    cx: &Arc<VaultInner>,
    m: &Model,
    id: FileId,
    record: Option<&DiskRecord>,
    path: &VaultPath,
    text: &str,
) -> Result<Option<(Envelope, String)>> {
    if let Some(hint) = m.hints.get(&id) {
        return Ok(Some(hint.clone()));
    }
    let Some(r) = record else {
        return Ok(Some((Envelope::default(), text.to_owned())));
    };
    let bytes = match cx.files().read(path).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind == StorageErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if Hash::of(&bytes) != r.hash {
        return Ok(None);
    }
    Ok(match envelope::decode(&bytes) {
        Decoded::Text { text, envelope } => Some((envelope, text)),
        Decoded::NotUtf8 => None,
    })
}

/// The envelope of bytes `encode` made, as decoding them gives it. They are always UTF-8;
/// `fallback` only keeps this total.
fn written_envelope(bytes: &[u8], fallback: Envelope) -> Envelope {
    match envelope::decode(bytes) {
        Decoded::Text { envelope, .. } => envelope,
        Decoded::NotUtf8 => fallback,
    }
}

/// Writes a note's current text to its file, through the op log, or in one transaction
/// with its record when the files are colocated.
pub(crate) async fn write_note(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<Written> {
    // An earlier write whose closing commit failed is recovered first.
    super::heal(cx, m).await;
    let record = m.files.get(&id).cloned();
    let Some(path) = target(m, id, record.as_ref()) else {
        return Ok(Written::Skipped);
    };
    let note = m.note(id).await?;
    let text = text_of(&note.doc);
    let state = full_state(&note.doc);
    let upto = note.tail_last;
    let Some((envelope, old_text)) =
        current_envelope(cx, m, id, record.as_ref(), &path, &text).await?
    else {
        return Ok(Written::Conflict);
    };
    let bytes = envelope::encode(&text, &old_text, &envelope);
    let hash = Hash::of(&bytes);
    // The record takes the envelope of the bytes written, not of the file before: a line
    // added or removed above an exception moves it, and step 6 of "Merging a change"
    // checks the base against the record (P1-02q).
    let envelope = written_envelope(&bytes, envelope);
    if let Some(r) = &record
        && r.hash == hash
    {
        let mut kept = r.clone();
        kept.envelope = Some(envelope);
        m.commit(vec![
            Row::PutFile(id, kept),
            Row::SetBase {
                doc: DocKey::Note(id),
                base: state,
                cut: upto.map_or(TailCut::All, TailCut::Upto),
            },
        ])
        .await?;
        m.hints.remove(&id);
        return Ok(Written::Same);
    }
    let write = Write {
        id,
        state,
        upto,
        record: DiskRecord {
            path: Some(path),
            stat: record.as_ref().map_or_else(
                || crate::storage::FileStat {
                    kind: crate::storage::EntryKind::File,
                    size: 0,
                    modified: cx.env().now(),
                    version: None,
                    identity: None,
                },
                |r| r.stat.clone(),
            ),
            hash,
            envelope: Some(envelope),
            trash_path: None,
            suspended: false,
        },
        bytes,
        when: record.as_ref().map_or(WriteCondition::CreateNew, |r| {
            WriteCondition::Unchanged(r.stat.clone())
        }),
    };
    let old_hash = record.as_ref().map(|r| r.hash);
    let written = if let Some(files) = cx.config.colocated.clone() {
        write_colocated(m, files, write).await?
    } else {
        write_logged(cx, m, write, old_hash).await?
    };
    if written == Written::Done {
        m.hints.remove(&id);
    }
    Ok(written)
}

/// The colocated write: file and record in one state transaction.
async fn write_colocated(m: &mut Model, files: SqliteStorage, write: Write) -> Result<Written> {
    let base = write.set_base();
    let rows = vec![
        Row::WriteFile {
            files,
            id: write.id,
            record: write.record,
            bytes: write.bytes,
            when: write.when,
        },
        base,
    ];
    match m.commit(rows).await {
        Ok(_) => Ok(Written::Done),
        Err(Error::Conflict { .. }) => Ok(Written::Conflict),
        Err(Error::AlreadyExists { .. }) => Ok(Written::Exists),
        Err(e) => Err(e),
    }
}

/// The write through the op log: the row and the candidate base first, the file, then
/// the record, the base and the row's end.
async fn write_logged(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    mut write: Write,
    old_hash: Option<Hash>,
) -> Result<Written> {
    let key = DocKey::Note(write.id);
    let Some(path) = write.record.path.clone() else {
        return Ok(Written::Skipped);
    };
    // A new file's path taken by a file the core does not track: no row. A row whose
    // write a crash cut off would be recovered against that file as if it were this
    // note's, changed outside, and its text would replace the note's.
    if write.when == WriteCondition::CreateNew && cx.files().stat(&path).await?.is_some() {
        return Ok(Written::Exists);
    }
    let done = m
        .commit(vec![
            Row::OpBegin(FileOp::Write {
                file_id: write.id,
                path: path.clone(),
                old_hash,
                new_hash: write.record.hash,
            }),
            Row::SetCandidate {
                doc: key,
                candidate: Some((write.state.clone(), write.upto.unwrap_or(0))),
            },
        ])
        .await?;
    let seq = done.ops[0];
    let bytes = core::mem::take(&mut write.bytes);
    match cx.files().write(&path, bytes, write.when.clone()).await {
        Ok(stat) => {
            let base = write.set_base();
            write.record.stat = stat;
            m.commit(vec![
                Row::PutFile(write.id, write.record),
                base,
                Row::OpEnd(seq),
            ])
            .await?;
            Ok(Written::Done)
        }
        // The write did not happen (storage replaces a file atomically, or reports an
        // error): the row and the candidate end, as every other file operation's row
        // does. Left open, a later recovery would judge the file by this write's hashes
        // and candidate after the file or the record had moved on: a file changed outside
        // meanwhile matches neither hash, and the candidate it was never written from
        // can become the base and lose the in-app edits. A crash never gets here, since
        // the commit fails with it; its row stays for recovery.
        Err(e) => {
            m.commit(vec![
                Row::OpEnd(seq),
                Row::SetCandidate {
                    doc: key,
                    candidate: None,
                },
            ])
            .await?;
            match e.kind {
                StorageErrorKind::Conflict => Ok(Written::Conflict),
                StorageErrorKind::AlreadyExists => Ok(Written::Exists),
                _ => Err(e.into()),
            }
        }
    }
}

/// Writes a note with the retry loop: a changed file is merged first and the write tried
/// again; a file that is not UTF-8 any more suspends the note's flush; a new file whose
/// path is taken by an untracked file imports that file. Returns whether the vault
/// document changed (an import), so the caller runs the after-change step.
pub(crate) async fn flush_note(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<bool> {
    let mut changed = false;
    for _ in 0..4 {
        match write_note(cx, m, id).await? {
            Written::Done | Written::Same | Written::Skipped => return Ok(changed),
            Written::Conflict => match outside::merge_file(cx, m, id, Source::Disk, true).await? {
                Outcome::NotUtf8 => return Ok(changed),
                Outcome::Gone => {
                    // The file vanished while the note had edits: write it again.
                    m.commit(vec![Row::DeleteFile(id)]).await?;
                }
                // A conflict copy is a new entry: the caller runs the after-change step.
                Outcome::ConflictCopy => changed = true,
                _ => {}
            },
            Written::Exists => {
                let Some(path) = m.vault.view.files.get(&id).cloned() else {
                    return Ok(changed);
                };
                // Another entry's file holds the path: it moves away first, and the note
                // waits (`writable`). Only a file the core does not track is imported.
                if m.record_at(&path).is_some() {
                    return Ok(changed);
                }
                super::scan::import_paths(cx, m, vec![path]).await?;
                return Ok(true);
            }
        }
    }
    Ok(changed)
}

/// Whether a dirty note can be written here. A note with no file yet waits while another
/// entry's file holds its path (a merge loser standing for its keeper, a move not done
/// yet): writing would only meet that file again, and the flush would never rest.
fn writable(m: &Model, id: FileId) -> bool {
    match m.files.get(&id) {
        Some(r) => !r.suspended && r.path.is_some(),
        None => m
            .vault
            .view
            .files
            .get(&id)
            .is_some_and(|p| m.record_at(p).is_none_or(|other| other == id)),
    }
}

/// Whether the flush has work left.
pub(crate) fn pending(m: &Model) -> bool {
    m.dirty.iter().any(|id| writable(m, *id))
}

/// Writes every dirty note that can be written. A dirty note with nowhere to go (not
/// visible and no file here) only moves its base. A note whose flush fails is warned
/// about once, until a flush of it succeeds.
pub(crate) async fn flush_all(cx: &Arc<VaultInner>, m: &mut Model) -> Result<()> {
    // A read-only vault writes nothing; the edits stay in state.
    if cx.config.options.read_only || m.read_only {
        return Ok(());
    }
    let mut imported = false;
    let mut first_error = None;
    for id in m.dirty.clone() {
        let result = if writable(m, id) {
            flush_note(cx, m, id).await
        } else if !m.files.contains_key(&id) && !m.vault.view.files.contains_key(&id) {
            match m.note_state_now(id) {
                Some((state, _)) => m
                    .commit(vec![Row::SetBase {
                        doc: DocKey::Note(id),
                        base: state,
                        cut: TailCut::All,
                    }])
                    .await
                    .map(|_| false),
                None => match m.note(id).await {
                    Ok(note) => {
                        let state = full_state(&note.doc);
                        m.commit(vec![Row::SetBase {
                            doc: DocKey::Note(id),
                            base: state,
                            cut: TailCut::All,
                        }])
                        .await
                        .map(|_| false)
                    }
                    Err(e) => Err(e),
                },
            }
        } else {
            Ok(false)
        };
        match result {
            Ok(changed) => {
                imported |= changed;
                m.track.flush_failing.remove(&id);
            }
            Err(e) => {
                // Once per note until a flush of it succeeds.
                if m.track.flush_failing.insert(id) {
                    cx.warn(&e);
                }
                first_error.get_or_insert(e);
            }
        }
    }
    if imported {
        super::after::after_change(cx, m, Origin::Disk).await?;
    } else if let Err(error) = super::indexing::sync(cx, m).await {
        // An outside change merged while writing changed a note's text.
        cx.warn(&error);
    }
    first_error.map_or(Ok(()), Err)
}
