//! Local operations (the note's "Operations" table) and reads.
//!
//! Each change is one vault-document transaction with one new `rev`, committed with the
//! note document it creates; then the after-change step moves the files and sends the
//! events. A create, a rename or a restore onto a sibling's name is refused on every
//! backend: an equal name is `alreadyExists`, an equal key `invalid`/`nameCollision`.

use std::sync::Arc;

use yrs::Update;
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;

use super::journal::{Entry, Kept, Span};
use super::model::{DiskRecord, Model};
use super::outside::{Outcome, has_doc, not_editable};
use super::persist::{Commit, DocKey, FileOp, Row, Source};
use super::relink::Rewritten;
use super::{VaultInner, after, flush};
use crate::api::{
    DeleteMode, DirListing, ErrorCode, Event, FileEntry, FileId, FileKind, LineageId, Origin,
    Timestamp, VaultPath,
};
use crate::error::{Error, Result, Target};
use crate::model::client::text_of;
use crate::model::envelope::{self, Decoded, Envelope};
use crate::model::genesis::{genesis_id, genesis_update};
use crate::model::incview::{self, Node};
use crate::model::vaultdoc::{
    Blob, Delete, Entry as Renamed, FileRec, FolderRec, FolderState, Parent, Reg, Rewrites,
    VaultDoc, rewrites_any, rewrites_of,
};
use crate::model::view::name_key;
use crate::model::{FolderId, Hash};
use crate::storage::{StorageErrorKind, WriteCondition};

fn not_found(id: FileId) -> Error {
    Error::NotFound {
        code: ErrorCode::File,
        target: Target::File(id),
    }
}

fn folder_not_found(path: &VaultPath) -> Error {
    Error::NotFound {
        code: ErrorCode::Folder,
        target: Target::Path(path.clone()),
    }
}

fn invalid(code: ErrorCode, path: &VaultPath) -> Error {
    Error::Invalid {
        code,
        target: Target::Path(path.clone()),
    }
}

/// A visible sibling the collision check skips: the entry being renamed or restored.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Except {
    None,
    File(FileId),
    Folder(FolderId),
}

/// Refuses `name` in `parent` when a visible sibling has it (`alreadyExists`) or its key
/// (`invalid`/`nameCollision`), on every backend.
pub(crate) fn check_free(
    m: &Model,
    parent: Option<&VaultPath>,
    name: &str,
    except: Except,
) -> Result<()> {
    let path = match parent {
        Some(p) => p.join(name)?,
        None => VaultPath::new(name)?,
    };
    let key = name_key(name);
    // The first sibling with the key, files first, each in id order (P1-02f: from the
    // view's index, not a pass over every entry).
    let first = m
        .vault
        .index
        .siblings(parent, &key)
        .into_iter()
        .find(|node| match (*node, except) {
            (Node::File(id), Except::File(e)) => id != e,
            (Node::Folder(id), Except::Folder(e)) => id != e,
            _ => true,
        });
    let out = match first {
        None => Ok(()),
        Some(node) => {
            let code = match node {
                Node::File(_) => ErrorCode::File,
                Node::Folder(_) => ErrorCode::Folder,
            };
            if m.vault.index.path_of(node).map(VaultPath::file_name) == Some(name) {
                Err(Error::AlreadyExists {
                    code,
                    target: Target::Path(path.clone()),
                })
            } else {
                Err(invalid(ErrorCode::NameCollision, &path))
            }
        }
    };
    if incview::checks() {
        let whole = check_free_whole(m, parent, name, except, &path);
        assert!(
            format!("{out:?}") == format!("{whole:?}"),
            "check_free differs from a pass over the view: {out:?}, whole {whole:?}"
        );
    }
    out
}

/// [`check_free`] by a pass over every visible entry: the check in debug and test builds.
fn check_free_whole(
    m: &Model,
    parent: Option<&VaultPath>,
    name: &str,
    except: Except,
    path: &VaultPath,
) -> Result<()> {
    let key = name_key(name);
    let view = &m.vault.view;
    let files = view
        .files
        .iter()
        .filter(|(id, _)| except != Except::File(**id))
        .map(|(_, p)| (p, ErrorCode::File));
    let folders = view
        .folders
        .iter()
        .filter(|(id, _)| except != Except::Folder(**id))
        .map(|(_, p)| (p, ErrorCode::Folder));
    for (sibling, code) in files.chain(folders) {
        if sibling.parent().as_ref() != parent {
            continue;
        }
        if sibling.file_name() == name {
            return Err(Error::AlreadyExists {
                code,
                target: Target::Path(path.clone()),
            });
        }
        if name_key(sibling.file_name()) == key {
            return Err(invalid(ErrorCode::NameCollision, path));
        }
    }
    Ok(())
}

/// The folder chain of `dir`, creating entries for the folders the view does not hold.
/// `strict` (a local operation) refuses a segment whose key a sibling holds; an import
/// keeps names as storage reports them.
pub(crate) fn ensure_folders(
    m: &Model,
    dir: Option<&VaultPath>,
    rev: u64,
    strict: bool,
    new: &mut Vec<(FolderId, FolderRec, VaultPath)>,
) -> Result<Parent> {
    let Some(dir) = dir else {
        return Ok(Parent::Root);
    };
    let mut parent = Parent::Root;
    let mut at: Option<VaultPath> = None;
    for segment in dir.as_str().split('/') {
        let path = match &at {
            Some(p) => p.join(segment)?,
            None => VaultPath::new(segment)?,
        };
        let known = m.vault.folder_at(&path).or_else(|| {
            new.iter()
                .find(|(_, _, p)| *p == path)
                .map(|(id, _, _)| *id)
        });
        parent = if let Some(id) = known {
            Parent::Folder(id)
        } else {
            if m.vault.file_at(&path, m.case).is_some() {
                return Err(invalid(ErrorCode::NotADirectory, &path));
            }
            if strict {
                check_free(m, at.as_ref(), segment, Except::None)?;
            }
            let id = FolderId::generate(&*m.env);
            new.push((
                id,
                FolderRec {
                    name: Reg::user(segment.to_owned(), rev, 0),
                    parent: Reg::user(parent, rev, 0),
                    state: FolderState::Live,
                },
                path.clone(),
            ));
            Parent::Folder(id)
        };
        at = Some(path);
    }
    Ok(parent)
}

fn insert_folders(
    vd: &VaultDoc,
    txn: &mut yrs::TransactionMut<'_>,
    new: &[(FolderId, FolderRec, VaultPath)],
) {
    for (id, rec, _) in new {
        vd.insert_folder(txn, *id, rec);
    }
}

/// The rows that create a note entry with its genesis at `path`, whose parent folder the
/// view holds. The caller commits them.
pub(crate) fn new_note_rows(
    _cx: &Arc<VaultInner>,
    m: &mut Model,
    path: &VaultPath,
    text: &str,
    source: Source,
) -> Result<(FileId, Vec<Row>)> {
    let rev = m.vault.snapshot.max_rev() + 1;
    let mut new = Vec::new();
    let parent = ensure_folders(m, path.parent().as_ref(), rev, false, &mut new)?;
    let rec = FileRec {
        kind: FileKind::Note,
        name: Reg::user(path.file_name().to_owned(), rev, 0),
        parent: Reg::user(parent, rev, 0),
        deletes: std::collections::BTreeMap::new(),
        genesis: genesis_id(text),
        blob: None,
        marks: std::collections::BTreeMap::new(),
        first: genesis_id(text).map(|_| path.clone()),
    };
    let id = FileId::generate(&*m.env);
    let commit = m.change_vault(source, |vd, txn| {
        insert_folders(vd, txn, &new);
        vd.insert_file(txn, id, &rec);
    });
    let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    rows.push(Row::EnsureDoc {
        doc: DocKey::Note(id),
        lineage: Some(LineageId::generate(&*m.env)),
        base: genesis_update(text),
    });
    Ok((id, rows))
}

/// The rows that create a note with `text` at `old`'s name and parent, with `also` in the
/// same vault transaction (E22 b).
pub(crate) fn new_note_at(
    m: &mut Model,
    old: &FileRec,
    at: &VaultPath,
    text: &str,
    source: Source,
    also: impl FnOnce(&VaultDoc, &mut yrs::TransactionMut<'_>),
) -> (FileId, Vec<Row>) {
    let rev = m.vault.snapshot.max_rev() + 1;
    let rec = FileRec {
        kind: FileKind::Note,
        name: Reg::user(old.name.value.clone(), rev, 0),
        parent: Reg::user(old.parent.value, rev, 0),
        deletes: std::collections::BTreeMap::new(),
        genesis: genesis_id(text),
        blob: None,
        marks: std::collections::BTreeMap::new(),
        first: genesis_id(text).map(|_| at.clone()),
    };
    let id = FileId::generate(&*m.env);
    let commit = m.change_vault(source, |vd, txn| {
        also(vd, txn);
        vd.insert_file(txn, id, &rec);
    });
    let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    rows.push(Row::EnsureDoc {
        doc: DocKey::Note(id),
        lineage: Some(LineageId::generate(&*m.env)),
        base: genesis_update(text),
    });
    (id, rows)
}

/// One visible file as the API shows it.
pub(crate) fn entry(m: &Model, id: FileId) -> Result<FileEntry> {
    let path = m.vault.view.files.get(&id).ok_or_else(|| not_found(id))?;
    let kind = m
        .vault
        .snapshot
        .files
        .get(&id)
        .map_or(FileKind::Note, |r| r.kind);
    let record = m
        .files
        .get(&id)
        .or_else(|| m.files.get(&resolve_for_doc(m, id)));
    Ok(FileEntry {
        id,
        path: path.clone(),
        kind,
        size: record.map_or(0, |r| r.stat.size),
        modified: record.map_or(Timestamp::from_millis(0), |r| r.stat.modified),
    })
}

pub(crate) fn list(m: &Model, dir: Option<&VaultPath>) -> Result<DirListing> {
    if let Some(dir) = dir
        && m.vault.folder_at(dir).is_none()
    {
        return Err(folder_not_found(dir));
    }
    let mut listing = DirListing::default();
    for path in m.vault.view.folders.values() {
        if path.parent().as_ref() == dir {
            listing.folders.push(path.clone());
        }
    }
    for (id, path) in &m.vault.view.files {
        if path.parent().as_ref() == dir {
            listing.files.push(entry(m, *id)?);
        }
    }
    listing.folders.sort();
    listing.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(listing)
}

/// The id reads and edits go to: a twin group's member answers for the keeper of its
/// written group once that keeper's document is here; until then a member held here
/// answers for the group (E5 while it waits). Text follows only written marks (the twin
/// merges write each with its text), so a loser whose merge the view decided and nobody
/// has written yet still answers for itself.
pub(crate) fn resolve_for_doc(m: &Model, id: FileId) -> FileId {
    // A local alias first (the join), then the twin group (E17).
    let id = m.unalias(id);
    let view = &m.vault.view;
    let holder = view.written(id);
    if m.stored.contains(&holder) {
        return holder;
    }
    let keeper = view.resolve(id);
    if m.stored.contains(&keeper) {
        return keeper;
    }
    if m.stored.contains(&id) {
        return id;
    }
    // A keeper whose document has not arrived answers from a loser held here (E5).
    view.merged_into
        .keys()
        .find(|l| view.resolve(**l) == keeper && m.stored.contains(*l))
        .copied()
        .unwrap_or(keeper)
}

pub(crate) fn readable(m: &Model, id: FileId) -> Result<()> {
    let Some(rec) = m.vault.snapshot.files.get(&id) else {
        return Err(not_found(id));
    };
    let waiting = m.vault.view.merged_into.contains_key(&id);
    if !m.vault.view.files.contains_key(&id) && !waiting {
        return Err(not_found(id));
    }
    if rec.kind == FileKind::Attachment {
        return Err(Error::Invalid {
            code: ErrorCode::NotANote,
            target: Target::File(id),
        });
    }
    if !m.stored.contains(&id) {
        return Err(if rec.genesis.is_none() && rec.blob.is_some() {
            not_editable(id)
        } else {
            not_found(id)
        });
    }
    Ok(())
}

pub(crate) async fn read_text(cx: &Arc<VaultInner>, id: FileId) -> Result<String> {
    let target = {
        let m = cx.lock_model().await;
        let target = resolve_for_doc(&m, id);
        readable(&m, target)?;
        target
    };
    if cx.caps.external_writers {
        super::scan::merge_with_fetch(cx, target, Source::Disk).await?;
    }
    let mut m = cx.lock_model().await;
    Ok(text_of(&m.note(target).await?.doc))
}

pub(crate) async fn read_bytes(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<Vec<u8>> {
    let id = resolve_for_doc(m, id);
    let record = m.files.get(&id).cloned();
    if has_doc(m, id) && (m.dirty.contains(&id) || record.as_ref().is_none_or(|r| r.path.is_none()))
    {
        let text = text_of(&m.note(id).await?.doc);
        let (env, old) = match (m.hints.get(&id), &record) {
            (Some(hint), _) => hint.clone(),
            (None, Some(r)) => (
                r.envelope.clone().unwrap_or_default(),
                m.base_text(id).await?,
            ),
            (None, None) => (Envelope::default(), text.clone()),
        };
        return Ok(envelope::encode(&text, &old, &env));
    }
    let path = record.and_then(|r| r.path).ok_or_else(|| not_found(id))?;
    Ok(cx.files().read(&path).await?)
}

/// How a create or a move is made: by the user (the app's own call), or by the user's
/// accept of a proposal, which commits the proposal's new state in the same transaction.
pub(crate) struct Via {
    pub(crate) source: Source,
    pub(crate) also: Vec<Row>,
}

impl Via {
    /// The app's own call.
    pub(crate) fn user() -> Self {
        Self {
            source: Source::Local,
            also: Vec::new(),
        }
    }

    /// An accepted proposal of an agent tool, with the rows that record the accept.
    pub(crate) fn accepted(also: Vec<Row>) -> Self {
        Self {
            source: Source::Agent,
            also,
        }
    }
}

pub(crate) async fn create_note(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    path: VaultPath,
    text: String,
    via: Via,
) -> Result<FileEntry> {
    cx.check_writable(m)?;
    if !path.is_note() {
        return Err(invalid(ErrorCode::NotANote, &path));
    }
    let Decoded::Text { text, envelope } = envelope::decode(text.as_bytes()) else {
        return Err(invalid(ErrorCode::NotANote, &path));
    };
    check_free(m, path.parent().as_ref(), path.file_name(), Except::None)?;
    let rev = m.vault.snapshot.max_rev() + 1;
    let mut new = Vec::new();
    ensure_folders(m, path.parent().as_ref(), rev, true, &mut new)?;
    let (id, mut rows) = new_note_rows(cx, m, &path, &text, via.source)?;
    rows.extend(via.also);
    m.hints.insert(id, (envelope, text));
    m.commit(rows).await?;
    after::after_change(cx, m, via.source.origin()).await?;
    entry(m, id)
}

/// A bytes write: the file, the bytes, and what the file held before (`None` for a new
/// file).
struct BytesWrite<'a> {
    id: FileId,
    path: &'a VaultPath,
    bytes: Vec<u8>,
    old_hash: Option<Hash>,
}

/// How a bytes write ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wrote {
    Done,
    /// The path is held by a file the core does not track.
    Taken,
}

/// Writes bytes for an attachment or a note held as bytes, through the op log (the diff
/// review's MUST 2). `opening` commits with the row (a new file's entry), so a crash
/// leaves the row to say what happened to it; `closing` gives, from the new record, what
/// commits with the row's end (an overwrite's new `blob`, or E22 b), so it is stored only
/// once the file holds the bytes.
async fn write_bytes(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    w: BytesWrite<'_>,
    opening: Vec<Row>,
    closing: impl FnOnce(&mut Model, DiskRecord) -> Vec<Row>,
) -> Result<Wrote> {
    let BytesWrite {
        id,
        path,
        bytes,
        old_hash,
    } = w;
    let hash = Hash::of(&bytes);
    let when = m.files.get(&id).map_or(WriteCondition::CreateNew, |r| {
        WriteCondition::Unchanged(r.stat.clone())
    });
    let mut rows = opening;
    rows.push(Row::OpBegin(FileOp::Write {
        file_id: id,
        path: path.clone(),
        old_hash,
        new_hash: hash,
    }));
    let done = m.commit(rows).await?;
    let seq = done.ops[0];
    let made = match path.parent() {
        Some(parent) => cx.files().create_dir_all(&parent).await,
        None => Ok(()),
    };
    let written = match made {
        Ok(()) => cx.files().write(path, bytes, when).await,
        Err(e) => Err(e),
    };
    match written {
        Ok(stat) => {
            let record = DiskRecord {
                path: Some(path.clone()),
                stat,
                hash,
                envelope: None,
                trash_path: None,
                suspended: false,
            };
            let mut rows = closing(m, record);
            rows.push(Row::OpEnd(seq));
            m.commit(rows).await?;
            Ok(Wrote::Done)
        }
        Err(e) if e.kind == StorageErrorKind::AlreadyExists => {
            m.commit(vec![Row::OpEnd(seq)]).await?;
            Ok(Wrote::Taken)
        }
        Err(e) => {
            m.commit(vec![Row::OpEnd(seq)]).await?;
            Err(e.into())
        }
    }
}

fn taken(path: &VaultPath) -> Error {
    Error::AlreadyExists {
        code: ErrorCode::File,
        target: Target::Path(path.clone()),
    }
}

pub(crate) async fn write_file(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    path: VaultPath,
    bytes: Vec<u8>,
    overwrite: bool,
    _modified: Option<Timestamp>,
) -> Result<FileEntry> {
    cx.check_writable(m)?;
    // A file the core does not track yet is imported first, so it counts as taken.
    if m.vault.file_at(&path, m.case).is_none()
        && !path.is_hidden()
        && m.record_at(&path).is_none()
        && cx
            .files()
            .stat(&path)
            .await?
            .is_some_and(|s| s.kind != crate::storage::EntryKind::Dir)
    {
        super::scan::import_paths(cx, m, vec![path.clone()]).await?;
        after::after_change(cx, m, Origin::Disk).await?;
    }
    if let Some(id) = m.vault.file_at(&path, m.case) {
        if !overwrite {
            return Err(taken(&path));
        }
        return overwrite_entry(cx, m, id, &path, bytes).await;
    }
    check_free(m, path.parent().as_ref(), path.file_name(), Except::None)?;
    let decoded = path.is_note().then(|| envelope::decode(&bytes));
    if let Some(Decoded::Text { text, envelope }) = decoded {
        let rev = m.vault.snapshot.max_rev() + 1;
        ensure_folders(m, path.parent().as_ref(), rev, true, &mut Vec::new())?;
        let (id, rows) = new_note_rows(cx, m, &path, &text, Source::Local)?;
        m.hints.insert(id, (envelope, text));
        m.commit(rows).await?;
        after::after_change(cx, m, Origin::Local).await?;
        return entry(m, id);
    }
    new_bytes_entry(cx, m, &path, bytes).await
}

/// `write_file` onto an entry that is there: a note's text is merged in as an outside
/// change would be; bytes replace an attachment's (or a note held as bytes) content, and a
/// note held as bytes that is text now becomes a new note (E22 b).
async fn overwrite_entry(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    path: &VaultPath,
    bytes: Vec<u8>,
) -> Result<FileEntry> {
    if has_doc(m, id) {
        super::outside::write_onto_note(cx, m, id, &bytes, Source::Local).await?;
        flush::flush_note(cx, m, id).await?;
        after::after_change(cx, m, Origin::Local).await?;
        return entry(m, m.resolve(id));
    }
    let rec = m
        .vault
        .snapshot
        .files
        .get(&id)
        .cloned()
        .ok_or_else(|| not_found(id))?;
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let hash = Hash::of(&bytes);
    let at = m
        .files
        .get(&id)
        .and_then(|r| r.path.clone())
        .unwrap_or_else(|| path.clone());
    let note_text = match envelope::decode(&bytes) {
        Decoded::Text { text, envelope } if rec.kind == FileKind::Note => Some((text, envelope)),
        _ => None,
    };
    // A file not here yet held the entry's blob, as far as this device knows.
    let old_hash = m
        .files
        .get(&id)
        .map(|r| r.hash)
        .or_else(|| rec.blob.as_ref().map(|b| b.hash));
    let mut made = None;
    let job = BytesWrite {
        id,
        path: &at,
        bytes,
        old_hash,
    };
    let wrote = write_bytes(cx, m, job, Vec::new(), |m, record| {
        if let Some((text, envelope)) = note_text {
            // E22 (b) by the API: the bytes-held note is trashed, a new note made.
            let del = Delete::of_bytes(false, rec.blob.as_ref(), hash);
            let (new_id, mut rows) = new_note_at(m, &rec, &at, &text, Source::Local, |vd, txn| {
                vd.delete_file(txn, id, &del);
            });
            rows.push(Row::DeleteFile(id));
            rows.push(Row::PutFile(
                new_id,
                DiskRecord {
                    envelope: Some(envelope),
                    ..record
                },
            ));
            made = Some(new_id);
            return rows;
        }
        let blob = Blob::after(rec.blob.as_ref(), hash, size);
        let commit = m.change_vault(Source::Local, |vd, txn| {
            vd.set_blob(txn, id, &blob);
            // An entry the view brought back and nobody took its deletes away yet: the
            // change takes away those its new version settles (P1-02l, change 5).
            if vd.settle(txn, id, &blob) {
                #[cfg(test)]
                super::testkit::probe("change of bytes settles a delete");
            }
        });
        let mut rows: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
        rows.push(Row::PutFile(id, record));
        rows
    })
    .await?;
    if wrote == Wrote::Taken {
        super::scan::import_paths(cx, m, vec![at.clone()]).await?;
        after::after_change(cx, m, Origin::Disk).await?;
        return Err(taken(&at));
    }
    if let Some(new_id) = made {
        after::after_change(cx, m, Origin::Local).await?;
        return entry(m, new_id);
    }
    cx.emit(&Event::FileChanged {
        id,
        origin: Origin::Local,
    });
    after::after_change(cx, m, Origin::Local).await?;
    entry(m, m.resolve(id))
}

/// A new entry held as bytes: an attachment, or a note that is not UTF-8. The entry
/// commits with the op-log row and the folder records with the row's end; a write that
/// fails deletes the entry and its new folders again.
async fn new_bytes_entry(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    path: &VaultPath,
    bytes: Vec<u8>,
) -> Result<FileEntry> {
    let rev = m.vault.snapshot.max_rev() + 1;
    let mut new = Vec::new();
    let parent = ensure_folders(m, path.parent().as_ref(), rev, true, &mut new)?;
    let hash = Hash::of(&bytes);
    let rec = FileRec {
        kind: if path.is_note() {
            FileKind::Note
        } else {
            FileKind::Attachment
        },
        name: Reg::user(path.file_name().to_owned(), rev, 0),
        parent: Reg::user(parent, rev, 0),
        deletes: std::collections::BTreeMap::new(),
        genesis: None,
        blob: Some(Blob::after(
            None,
            hash,
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        )),
        marks: std::collections::BTreeMap::new(),
        first: None,
    };
    let id = FileId::generate(&*m.env);
    let commit = m.change_vault(Source::Local, |vd, txn| {
        insert_folders(vd, txn, &new);
        vd.insert_file(txn, id, &rec);
    });
    let opening: Vec<Row> = commit.into_iter().map(Row::Commit).collect();
    let folders: Vec<(FolderId, VaultPath)> = new.iter().map(|(f, _, p)| (*f, p.clone())).collect();
    let job = BytesWrite {
        id,
        path,
        bytes,
        old_hash: None,
    };
    let wrote = write_bytes(cx, m, job, opening, |_, record| {
        let mut rows: Vec<Row> = folders
            .iter()
            .map(|(f, p)| Row::PutFolder(*f, p.clone()))
            .collect();
        rows.push(Row::PutFile(id, record));
        rows
    })
    .await;
    let failed = match wrote {
        Ok(Wrote::Done) => {
            after::after_change(cx, m, Origin::Local).await?;
            return entry(m, id);
        }
        // A file the core does not track came in the way meanwhile: it is imported.
        Ok(Wrote::Taken) => taken(path),
        Err(e) => e,
    };
    // Not there when the opening commit itself failed (the vault document was reloaded).
    if m.vault.snapshot.files.contains_key(&id) {
        let undo = m.change_vault(Source::Local, |vd, txn| {
            vd.delete_file(txn, id, &Delete::of_bytes(true, rec.blob.as_ref(), hash));
            for (f, _, _) in &new {
                vd.set_folder_state(txn, *f, FolderState::Deleted);
            }
        });
        m.commit(undo.into_iter().map(Row::Commit).collect())
            .await?;
    }
    if matches!(failed, Error::AlreadyExists { .. }) {
        super::scan::import_paths(cx, m, vec![path.clone()]).await?;
        after::after_change(cx, m, Origin::Disk).await?;
    }
    Err(failed)
}

fn visible_file(m: &Model, id: FileId) -> Result<(FileId, FileRec)> {
    let id = m.resolve(id);
    if !m.vault.view.files.contains_key(&id) {
        return Err(not_found(id));
    }
    let rec = m
        .vault
        .snapshot
        .files
        .get(&id)
        .cloned()
        .ok_or_else(|| not_found(id))?;
    Ok((id, rec))
}

pub(crate) async fn rename(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    to: VaultPath,
    update_links: bool,
    via: Via,
) -> Result<FileEntry> {
    cx.check_writable(m)?;
    let (id, rec) = visible_file(m, id)?;
    if to.is_note() != (rec.kind == FileKind::Note) {
        return Err(invalid(ErrorCode::NotANote, &to));
    }
    check_free(m, to.parent().as_ref(), to.file_name(), Except::File(id))?;
    let rev = m.vault.snapshot.max_rev() + 1;
    let mut new = Vec::new();
    let parent = ensure_folders(m, to.parent().as_ref(), rev, true, &mut new)?;
    let name = to.file_name().to_owned();
    let rewritten = if update_links {
        let from = m
            .vault
            .view
            .files
            .get(&id)
            .cloned()
            .ok_or_else(|| not_found(id))?;
        super::relink::rewrite_links(cx, m, &[(id, from, to.clone())]).await?
    } else {
        Rewritten::default()
    };
    let mut rw = inherit(
        update_links,
        &rec.name,
        &rec.parent,
        (&name, &parent),
        rewritten.rw.as_ref(),
    );
    let (stale, mut kept) = stale_entries(m, Renamed::File(id));
    if name != rec.name.value {
        kept.extend(super::relink::kept_of(&rec.name));
    }
    let mut written = (None, None);
    let commit = m.change_vault(via.source, |vd, txn| {
        insert_folders(vd, txn, &new);
        if name != rec.name.value {
            let mut reg = Reg::user(name, rev, rec.name.rev);
            reg.rw = rw.take();
            vd.set_file_name(txn, id, &reg);
            written.0 = Some(reg);
        }
        if parent != rec.parent.value {
            let mut reg = Reg::user(parent, rev, rec.parent.rev);
            reg.rw = rw.take();
            vd.set_file_parent(txn, id, &reg);
            written.1 = Some(reg);
        }
    });
    let mut rows = rewritten.rows;
    rows.extend(commit.map(Row::Commit));
    rows.extend(stale);
    rows.extend(journal_row(
        Renamed::File(id),
        written,
        rewritten.spans,
        kept,
    ));
    rows.extend(via.also);
    m.commit(rows).await?;
    after::after_change(cx, m, via.source.origin()).await?;
    entry(m, id)
}

/// `gone` for a delete: the note document's state vector, or the hash of an attachment
/// or a note held as bytes. A note whose document has not arrived cannot be deleted yet.
async fn gone_of(m: &mut Model, id: FileId, rec: &FileRec, mode: DeleteMode) -> Result<Delete> {
    let permanent = mode == DeleteMode::Permanent;
    if rec.kind == FileKind::Note && m.stored.contains(&id) {
        return Ok(Delete::new(permanent, m.note_sv(id).await?.encode_v1()));
    }
    if let Some(blob) = &rec.blob {
        return Ok(Delete::of_bytes(permanent, Some(blob), blob.hash));
    }
    if let Some(record) = m.files.get(&id) {
        return Ok(Delete::new(permanent, record.hash.0.to_vec()));
    }
    // Retryable: the document arrives with sync (P4-12 gives it its own code).
    Err(Error::Busy)
}

/// An entry held as bytes whose file changed outside the app has the change merged before
/// it is deleted, so that `gone` names the bytes the user has, not the ones before (else
/// the merge after the delete would bring the entry back). Returns whether it merged one;
/// the caller then reads the entry again. A file that cannot be read fails the delete, a
/// folder's included, before anything is deleted: the after-change step would meet the
/// same error when it confirms the file.
async fn merge_before_delete(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<bool> {
    if has_doc(m, id) {
        return Ok(false);
    }
    match super::outside::merge_file(cx, m, id, Source::Disk, false).await? {
        Outcome::Bytes | Outcome::ConflictCopy => {
            #[cfg(test)]
            super::testkit::probe("outside change merged before a delete");
            after::after_change(cx, m, Origin::Disk).await?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

pub(crate) async fn delete(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    mode: DeleteMode,
) -> Result<()> {
    cx.check_writable(m)?;
    let (mut id, mut rec) = visible_file(m, id)?;
    if merge_before_delete(cx, m, id).await? {
        (id, rec) = visible_file(m, id)?;
    }
    if mode == DeleteMode::Trash && m.dirty.contains(&id) {
        flush::flush_note(cx, m, id).await?;
    }
    let del = gone_of(m, id, &rec, mode).await?;
    #[cfg(test)]
    if rec.has_deletes() {
        super::testkit::probe("delete of an entry brought back");
    }
    let commit = m.change_vault(Source::Local, |vd, txn| vd.delete_file(txn, id, &del));
    m.commit(commit.into_iter().map(Row::Commit).collect())
        .await?;
    if mode == DeleteMode::Permanent {
        super::files::remove_suspended(cx, m, id).await;
    }
    after::after_change(cx, m, Origin::Local).await
}

/// Brings a trashed or deleted entry back at its last name. The file comes back from
/// `.trash/` when it still has its hash, else it is written from the document. A twin
/// group's member is not restored on its own: the call restores its keeper, and answers
/// `NotFound` when the keeper is neither trashed nor deleted.
pub(crate) async fn restore(cx: &Arc<VaultInner>, m: &mut Model, id: FileId) -> Result<FileEntry> {
    cx.check_writable(m)?;
    let id = m.resolve(id);
    let rec = m
        .vault
        .snapshot
        .files
        .get(&id)
        .cloned()
        .ok_or_else(|| not_found(id))?;
    // Only an entry a delete still hides: one the view brought back is live already.
    if !m.vault.view.dead.contains_key(&id) {
        return Err(not_found(id));
    }
    let parent = match rec.parent.value {
        Parent::Root => None,
        Parent::Folder(f) => Some(
            m.vault
                .view
                .folders
                .get(&m.vault.view.folder_into.get(&f).copied().unwrap_or(f))
                .cloned()
                .ok_or_else(|| not_found(id))?,
        ),
    };
    check_free(m, parent.as_ref(), &rec.name.value, Except::File(id))?;
    let commit = m.change_vault(Source::Local, |vd, txn| {
        vd.restore_file(txn, id);
    });
    m.commit(commit.into_iter().map(Row::Commit).collect())
        .await?;
    after::after_change(cx, m, Origin::Local).await?;
    entry(m, id)
}

pub(crate) async fn create_folder(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    path: VaultPath,
) -> Result<()> {
    cx.check_writable(m)?;
    check_free(m, path.parent().as_ref(), path.file_name(), Except::None)?;
    let rev = m.vault.snapshot.max_rev() + 1;
    let mut new = Vec::new();
    ensure_folders(m, Some(&path), rev, true, &mut new)?;
    let commit = m.change_vault(Source::Local, |vd, txn| insert_folders(vd, txn, &new));
    m.commit(commit.into_iter().map(Row::Commit).collect())
        .await?;
    after::after_change(cx, m, Origin::Local).await
}

/// The `rw` a rename writes (P1-08c): with link updates, its own rewrites, and for each
/// note it did not rewrite, the range the registers it replaces list. Those characters
/// were written for this entry and stay its rewrites: the guard keeps other moves off
/// their links, and the rename that wrote them reads them as carried (L3). Without link
/// updates, none: the user chose not to have links follow.
fn inherit<T: PartialEq>(
    update_links: bool,
    name: &Reg<String>,
    parent: &Reg<T>,
    (new_name, new_parent): (&String, &T),
    rw: Option<&yrs::Any>,
) -> Option<yrs::Any> {
    if !update_links {
        return None;
    }
    let mut all = Rewrites::new();
    if *new_parent != parent.value {
        all.extend(parent.rewrites());
    }
    if *new_name != name.value {
        all.extend(name.rewrites());
    }
    all.extend(rw.map_or_else(Rewrites::new, rewrites_of));
    (!all.is_empty()).then(|| rewrites_any(&all))
}

/// This device's journal entries for `renamed`, dropped by a new rename of it: that rename
/// read every link anew, and carried forward what it could (P1-08c). Their kept rewrites
/// go on in the new rename's entry.
fn stale_entries(m: &Model, renamed: Renamed) -> (Vec<Row>, Vec<Kept>) {
    let mut kept = Vec::new();
    let rows = m
        .journal
        .entries
        .iter()
        .filter(|(_, e)| e.renamed == renamed)
        .map(|(key, e)| {
            kept.extend(e.kept.iter().cloned());
            Row::DropJournal(key.clone())
        })
        .collect();
    (rows, kept)
}

/// The journal entry of a rename whose link rewrites left spans, or that keeps a
/// repair's rewrites (P1-08c), committed with the rename.
fn journal_row(
    renamed: Renamed,
    (name, parent): (Option<Reg<String>>, Option<Reg<Parent>>),
    spans: Vec<Span>,
    kept: Vec<Kept>,
) -> Option<Row> {
    let entry = Entry::new(renamed, (name.as_ref(), parent.as_ref()), spans, kept);
    if entry.is_empty() || (name.is_none() && parent.is_none()) {
        return None;
    }
    Some(Row::PutJournal(entry.key(), entry.to_bytes()))
}

pub(crate) async fn rename_folder(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    from: VaultPath,
    to: VaultPath,
    update_links: bool,
) -> Result<()> {
    cx.check_writable(m)?;
    let id = m
        .vault
        .view
        .folder_at(&from)
        .ok_or_else(|| folder_not_found(&from))?;
    let inside = to == from || to.as_str().starts_with(&format!("{}/", from.as_str()));
    if inside {
        return Err(invalid(ErrorCode::PathRejected, &to));
    }
    check_free(m, to.parent().as_ref(), to.file_name(), Except::Folder(id))?;
    let rec = m
        .vault
        .snapshot
        .folders
        .get(&id)
        .cloned()
        .ok_or_else(|| folder_not_found(&from))?;
    let rev = m.vault.snapshot.max_rev() + 1;
    let mut new = Vec::new();
    let parent = ensure_folders(m, to.parent().as_ref(), rev, true, &mut new)?;
    let name = to.file_name().to_owned();
    let rewritten = if update_links {
        let moves = super::relink::folder_moves(m, &from, &to)?;
        super::relink::rewrite_links(cx, m, &moves).await?
    } else {
        Rewritten::default()
    };
    let mut rw = inherit(
        update_links,
        &rec.name,
        &rec.parent,
        (&name, &parent),
        rewritten.rw.as_ref(),
    );
    let (stale, kept) = stale_entries(m, Renamed::Folder(id));
    let mut written = (None, None);
    let commit = m.change_vault(Source::Local, |vd, txn| {
        insert_folders(vd, txn, &new);
        if name != rec.name.value {
            let mut reg = Reg::user(name, rev, rec.name.rev);
            reg.rw = rw.take();
            vd.set_folder_name(txn, id, &reg);
            written.0 = Some(reg);
        }
        if parent != rec.parent.value {
            let mut reg = Reg::user(parent, rev, rec.parent.rev);
            reg.rw = rw.take();
            vd.set_folder_parent(txn, id, &reg);
            written.1 = Some(reg);
        }
    });
    let mut rows = rewritten.rows;
    rows.extend(commit.map(Row::Commit));
    rows.extend(stale);
    rows.extend(journal_row(
        Renamed::Folder(id),
        written,
        rewritten.spans,
        kept,
    ));
    m.commit(rows).await?;
    after::after_change(cx, m, Origin::Local).await
}

pub(crate) async fn delete_folder(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    path: VaultPath,
    mode: DeleteMode,
) -> Result<()> {
    cx.check_writable(m)?;
    m.vault
        .view
        .folder_at(&path)
        .ok_or_else(|| folder_not_found(&path))?;
    let prefix = format!("{}/", path.as_str());
    let under = |p: &VaultPath| p.as_str().starts_with(&prefix);
    let bytes: Vec<FileId> = m
        .vault
        .view
        .files
        .iter()
        .filter(|(f, p)| under(p) && !has_doc(m, **f))
        .map(|(f, _)| *f)
        .collect();
    for file in bytes {
        merge_before_delete(cx, m, file).await?;
    }
    let id = m
        .vault
        .view
        .folder_at(&path)
        .ok_or_else(|| folder_not_found(&path))?;
    let folders: Vec<FolderId> = m
        .vault
        .view
        .folders
        .iter()
        .filter(|(_, p)| under(p))
        .map(|(f, _)| *f)
        .collect();
    let files: Vec<FileId> = m
        .vault
        .view
        .files
        .iter()
        .filter(|(_, p)| under(p))
        .map(|(f, _)| *f)
        .collect();
    let mut states = Vec::new();
    for file in files {
        if mode == DeleteMode::Trash && m.dirty.contains(&file) {
            flush::flush_note(cx, m, file).await?;
        }
        let rec = m
            .vault
            .snapshot
            .files
            .get(&file)
            .cloned()
            .ok_or_else(|| not_found(file))?;
        states.push((file, gone_of(m, file, &rec, mode).await?));
    }
    let commit = m.change_vault(Source::Local, |vd, txn| {
        vd.set_folder_state(txn, id, FolderState::Deleted);
        for f in &folders {
            vd.set_folder_state(txn, *f, FolderState::Deleted);
        }
        for (file, del) in &states {
            vd.delete_file(txn, *file, del);
        }
    });
    m.commit(commit.into_iter().map(Row::Commit).collect())
        .await?;
    if mode == DeleteMode::Permanent {
        for (file, _) in &states {
            super::files::remove_suspended(cx, m, *file).await;
        }
    }
    after::after_change(cx, m, Origin::Local).await
}

/// An editor's update to a note (the seam of P1-05a's `DocSession::apply_update`).
pub(crate) async fn apply_local_update(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    update: &[u8],
    session: Option<crate::api::SessionId>,
) -> Result<()> {
    cx.check_writable(m)?;
    let id = resolve_for_doc(m, id);
    if !has_doc(m, id) {
        return Err(not_found(id));
    }
    if m.files.get(&id).is_some_and(|r| r.suspended) {
        return Err(not_editable(id));
    }
    if Update::decode_v1(update).is_err() {
        return Err(Error::Invalid {
            code: ErrorCode::UpdateMalformed,
            target: Target::File(id),
        });
    }
    let commit: Option<Commit> = m.apply_note_update(id, update, Source::Local).await?;
    let Some(mut commit) = commit else {
        return Ok(());
    };
    commit.session = session;
    commit_local(cx, m, id, commit).await
}

/// Stores a local change to the note `id` (made in memory, not yet committed) and brings
/// the index and the file following it: what every local edit of a note's text ends with.
pub(crate) async fn commit_local(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    commit: Commit,
) -> Result<()> {
    m.commit(vec![Row::Commit(commit)]).await?;
    let gone = m
        .vault
        .snapshot
        .files
        .get(&id)
        .is_some_and(FileRec::has_deletes);
    if gone || m.vault.view.merged_into.contains_key(&id) {
        after::after_change(cx, m, Origin::Local).await?;
    } else if let Err(error) = super::indexing::sync(cx, m).await {
        cx.warn(&error);
    }
    cx.arm_flush();
    Ok(())
}

/// Removes a file through the op log (a permanent delete).
pub(crate) async fn remove_file(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    path: &VaultPath,
    hash: Hash,
) -> Result<()> {
    let done = m
        .commit(vec![Row::OpBegin(FileOp::Remove {
            file_id: id,
            path: path.clone(),
            old_hash: hash,
        })])
        .await?;
    let seq = done.ops[0];
    match cx.files().remove_file(path).await {
        Ok(()) => {}
        Err(e) if e.kind == StorageErrorKind::NotFound => {}
        Err(e) => {
            m.commit(vec![Row::OpEnd(seq)]).await?;
            return Err(e.into());
        }
    }
    m.commit(vec![Row::DeleteFile(id), Row::OpEnd(seq)]).await?;
    Ok(())
}
