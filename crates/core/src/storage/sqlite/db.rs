//! One SQLite database: its connections, how work runs on them, and the schema.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::{FS_SCHEMA_VERSION, SCHEMA_VERSION};
use crate::api::{VaultId, VaultPath};
use crate::env::{Env, MaybeSend, blocking};
use crate::storage::{StorageError, StorageErrorKind};

/// The root folder's row.
pub(super) const ROOT: i64 = 1;
/// `fs_entry.kind` of a file.
pub(super) const KIND_FILE: i64 = 1;
/// `fs_entry.kind` of a folder.
pub(super) const KIND_DIR: i64 = 2;
/// `fs_entry.kind` of a staging row: chunks of an uncommitted writer. Never listed.
pub(super) const KIND_STAGING: i64 = 3;

/// The page size of a new database (P1-15c). A note of a few KB is one `fs_chunk` row kept
/// in its table page; larger pages pack those rows with less slack per page. Set once,
/// before the first table: a database keeps the size it was made with.
pub(super) const PAGE_SIZE: u32 = 16 * 1024;

/// SQLite's page cache on the browser connection, in KiB (P1-15c). `sqlite-wasm-rs` builds
/// SQLite with a default of 16 MB; the cache fills once and then holds that much Wasm
/// memory for as long as the vault is open.
#[cfg(target_family = "wasm")]
pub(super) const BROWSER_CACHE_KIB: u32 = 4 * 1024;

/// Where the database lives. Sets the flags and the journal mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flavour {
    /// In memory: nothing survives the handle.
    Memory,
    /// A file natively: WAL, a reader connection.
    #[cfg(not(target_family = "wasm"))]
    File,
    /// OPFS through sahpool: journal mode `delete`, one connection.
    #[cfg(target_family = "wasm")]
    Browser,
}

impl Flavour {
    pub(super) fn persistent(self) -> bool {
        !matches!(self, Self::Memory)
    }
}

pub(super) struct Db {
    pub(super) env: Arc<dyn Env>,
    pub(super) flavour: Flavour,
    pub(super) vault_id: VaultId,
    /// Files and state share this database and commit together.
    pub(super) colocated: bool,
    /// `close` was called on the files handle.
    pub(super) files_closed: AtomicBool,
    writer: Mutex<Option<Connection>>,
    reader: Option<Mutex<Option<Connection>>>,
    /// Natively, the exclusive lock on the sibling lock file.
    #[cfg(not(target_family = "wasm"))]
    lock_file: Mutex<Option<std::fs::File>>,
    /// On Wasm, the vault's pool, paused at close so another tab can open it.
    #[cfg(target_family = "wasm")]
    pub(super) pool: Option<sqlite_wasm_vfs::sahpool::OpfsSAHPoolUtil>,
    #[cfg(any(test, feature = "test-util"))]
    pub(super) faults: Mutex<Faults>,
}

/// Where one write transaction is, shared by its future and its blocking work, so that
/// dropping the future decides the write ([`Db::write`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum WritePhase {
    #[default]
    Pending,
    Cancelled,
    Done,
}

#[derive(Default)]
struct WriteTicket(Arc<Mutex<WritePhase>>);

impl WriteTicket {
    fn cancelled(&self) -> bool {
        *lock(&self.0) == WritePhase::Cancelled
    }
}

/// Held by the write future; dropping it before the commit cancels the write, and a drop
/// during the commit waits for it.
struct TicketGuard(Arc<Mutex<WritePhase>>);

impl Drop for TicketGuard {
    fn drop(&mut self) {
        let mut phase = lock(&self.0);
        if *phase == WritePhase::Pending {
            *phase = WritePhase::Cancelled;
        }
    }
}

/// The state store's fault tools (feature `test-util`).
#[cfg(any(test, feature = "test-util"))]
#[derive(Default)]
pub(super) struct Faults {
    pub(super) crash: Option<crate::storage::CrashPoint>,
    pub(super) fail_writes: usize,
    /// Write transactions that still succeed before `fail_writes` starts counting.
    pub(super) skip_writes: usize,
}

#[cfg(any(test, feature = "test-util"))]
impl Faults {
    /// Whether a call fails: `changing` calls count towards the crash point.
    fn fails(&mut self, changing: bool) -> bool {
        if let Some(cp) = &self.crash
            && (cp.crashed() || (changing && cp.tick()))
        {
            return true;
        }
        if changing && self.fail_writes > 0 {
            if self.skip_writes > 0 {
                self.skip_writes -= 1;
                return false;
            }
            self.fail_writes -= 1;
            return true;
        }
        false
    }
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The mapping of `docs/design/storage.md`: `SQLITE_FULL` is the browser's quota on the
/// web and a full disk natively.
impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode as C;
        let kind = match error.sqlite_error_code() {
            Some(C::DiskFull) if cfg!(target_family = "wasm") => StorageErrorKind::QuotaExceeded,
            Some(C::DiskFull) => StorageErrorKind::NoSpace,
            Some(C::DatabaseBusy | C::DatabaseLocked) => StorageErrorKind::Busy,
            Some(C::DatabaseCorrupt | C::NotADatabase) => StorageErrorKind::Corrupt,
            Some(C::ReadOnly) => StorageErrorKind::ReadOnly,
            _ => StorageErrorKind::Io,
        };
        StorageError::with_source(kind, error)
    }
}

/// So that a state closure returning the core's error can use `?` on SQLite calls.
impl From<rusqlite::Error> for crate::Error {
    fn from(error: rusqlite::Error) -> Self {
        StorageError::from(error).into()
    }
}

/// What opening found or made.
pub(super) struct Opened {
    pub(super) conn: Connection,
    pub(super) vault_id: VaultId,
}

impl Db {
    pub(super) fn new(
        env: Arc<dyn Env>,
        flavour: Flavour,
        opened: Opened,
        reader: Option<Connection>,
        colocated: bool,
    ) -> Self {
        Self {
            env,
            flavour,
            vault_id: opened.vault_id,
            colocated,
            files_closed: AtomicBool::new(false),
            writer: Mutex::new(Some(opened.conn)),
            reader: reader.map(|r| Mutex::new(Some(r))),
            #[cfg(not(target_family = "wasm"))]
            lock_file: Mutex::new(None),
            #[cfg(target_family = "wasm")]
            pool: None,
            #[cfg(any(test, feature = "test-util"))]
            faults: Mutex::new(Faults::default()),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn with_lock_file(self, file: std::fs::File) -> Self {
        *lock(&self.lock_file) = Some(file);
        self
    }

    /// One write transaction on the writer connection: natively on
    /// [`Env::spawn_blocking`], on Wasm inline. Commits when `f` returns `Ok`, rolls back
    /// otherwise.
    ///
    /// Dropping the future decides the write: once the drop returns, the transaction has
    /// either committed (and every later read sees it) or it never will. Natively the
    /// blocking work runs on another thread and outlives the future, so without this a
    /// dropped write could commit after the caller had moved on and read the old bytes:
    /// two reads after the drop would disagree (the conformance case
    /// `dropped_write_future`). A drop that lands while the commit runs waits for it; that
    /// is one commit at most, and never on Wasm, where the work runs inline.
    pub(super) async fn write<R, E>(
        self: &Arc<Self>,
        f: impl FnOnce(&Transaction<'_>) -> Result<R, E> + MaybeSend + 'static,
    ) -> Result<R, E>
    where
        R: MaybeSend + 'static,
        E: From<StorageError> + MaybeSend + 'static,
    {
        #[cfg(any(test, feature = "test-util"))]
        if lock(&self.faults).fails(true) {
            return Err(E::from(StorageErrorKind::Io.into()));
        }
        let ticket = WriteTicket::default();
        let guard = TicketGuard(Arc::clone(&ticket.0));
        let db = Arc::clone(self);
        let out = blocking(&*self.env, move || {
            // Nobody receives this: the future that would has been dropped.
            let cancelled = || {
                E::from(StorageError::with_source(
                    StorageErrorKind::Io,
                    "the write was dropped before it committed",
                ))
            };
            if ticket.cancelled() {
                return Err(cancelled());
            }
            let mut writer = lock(&db.writer);
            let conn = writer
                .as_mut()
                .ok_or_else(|| E::from(StorageErrorKind::Closed.into()))?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| E::from(e.into()))?;
            let value = f(&tx)?;
            // The commit runs under the ticket, so a drop either comes first and the
            // transaction rolls back, or waits until the commit is done.
            let mut phase = lock(&ticket.0);
            if *phase == WritePhase::Cancelled {
                return Err(cancelled());
            }
            tx.commit().map_err(|e| E::from(e.into()))?;
            *phase = WritePhase::Done;
            Ok(value)
        })
        .await;
        drop(guard);
        out.unwrap_or_else(|e| Err(E::from(StorageError::with_source(StorageErrorKind::Io, e))))
    }

    /// A read on the reader connection (natively, for a file) or the one connection.
    pub(super) async fn read<R, E>(
        self: &Arc<Self>,
        f: impl FnOnce(&Connection) -> Result<R, E> + MaybeSend + 'static,
    ) -> Result<R, E>
    where
        R: MaybeSend + 'static,
        E: From<StorageError> + MaybeSend + 'static,
    {
        #[cfg(any(test, feature = "test-util"))]
        if lock(&self.faults).fails(false) {
            return Err(E::from(StorageErrorKind::Io.into()));
        }
        let db = Arc::clone(self);
        let out = blocking(&*self.env, move || {
            let guard = lock(db.reader.as_ref().unwrap_or(&db.writer));
            let conn = guard
                .as_ref()
                .ok_or_else(|| E::from(StorageErrorKind::Closed.into()))?;
            f(conn)
        })
        .await;
        out.unwrap_or_else(|e| Err(E::from(StorageError::with_source(StorageErrorKind::Io, e))))
    }

    /// Closes the connections and releases the lock. Idempotent.
    /// Runs each migration the database has not had, each with its `user_version` bump in
    /// one transaction. `migrations[i]` takes the schema from version `i + 1` to `i + 2`.
    pub(super) async fn migrate(
        self: &Arc<Self>,
        migrations: &'static [&'static str],
    ) -> Result<(), StorageError> {
        let db = Arc::clone(self);
        let out = blocking(&*self.env, move || {
            let mut guard = lock(&db.writer);
            let conn = guard
                .as_mut()
                .ok_or_else(|| StorageError::new(StorageErrorKind::Closed))?;
            run_migrations(conn, migrations)
        })
        .await;
        out.unwrap_or_else(|e| Err(StorageError::with_source(StorageErrorKind::Io, e)))
    }

    /// Attaches `log` to the writer and the reader (feature `test-util`).
    #[cfg(any(test, feature = "test-util"))]
    pub(super) fn record_statements(
        &self,
        log: &crate::storage::StatementLog,
    ) -> Result<(), StorageError> {
        for conn in std::iter::once(&self.writer).chain(self.reader.as_ref()) {
            let mut guard = lock(conn);
            let conn = guard
                .as_mut()
                .ok_or_else(|| StorageError::new(StorageErrorKind::Closed))?;
            log.attach(conn)?;
        }
        Ok(())
    }

    pub(super) fn close(&self) -> Result<(), StorageError> {
        let reader = self.reader.as_ref().and_then(|reader| lock(reader).take());
        if let Some(conn) = reader {
            conn.close().map_err(|(_, e)| StorageError::from(e))?;
        }
        if let Some(conn) = lock(&self.writer).take() {
            conn.close().map_err(|(_, e)| StorageError::from(e))?;
        }
        #[cfg(not(target_family = "wasm"))]
        lock(&self.lock_file).take();
        Ok(())
    }
}

/// The Unicode tables that computed `name_key`: normalization's and case folding's.
fn run_migrations(conn: &mut Connection, migrations: &[&str]) -> Result<(), StorageError> {
    for (i, sql) in migrations.iter().enumerate() {
        let target = FS_SCHEMA_VERSION + 1 + i64::try_from(i).unwrap_or(i64::MAX);
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < target {
            tx.execute_batch(sql)?;
            tx.execute_batch(&format!("PRAGMA user_version = {target};"))?;
        }
        tx.commit()?;
    }
    Ok(())
}

fn unicode_version() -> String {
    let nfc = unicode_normalization::UNICODE_VERSION;
    let case = char::UNICODE_VERSION;
    format!(
        "nfc {}.{}.{}; case {}.{}.{}",
        nfc.0, nfc.1, nfc.2, case.0, case.1, case.2
    )
}

/// The `VaultPath::key` of one name. The root's empty name keys to itself.
pub(super) fn name_key(name: &str) -> String {
    VaultPath::new(name).map_or_else(|_| String::new(), |p| p.key().as_str().to_owned())
}

/// Sets the pragmas, creates or checks the schema, and tidies up after a crash: the steps
/// of "Opening a vault in a tab" that are about the database.
///
/// `want` is the vault the caller expects; a new database records it, or a new id from
/// `env` when there is none.
pub(super) fn init(
    conn: Connection,
    flavour: Flavour,
    env: &dyn Env,
    want: Option<VaultId>,
) -> Result<Opened, StorageError> {
    crate::sqlite_conn::configure(&conn)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(StorageError::with_source(
            StorageErrorKind::Unsupported,
            "the database was written by a newer core",
        ));
    }
    let fresh = version == 0;
    if fresh {
        // Before the first table.
        conn.execute_batch(&format!(
            "PRAGMA page_size = {PAGE_SIZE}; PRAGMA auto_vacuum = INCREMENTAL;"
        ))?;
    }
    let journal = match flavour {
        #[cfg(not(target_family = "wasm"))]
        Flavour::File => "WAL",
        _ => "DELETE",
    };
    conn.execute_batch(&format!(
        "PRAGMA journal_mode = {journal};
         PRAGMA synchronous = FULL;
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;"
    ))?;
    // In OPFS the one connection keeps its lock between transactions (P1-15a). Without it
    // every statement outside a transaction is a transaction of its own that takes and
    // drops the lock and checks the database again, about a millisecond on sahpool: the
    // scan of an unchanged 5,000-note vault took 8 s. With it the page cache stays valid,
    // and the journal is kept with a zeroed header after each commit instead of being
    // deleted and made again (still crash-safe: a zeroed header is not a hot journal).
    // Nothing else can open the file anyway: the pool's access handles are exclusive, and
    // the vault's Web Lock keeps other tabs out. Natively the reader connection needs the
    // lock released (WAL), so this is the browser's only.
    //
    // The page cache is capped at `BROWSER_CACHE_KIB` (P1-15c, docs/design/storage.md).
    #[cfg(target_family = "wasm")]
    if flavour == Flavour::Browser {
        conn.execute_batch(&format!(
            "PRAGMA locking_mode = EXCLUSIVE; PRAGMA cache_size = -{BROWSER_CACHE_KIB};"
        ))?;
    }
    let vault_id = if fresh {
        let vault_id = want.unwrap_or_else(|| VaultId::generate(env));
        create_schema(&conn, env, vault_id)?;
        vault_id
    } else {
        let stored: String = conn.query_row(
            "SELECT value FROM fs_meta WHERE key = 'vault_id'",
            [],
            |r| r.get(0),
        )?;
        let stored = VaultId::parse(&stored)
            .map_err(|e| StorageError::with_source(StorageErrorKind::Corrupt, e))?;
        if want.is_some_and(|want| want != stored) {
            return Err(StorageError::with_source(
                StorageErrorKind::Corrupt,
                "the database belongs to another vault",
            ));
        }
        tidy(&conn)?;
        stored
    };
    Ok(Opened { conn, vault_id })
}

/// The `fs_` schema of a new database.
///
/// `fs_chunk` is a rowid table with a unique index on `(entry, seq)` (P1-15c): its rows are
/// kept in the table's pages up to almost a page, where a `WITHOUT ROWID` table keeps at
/// most about a quarter of a page in the B-tree and sends the rest of a note to an
/// overflow page of its own. A database made before P1-15c keeps its `WITHOUT ROWID` table
/// and its 4 KB pages: every statement here reads and writes both layouts alike, so it is
/// not migrated (owner decision O6 of the Phase 1 gate, docs/plan/gate-p1.md).
fn create_schema(conn: &Connection, env: &dyn Env, vault_id: VaultId) -> Result<(), StorageError> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE fs_entry (
           id        INTEGER PRIMARY KEY AUTOINCREMENT,
           parent    INTEGER REFERENCES fs_entry(id),
           name      TEXT NOT NULL,
           name_key  TEXT NOT NULL,
           kind      INTEGER NOT NULL,
           size      INTEGER NOT NULL DEFAULT 0,
           modified  INTEGER NOT NULL,
           version   INTEGER NOT NULL,
           UNIQUE (parent, name)
         );
         CREATE INDEX fs_entry_key ON fs_entry (parent, name_key);
         CREATE TABLE fs_chunk (
           entry  INTEGER NOT NULL REFERENCES fs_entry(id) ON DELETE CASCADE,
           seq    INTEGER NOT NULL,
           data   BLOB NOT NULL,
           UNIQUE (entry, seq)
         );
         CREATE TABLE fs_meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;",
    )?;
    tx.execute(
        "INSERT INTO fs_entry (id, parent, name, name_key, kind, modified, version)
         VALUES (?1, NULL, '', '', ?2, ?3, 0)",
        params![ROOT, KIND_DIR, env.now().as_millis()],
    )?;
    tx.execute(
        "INSERT INTO fs_meta (key, value) VALUES
           ('next_version', 1), ('name_key_unicode', ?1), ('vault_id', ?2)",
        params![unicode_version(), vault_id.to_string()],
    )?;
    tx.execute_batch(&format!("PRAGMA user_version = {FS_SCHEMA_VERSION};"))?;
    tx.commit()?;
    Ok(())
}

/// At open: recompute `name_key` when the Unicode tables changed, and delete staging rows
/// left by writers that never committed.
fn tidy(conn: &Connection) -> Result<(), StorageError> {
    let tx = conn.unchecked_transaction()?;
    let recorded: Option<String> = tx
        .query_row(
            "SELECT value FROM fs_meta WHERE key = 'name_key_unicode'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let now = unicode_version();
    if recorded.as_deref() != Some(now.as_str()) {
        let names: Vec<(i64, String)> = tx
            .prepare("SELECT id, name FROM fs_entry WHERE kind IN (?1, ?2)")?
            .query_map(params![KIND_FILE, KIND_DIR], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut update = tx.prepare("UPDATE fs_entry SET name_key = ?2 WHERE id = ?1")?;
        for (id, name) in names {
            update.execute(params![id, name_key(&name)])?;
        }
        drop(update);
        tx.execute(
            "INSERT OR REPLACE INTO fs_meta (key, value) VALUES ('name_key_unicode', ?1)",
            [now],
        )?;
    }
    tx.execute(
        "DELETE FROM fs_chunk WHERE entry IN (SELECT id FROM fs_entry WHERE kind = ?1)",
        [KIND_STAGING],
    )?;
    tx.execute("DELETE FROM fs_entry WHERE kind = ?1", [KIND_STAGING])?;
    tx.commit()?;
    Ok(())
}
