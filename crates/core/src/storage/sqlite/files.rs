//! `SqliteStorage`: a file table in SQLite. Folders are rows of a tree by parent id, names
//! are stored exactly, content is BLOB chunks of [`CHUNK_BYTES`].

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::CHUNK_BYTES;
use super::db::{Db, KIND_DIR, KIND_FILE, KIND_STAGING, ROOT, name_key};
use crate::api::{Timestamp, VaultPath};
use crate::env::BoxFuture;
use crate::storage::{
    BatchError, BatchOp, BatchResult, DirEntry, EntryKind, FileIdentity, FileStat, FileWriter,
    Storage, StorageCaps, StorageError, StorageErrorKind, Version, WriteCondition, check_lengths,
    is_within,
};

/// A writer moves its chunks into the database in transactions of about this size: 2 MB,
/// which with the piece being written bounds what a writer holds (P1-15c, storage.md's
/// attachment memory budget).
const FLUSH_BYTES: usize = 8 * CHUNK_BYTES;

/// A [`Storage`] on a file table in SQLite: the browser backend, and natively a backend
/// on an in-memory or file database for tests.
///
/// Cheap to clone; every clone is the same handle. Atomic writes, renames and batches,
/// names stored exactly (case- and normalization-sensitive), no watching, no outside
/// writers.
#[derive(Clone)]
pub struct SqliteStorage {
    db: Arc<Db>,
}

fn err<T>(kind: StorageErrorKind) -> Result<T, StorageError> {
    Err(StorageError::new(kind))
}

/// One `fs_entry` row.
#[derive(Clone, Copy)]
struct Row {
    id: i64,
    kind: i64,
    size: i64,
    modified: i64,
    version: i64,
}

const ROW: &str = "id, kind, size, modified, version";

impl Row {
    fn from_sql(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: r.get(0)?,
            kind: r.get(1)?,
            size: r.get(2)?,
            modified: r.get(3)?,
            version: r.get(4)?,
        })
    }

    fn is_dir(self) -> bool {
        self.kind == KIND_DIR
    }

    fn stat(self) -> FileStat {
        FileStat {
            kind: if self.is_dir() {
                EntryKind::Dir
            } else {
                EntryKind::File
            },
            size: u64::try_from(self.size).unwrap_or(0),
            modified: Timestamp::from_millis(self.modified),
            version: Some(Version(self.version.to_le_bytes().into())),
            identity: Some(FileIdentity(self.id.to_le_bytes().into())),
        }
    }
}

enum Found {
    Entry(Row),
    Missing,
    UnderFile,
}

fn child(conn: &Connection, parent: i64, name: &str) -> rusqlite::Result<Option<Row>> {
    conn.prepare_cached(&format!(
        "SELECT {ROW} FROM fs_entry WHERE parent = ?1 AND name = ?2"
    ))?
    .query_row(params![parent, name], Row::from_sql)
    .optional()
}

/// Walks the path one segment at a time by `(parent, name)`.
fn resolve(conn: &Connection, path: &str) -> rusqlite::Result<Found> {
    let mut parent = ROOT;
    let mut segments = path.split('/').peekable();
    while let Some(segment) = segments.next() {
        let Some(row) = child(conn, parent, segment)? else {
            return Ok(Found::Missing);
        };
        if segments.peek().is_none() {
            return Ok(Found::Entry(row));
        }
        if !row.is_dir() {
            return Ok(Found::UnderFile);
        }
        parent = row.id;
    }
    Ok(Found::Missing)
}

/// The folder that holds `path`: `NotFound` if missing, `NotADirectory` if a file is in
/// the way.
fn parent_dir(conn: &Connection, path: &VaultPath) -> Result<i64, StorageError> {
    let Some(parent) = path.parent() else {
        return Ok(ROOT);
    };
    match resolve(conn, parent.as_str())? {
        Found::Entry(row) if row.is_dir() => Ok(row.id),
        Found::Entry(_) | Found::UnderFile => err(StorageErrorKind::NotADirectory),
        Found::Missing => err(StorageErrorKind::NotFound),
    }
}

fn next_version(tx: &Transaction<'_>) -> rusqlite::Result<i64> {
    tx.prepare_cached(
        "UPDATE fs_meta SET value = value + 1 WHERE key = 'next_version' RETURNING value - 1",
    )?
    .query_row([], |r| r.get(0))
}

fn insert_chunks(
    tx: &Transaction<'_>,
    entry: i64,
    first: i64,
    data: &[u8],
) -> rusqlite::Result<i64> {
    let mut insert =
        tx.prepare_cached("INSERT INTO fs_chunk (entry, seq, data) VALUES (?1, ?2, ?3)")?;
    let mut seq = first;
    for chunk in data.chunks(CHUNK_BYTES) {
        insert.execute(params![entry, seq, chunk])?;
        seq += 1;
    }
    Ok(seq)
}

fn delete_entry(tx: &Transaction<'_>, id: i64) -> rusqlite::Result<()> {
    tx.prepare_cached("DELETE FROM fs_chunk WHERE entry = ?1")?
        .execute([id])?;
    tx.prepare_cached("DELETE FROM fs_entry WHERE id = ?1")?
        .execute([id])?;
    Ok(())
}

fn row(conn: &Connection, id: i64) -> rusqlite::Result<Row> {
    conn.prepare_cached(&format!("SELECT {ROW} FROM fs_entry WHERE id = ?1"))?
        .query_row([id], Row::from_sql)
}

fn millis(ts: Timestamp) -> i64 {
    ts.as_millis()
}

/// Where a new file goes and what is there now, after the checks every write makes.
fn prepare_write(
    tx: &Transaction<'_>,
    caps: &StorageCaps,
    path: &VaultPath,
    when: &WriteCondition,
) -> Result<(i64, Option<Row>), StorageError> {
    check_lengths(path, caps)?;
    let parent = parent_dir(tx, path)?;
    let existing = child(tx, parent, path.file_name())?;
    match existing {
        Some(row) if row.is_dir() => err(if matches!(when, WriteCondition::CreateNew) {
            StorageErrorKind::AlreadyExists
        } else {
            StorageErrorKind::IsADirectory
        }),
        Some(row) => {
            when.check(Some(&row.stat()))?;
            Ok((parent, Some(row)))
        }
        None => {
            when.check(None)?;
            Ok((parent, None))
        }
    }
}

/// One write, inside a transaction: check the condition, replace the chunks, update the
/// row.
fn write_tx(
    tx: &Transaction<'_>,
    caps: &StorageCaps,
    path: &VaultPath,
    data: &[u8],
    when: &WriteCondition,
    modified: Timestamp,
) -> Result<FileStat, StorageError> {
    let (parent, existing) = prepare_write(tx, caps, path, when)?;
    let version = next_version(tx)?;
    let size =
        i64::try_from(data.len()).map_err(|_| StorageError::new(StorageErrorKind::NoSpace))?;
    let id = if let Some(row) = existing {
        tx.prepare_cached("DELETE FROM fs_chunk WHERE entry = ?1")?
            .execute([row.id])?;
        tx.prepare_cached(
            "UPDATE fs_entry SET size = ?2, modified = ?3, version = ?4 WHERE id = ?1",
        )?
        .execute(params![row.id, size, millis(modified), version])?;
        row.id
    } else {
        let name = path.file_name();
        tx.prepare_cached(
            "INSERT INTO fs_entry (parent, name, name_key, kind, size, modified, version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?
        .execute(params![
            parent,
            name,
            name_key(name),
            KIND_FILE,
            size,
            millis(modified),
            version
        ])?;
        tx.last_insert_rowid()
    };
    insert_chunks(tx, id, 0, data)?;
    Ok(row(tx, id)?.stat())
}

fn rename_tx(
    tx: &Transaction<'_>,
    caps: &StorageCaps,
    from: &VaultPath,
    to: &VaultPath,
    overwrite: bool,
) -> Result<(), StorageError> {
    check_lengths(to, caps)?;
    let Found::Entry(source) = resolve(tx, from.as_str())? else {
        return err(StorageErrorKind::NotFound);
    };
    if from == to {
        return Ok(());
    }
    if source.is_dir() && is_within(to.as_str(), from.as_str()) {
        return err(StorageErrorKind::InvalidPath);
    }
    let parent = parent_dir(tx, to)?;
    let name = to.file_name();
    if let Some(target) = child(tx, parent, name)? {
        if target.is_dir() || source.is_dir() || !overwrite {
            return err(StorageErrorKind::AlreadyExists);
        }
        delete_entry(tx, target.id)?;
    }
    tx.prepare_cached("UPDATE fs_entry SET parent = ?2, name = ?3, name_key = ?4 WHERE id = ?1")?
        .execute(params![source.id, parent, name, name_key(name)])?;
    Ok(())
}

fn remove_file_tx(tx: &Transaction<'_>, path: &VaultPath) -> Result<(), StorageError> {
    match resolve(tx, path.as_str())? {
        Found::Entry(row) if row.is_dir() => err(StorageErrorKind::IsADirectory),
        Found::Entry(row) => Ok(delete_entry(tx, row.id)?),
        Found::Missing | Found::UnderFile => err(StorageErrorKind::NotFound),
    }
}

/// The ids of a folder and everything under it.
const SUBTREE: &str = "WITH RECURSIVE sub(id) AS (
         SELECT ?1 UNION ALL SELECT e.id FROM fs_entry e JOIN sub ON e.parent = sub.id)";

fn remove_dir_tx(
    tx: &Transaction<'_>,
    path: &VaultPath,
    recursive: bool,
) -> Result<(), StorageError> {
    let row = match resolve(tx, path.as_str())? {
        Found::Entry(row) if row.is_dir() => row,
        Found::Entry(_) => return err(StorageErrorKind::NotADirectory),
        Found::Missing | Found::UnderFile => return err(StorageErrorKind::NotFound),
    };
    let has_children = tx
        .prepare_cached("SELECT 1 FROM fs_entry WHERE parent = ?1 LIMIT 1")?
        .query_row([row.id], |_| Ok(()))
        .optional()?
        .is_some();
    if has_children && !recursive {
        return err(StorageErrorKind::NotEmpty);
    }
    // An explicit recursive CTE over the subtree; no cascade through the tree.
    tx.prepare_cached(&format!(
        "{SUBTREE} DELETE FROM fs_chunk WHERE entry IN (SELECT id FROM sub)"
    ))?
    .execute([row.id])?;
    tx.prepare_cached(&format!(
        "{SUBTREE} DELETE FROM fs_entry WHERE id IN (SELECT id FROM sub)"
    ))?
    .execute([row.id])?;
    Ok(())
}

fn create_dir_all_tx(
    tx: &Transaction<'_>,
    caps: &StorageCaps,
    path: &VaultPath,
    now: Timestamp,
) -> Result<(), StorageError> {
    check_lengths(path, caps)?;
    let mut parent = ROOT;
    for segment in path.as_str().split('/') {
        parent = match child(tx, parent, segment)? {
            Some(row) if row.is_dir() => row.id,
            Some(_) => return err(StorageErrorKind::NotADirectory),
            None => {
                let version = next_version(tx)?;
                tx.prepare_cached(
                    "INSERT INTO fs_entry (parent, name, name_key, kind, modified, version)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?
                .execute(params![
                    parent,
                    segment,
                    name_key(segment),
                    KIND_DIR,
                    millis(now),
                    version
                ])?;
                tx.last_insert_rowid()
            }
        };
    }
    Ok(())
}

fn list_q(
    conn: &Connection,
    dir: Option<&VaultPath>,
    recursive: bool,
) -> Result<Vec<DirEntry>, StorageError> {
    let (id, prefix) = match dir {
        None => (ROOT, String::new()),
        Some(dir) => match resolve(conn, dir.as_str())? {
            Found::Entry(row) if row.is_dir() => (row.id, format!("{}/", dir.as_str())),
            Found::Entry(_) | Found::UnderFile => return err(StorageErrorKind::NotADirectory),
            Found::Missing => return err(StorageErrorKind::NotFound),
        },
    };
    let sql = if recursive {
        "WITH RECURSIVE t(id, path) AS (
           SELECT id, name FROM fs_entry WHERE parent = ?1
           UNION ALL
           SELECT e.id, t.path || '/' || e.name FROM fs_entry e JOIN t ON e.parent = t.id)
         SELECT t.path, e.id, e.kind, e.size, e.modified, e.version
         FROM t JOIN fs_entry e ON e.id = t.id"
    } else {
        "SELECT name, id, kind, size, modified, version FROM fs_entry WHERE parent = ?1"
    };
    let mut statement = conn.prepare_cached(sql)?;
    let rows = statement.query_map([id], |r| {
        let path: String = r.get(0)?;
        let row = Row {
            id: r.get(1)?,
            kind: r.get(2)?,
            size: r.get(3)?,
            modified: r.get(4)?,
            version: r.get(5)?,
        };
        Ok((path, row))
    })?;
    let mut entries = Vec::new();
    for item in rows {
        let (path, row) = item?;
        let path = VaultPath::new(format!("{prefix}{path}"))
            .map_err(|e| StorageError::with_source(StorageErrorKind::Corrupt, e))?;
        entries.push(DirEntry {
            path,
            stat: row.stat(),
        });
    }
    Ok(entries)
}

fn file_row(conn: &Connection, path: &VaultPath) -> Result<Row, StorageError> {
    match resolve(conn, path.as_str())? {
        Found::Entry(row) if row.is_dir() => err(StorageErrorKind::IsADirectory),
        Found::Entry(row) => Ok(row),
        Found::Missing | Found::UnderFile => err(StorageErrorKind::NotFound),
    }
}

/// The chunks of `id` from `first` to `last`, joined. `capacity` is the bytes expected, so
/// that the buffer is not grown, and copied, chunk by chunk.
fn chunks(
    conn: &Connection,
    id: i64,
    first: i64,
    last: i64,
    capacity: usize,
) -> Result<Vec<u8>, StorageError> {
    let mut statement = conn.prepare_cached(
        "SELECT data FROM fs_chunk WHERE entry = ?1 AND seq BETWEEN ?2 AND ?3 ORDER BY seq",
    )?;
    let mut rows = statement.query(params![id, first, last])?;
    let mut data = Vec::with_capacity(capacity);
    while let Some(r) = rows.next()? {
        data.extend_from_slice(
            r.get_ref(0)?
                .as_blob()
                .map_err(|e| StorageError::with_source(StorageErrorKind::Corrupt, e))?,
        );
    }
    Ok(data)
}

fn read_q(conn: &Connection, path: &VaultPath) -> Result<Vec<u8>, StorageError> {
    let row = file_row(conn, path)?;
    // The size is a hint only: a damaged row must not make a huge allocation.
    let size = usize::try_from(row.size).unwrap_or(0).min(64 << 20);
    chunks(conn, row.id, 0, i64::MAX, size)
}

/// Reads of many paths in a row (P5-09g): the folders already walked are remembered, and a file's
/// row and the chunks of the range come in one statement, so a file costs one query, not one for
/// each segment of its path and one for its chunks.
///
/// The statement is one of the batch's own, held for the batch, not taken from the connection's
/// cache for each file. P5-09g made it so because a cached statement was prepared again after
/// each run (5,000 times in an export, 116 of 176 ms in a profile of the worker); since P5-09h
/// no statement is (`crate::sqlite_conn::configure`), and holding it still saves a cache
/// lookup and a reset of the bindings for each file.
struct Folders<'c> {
    folders: std::collections::HashMap<String, i64>,
    statement: rusqlite::Statement<'c>,
}

impl<'c> Folders<'c> {
    fn new(conn: &'c Connection) -> Result<Self, StorageError> {
        Ok(Self {
            folders: std::collections::HashMap::new(),
            statement: conn.prepare(
                "SELECT e.kind, e.size, c.data FROM fs_entry e
                 LEFT JOIN fs_chunk c ON c.entry = e.id AND c.seq BETWEEN ?3 AND ?4
                 WHERE e.parent = ?1 AND e.name = ?2 ORDER BY c.seq",
            )?,
        })
    }

    fn read_range(
        &mut self,
        conn: &Connection,
        path: &VaultPath,
        offset: u64,
        len: u64,
    ) -> Result<Vec<u8>, StorageError> {
        let path = path.as_str();
        let (parent, name) = match path.rsplit_once('/') {
            None => (ROOT, path),
            Some((folder, name)) => {
                let id = if let Some(&id) = self.folders.get(folder) {
                    id
                } else {
                    match resolve(conn, folder)? {
                        Found::Entry(row) if row.is_dir() => {
                            self.folders.insert(folder.to_owned(), row.id);
                            row.id
                        }
                        _ => return err(StorageErrorKind::NotFound),
                    }
                };
                (id, name)
            }
        };
        let chunk = CHUNK_BYTES as u64;
        // Where the first chunk read starts in the file.
        let base = offset / chunk * chunk;
        let first = i64::try_from(offset / chunk).unwrap_or(i64::MAX);
        let last =
            i64::try_from(offset.saturating_add(len).saturating_sub(1) / chunk).unwrap_or(i64::MAX);
        let mut rows = self.statement.query(params![parent, name, first, last])?;
        let mut data = Vec::new();
        let mut found = false;
        while let Some(r) = rows.next()? {
            if !found {
                found = true;
                if r.get::<_, i64>(0)? == KIND_DIR {
                    return err(StorageErrorKind::IsADirectory);
                }
                let size = u64::try_from(r.get::<_, i64>(1)?).unwrap_or(0);
                if offset >= size || len == 0 {
                    return Ok(Vec::new());
                }
                let end = offset.saturating_add(len).min(size);
                data.reserve(usize::try_from(end - base).unwrap_or(0));
            }
            if let rusqlite::types::ValueRef::Blob(b) = r.get_ref(2)? {
                data.extend_from_slice(b);
            }
        }
        if !found {
            return err(StorageErrorKind::NotFound);
        }
        let end = offset.saturating_add(len);
        let stop = usize::try_from(end - base)
            .unwrap_or(usize::MAX)
            .min(data.len());
        let start = usize::try_from(offset - base)
            .unwrap_or(usize::MAX)
            .min(stop);
        data.truncate(stop);
        data.drain(..start);
        Ok(data)
    }
}

fn read_range_q(
    conn: &Connection,
    path: &VaultPath,
    offset: u64,
    len: u64,
) -> Result<Vec<u8>, StorageError> {
    let row = file_row(conn, path)?;
    let size = u64::try_from(row.size).unwrap_or(0);
    if offset >= size || len == 0 {
        return Ok(Vec::new());
    }
    let end = offset.saturating_add(len).min(size);
    let chunk = CHUNK_BYTES as u64;
    let (first, last) = (offset / chunk, (end - 1) / chunk);
    let mut data = chunks(
        conn,
        row.id,
        i64::try_from(first).unwrap_or(i64::MAX),
        i64::try_from(last).unwrap_or(i64::MAX),
        usize::try_from(end - first * chunk).unwrap_or(0),
    )?;
    let stop = usize::try_from(end - first * chunk)
        .unwrap_or(usize::MAX)
        .min(data.len());
    let start = usize::try_from(offset - first * chunk)
        .unwrap_or(usize::MAX)
        .min(stop);
    // Cut in place: a copy of the range held it twice (P1-16b, docs/design/performance.md).
    data.truncate(stop);
    data.drain(..start);
    Ok(data)
}

/// Publishes a staging row's chunks at `path` in one transaction.
fn publish_tx(
    tx: &Transaction<'_>,
    caps: &StorageCaps,
    staging: i64,
    path: &VaultPath,
    when: &WriteCondition,
    modified: Timestamp,
) -> Result<FileStat, StorageError> {
    let (parent, existing) = prepare_write(tx, caps, path, when)?;
    let version = next_version(tx)?;
    let size: i64 = tx
        .prepare_cached("SELECT coalesce(sum(length(data)), 0) FROM fs_chunk WHERE entry = ?1")?
        .query_row([staging], |r| r.get(0))?;
    let id = if let Some(row) = existing {
        tx.prepare_cached("DELETE FROM fs_chunk WHERE entry = ?1")?
            .execute([row.id])?;
        tx.prepare_cached("UPDATE fs_chunk SET entry = ?2 WHERE entry = ?1")?
            .execute([staging, row.id])?;
        tx.prepare_cached(
            "UPDATE fs_entry SET size = ?2, modified = ?3, version = ?4 WHERE id = ?1",
        )?
        .execute(params![row.id, size, millis(modified), version])?;
        tx.prepare_cached("DELETE FROM fs_entry WHERE id = ?1")?
            .execute([staging])?;
        row.id
    } else {
        let name = path.file_name();
        tx.prepare_cached(
            "UPDATE fs_entry SET parent = ?2, name = ?3, name_key = ?4, kind = ?5, size = ?6,
             modified = ?7, version = ?8 WHERE id = ?1",
        )?
        .execute(params![
            staging,
            parent,
            name,
            name_key(name),
            KIND_FILE,
            size,
            millis(modified),
            version
        ])?;
        staging
    };
    Ok(row(tx, id)?.stat())
}

fn apply(
    tx: &Transaction<'_>,
    caps: &StorageCaps,
    now: Timestamp,
    op: BatchOp,
) -> Result<BatchResult, StorageError> {
    match op {
        BatchOp::Write {
            path,
            data,
            when,
            modified,
        } => write_tx(tx, caps, &path, &data, &when, modified.unwrap_or(now))
            .map(BatchResult::Written),
        BatchOp::Rename {
            from,
            to,
            overwrite,
        } => rename_tx(tx, caps, &from, &to, overwrite).map(|()| BatchResult::Done),
        BatchOp::RemoveFile { path } => remove_file_tx(tx, &path).map(|()| BatchResult::Done),
        BatchOp::RemoveDir { path, recursive } => {
            remove_dir_tx(tx, &path, recursive).map(|()| BatchResult::Done)
        }
        BatchOp::CreateDirAll { path } => {
            create_dir_all_tx(tx, caps, &path, now).map(|()| BatchResult::Done)
        }
    }
}

/// A batch failure inside the transaction, with the index of the op.
struct Failed(Option<usize>, StorageError);

impl From<StorageError> for Failed {
    fn from(error: StorageError) -> Self {
        Self(None, error)
    }
}

impl SqliteStorage {
    pub(super) fn new(db: Arc<Db>) -> Self {
        Self { db }
    }

    fn check_open(&self) -> Result<(), StorageError> {
        if self.db.files_closed.load(Ordering::SeqCst) {
            return err(StorageErrorKind::Closed);
        }
        Ok(())
    }

    /// One write inside a state transaction: the colocated path of
    /// `docs/design/storage.md`, where a note, its document and its index rows commit
    /// together. `modified` is the file time to set; `None` means now.
    ///
    /// # Errors
    ///
    /// As [`Storage::write`].
    pub(crate) fn write_in(
        &self,
        tx: &Transaction<'_>,
        path: &VaultPath,
        data: &[u8],
        when: &WriteCondition,
        modified: Option<Timestamp>,
    ) -> Result<FileStat, StorageError> {
        self.check_open()?;
        let now = self.db.env.now();
        write_tx(tx, &self.caps(), path, data, when, modified.unwrap_or(now))
    }

    async fn read_with<R: crate::env::MaybeSend + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> Result<R, StorageError> + crate::env::MaybeSend + 'static,
    ) -> Result<R, StorageError> {
        self.check_open()?;
        self.db.read(f).await
    }

    async fn write_with<R: crate::env::MaybeSend + 'static>(
        &self,
        f: impl FnOnce(&Transaction<'_>, &StorageCaps, Timestamp) -> Result<R, StorageError>
        + crate::env::MaybeSend
        + 'static,
    ) -> Result<R, StorageError> {
        self.check_open()?;
        let caps = self.caps();
        let now = self.db.env.now();
        self.db.write(move |tx| f(tx, &caps, now)).await
    }
}

impl Storage for SqliteStorage {
    fn caps(&self) -> StorageCaps {
        let persistent = self.db.flavour.persistent();
        StorageCaps {
            atomic_write: true,
            atomic_rename: true,
            atomic_batch: true,
            durable: persistent,
            watch: false,
            external_writers: false,
            case_sensitive: true,
            normalization_sensitive: true,
            random_access: false,
            persistent,
            max_name_bytes: 255,
            max_path_bytes: 1024,
        }
    }

    fn stat<'a>(
        &'a self,
        path: &'a VaultPath,
    ) -> BoxFuture<'a, Result<Option<FileStat>, StorageError>> {
        let path = path.clone();
        Box::pin(self.read_with(move |conn| {
            Ok(match resolve(conn, path.as_str())? {
                Found::Entry(row) => Some(row.stat()),
                Found::Missing | Found::UnderFile => None,
            })
        }))
    }

    fn read<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<Vec<u8>, StorageError>> {
        let path = path.clone();
        Box::pin(self.read_with(move |conn| read_q(conn, &path)))
    }

    fn read_range<'a>(
        &'a self,
        path: &'a VaultPath,
        offset: u64,
        len: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, StorageError>> {
        let path = path.clone();
        Box::pin(self.read_with(move |conn| read_range_q(conn, &path, offset, len)))
    }

    fn read_ranges<'a>(
        &'a self,
        reads: &'a [(VaultPath, u64, u64)],
    ) -> BoxFuture<'a, (Vec<u8>, Vec<Result<u32, StorageError>>)> {
        let reads = reads.to_vec();
        Box::pin(async move {
            // One hop to the database for all of them.
            let n = reads.len();
            let done = self
                .read_with(move |conn| {
                    let mut bytes = Vec::new();
                    let mut folders = Folders::new(conn)?;
                    let results = reads
                        .iter()
                        .map(|(path, offset, len)| {
                            let data = folders.read_range(conn, path, *offset, *len)?;
                            bytes.extend_from_slice(&data);
                            Ok(u32::try_from(data.len()).unwrap_or(u32::MAX))
                        })
                        .collect::<Vec<_>>();
                    Ok((bytes, results))
                })
                .await;
            match done {
                Ok(done) => done,
                // A closed storage fails each read.
                Err(e) => (
                    Vec::new(),
                    (0..n).map(|_| Err(StorageError::new(e.kind))).collect(),
                ),
            }
        })
    }

    fn write<'a>(
        &'a self,
        path: &'a VaultPath,
        data: Vec<u8>,
        when: WriteCondition,
    ) -> BoxFuture<'a, Result<FileStat, StorageError>> {
        let path = path.clone();
        Box::pin(self.write_with(move |tx, caps, now| write_tx(tx, caps, &path, &data, &when, now)))
    }

    fn rename<'a>(
        &'a self,
        from: &'a VaultPath,
        to: &'a VaultPath,
        overwrite: bool,
    ) -> BoxFuture<'a, Result<(), StorageError>> {
        let (from, to) = (from.clone(), to.clone());
        Box::pin(self.write_with(move |tx, caps, _| rename_tx(tx, caps, &from, &to, overwrite)))
    }

    fn remove_file<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<(), StorageError>> {
        let path = path.clone();
        Box::pin(self.write_with(move |tx, _, _| remove_file_tx(tx, &path)))
    }

    fn remove_dir<'a>(
        &'a self,
        path: &'a VaultPath,
        recursive: bool,
    ) -> BoxFuture<'a, Result<(), StorageError>> {
        let path = path.clone();
        Box::pin(self.write_with(move |tx, _, _| remove_dir_tx(tx, &path, recursive)))
    }

    fn create_dir_all<'a>(
        &'a self,
        path: &'a VaultPath,
    ) -> BoxFuture<'a, Result<(), StorageError>> {
        let path = path.clone();
        Box::pin(self.write_with(move |tx, caps, now| create_dir_all_tx(tx, caps, &path, now)))
    }

    fn list<'a>(
        &'a self,
        dir: Option<&'a VaultPath>,
        recursive: bool,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>, StorageError>> {
        let dir = dir.cloned();
        Box::pin(self.read_with(move |conn| list_q(conn, dir.as_ref(), recursive)))
    }

    fn close(&self) -> BoxFuture<'_, Result<(), StorageError>> {
        self.db.files_closed.store(true, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }

    fn create_writer<'a>(
        &'a self,
        path: &'a VaultPath,
        when: WriteCondition,
        modified: Option<Timestamp>,
    ) -> BoxFuture<'a, Result<Box<dyn FileWriter + 'a>, StorageError>> {
        Box::pin(async move {
            self.check_open()?;
            let writer: Box<dyn FileWriter + 'a> = Box::new(SqliteWriter {
                files: self.clone(),
                path: path.clone(),
                when,
                modified,
                staging: None,
                next_seq: 0,
                buffer: Vec::new(),
            });
            Ok(writer)
        })
    }

    fn batch(&self, ops: Vec<BatchOp>) -> BoxFuture<'_, Result<Vec<BatchResult>, BatchError>> {
        Box::pin(async move {
            let last = ops.len().saturating_sub(1);
            let fail = |Failed(index, error)| BatchError {
                index: index.unwrap_or(last),
                applied: false,
                error,
            };
            self.check_open().map_err(|e| fail(Failed(Some(0), e)))?;
            let caps = self.caps();
            let now = self.db.env.now();
            self.db
                .write(move |tx| {
                    let mut results = Vec::with_capacity(ops.len());
                    for (index, op) in ops.into_iter().enumerate() {
                        results
                            .push(apply(tx, &caps, now, op).map_err(|e| Failed(Some(index), e))?);
                    }
                    Ok::<_, Failed>(results)
                })
                .await
                .map_err(fail)
        })
    }
}

/// A staged write: full chunks go to a staging row in transactions of about
/// [`FLUSH_BYTES`]; `commit` moves them onto the target in one transaction.
struct SqliteWriter {
    files: SqliteStorage,
    path: VaultPath,
    when: WriteCondition,
    modified: Option<Timestamp>,
    staging: Option<i64>,
    next_seq: i64,
    buffer: Vec<u8>,
}

impl SqliteWriter {
    async fn flush_full_chunks(&mut self) -> Result<(), StorageError> {
        let full = self.buffer.len() / CHUNK_BYTES * CHUNK_BYTES;
        if full == 0 {
            return Ok(());
        }
        // The full chunks leave without a copy; only the remainder (under a chunk) is copied.
        let rest = self.buffer.split_off(full);
        let data = std::mem::replace(&mut self.buffer, rest);
        let (staging, first) = (self.staging, self.next_seq);
        let (id, next) = self
            .files
            .write_with(move |tx, _, now| {
                let id = if let Some(id) = staging {
                    id
                } else {
                    tx.prepare_cached(
                        "INSERT INTO fs_entry (parent, name, name_key, kind, modified, version)
                             VALUES (NULL, '', '', ?1, ?2, 0)",
                    )?
                    .execute(params![KIND_STAGING, millis(now)])?;
                    tx.last_insert_rowid()
                };
                Ok((id, insert_chunks(tx, id, first, &data)?))
            })
            .await?;
        self.staging = Some(id);
        self.next_seq = next;
        Ok(())
    }
}

impl FileWriter for SqliteWriter {
    fn write<'b>(&'b mut self, chunk: &'b [u8]) -> BoxFuture<'b, Result<(), StorageError>> {
        Box::pin(async move {
            self.files.check_open()?;
            self.buffer.extend_from_slice(chunk);
            if self.buffer.len() >= FLUSH_BYTES {
                self.flush_full_chunks().await?;
            }
            Ok(())
        })
    }

    fn commit<'s>(self: Box<Self>) -> BoxFuture<'s, Result<FileStat, StorageError>>
    where
        Self: 's,
    {
        Box::pin(async move {
            let Self {
                files,
                path,
                when,
                modified,
                staging,
                next_seq,
                buffer,
            } = *self;
            let result = files
                .write_with(move |tx, caps, now| {
                    let modified = modified.unwrap_or(now);
                    match staging {
                        None => write_tx(tx, caps, &path, &buffer, &when, modified),
                        Some(id) => {
                            insert_chunks(tx, id, next_seq, &buffer)?;
                            publish_tx(tx, caps, id, &path, &when, modified)
                        }
                    }
                })
                .await;
            if let (Err(_), Some(id)) = (&result, staging) {
                // Best effort; leftovers are deleted at the next open anyway.
                let _ = files
                    .db
                    .write(move |tx| Ok::<_, StorageError>(delete_entry(tx, id)?))
                    .await;
            }
            result
        })
    }
}
