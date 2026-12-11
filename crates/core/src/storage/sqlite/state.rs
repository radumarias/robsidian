//! `StateStore` and `SqliteVault`.

use core::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rusqlite::{Connection, Transaction};

use super::db::{self, Db, Flavour};
use super::files::SqliteStorage;
use crate::api::VaultId;
use crate::env::{Env, MaybeSend};
use crate::error::Result;
use crate::storage::StorageError;

/// A vault's private state: path map, file ids, Yjs documents, the op log and the index,
/// in one SQLite database. Opaque: a host builds one and hands it over; only the core
/// looks inside. Cheap to clone.
///
/// Natively a file database has a writer and a reader connection (journal mode WAL) and
/// an exclusive OS lock on a sibling lock file; on Wasm there is one connection and the
/// Web Lock keeps other tabs out.
#[derive(Clone)]
pub struct StateStore {
    db: Arc<Db>,
}

impl StateStore {
    /// SQLite in memory: tests, and a scratch vault. Mints a new [`VaultId`].
    ///
    /// # Errors
    ///
    /// When SQLite cannot open or set up the database.
    pub fn memory(env: Arc<dyn Env>) -> Result<StateStore> {
        Ok(Self {
            db: Arc::new(open_memory(env, false, None)?),
        })
    }

    /// SQLite in memory for the vault `vault_id` (feature `test-util`): a test host that
    /// keeps registered vaults in memory.
    ///
    /// # Errors
    ///
    /// When SQLite cannot open or set up the database.
    #[cfg(any(test, feature = "test-util"))]
    pub fn memory_for(vault_id: VaultId, env: Arc<dyn Env>) -> Result<StateStore> {
        Ok(Self {
            db: Arc::new(open_memory(env, false, Some(vault_id))?),
        })
    }

    /// A SQLite file `state.sqlite3` in `dir` (app data, keyed by `VaultId`), locked by
    /// the sibling `state.lock`. Natively only.
    ///
    /// # Errors
    ///
    /// [`Error::Busy`](crate::Error::Busy) when another process holds the lock; a
    /// storage error when the folder or database cannot be opened.
    #[cfg(not(target_family = "wasm"))]
    pub async fn open_file(dir: std::path::PathBuf, env: Arc<dyn Env>) -> Result<StateStore> {
        Ok(Self {
            db: Arc::new(open_dir(dir, "state", env, false).await?),
        })
    }

    /// The vault this state belongs to.
    pub(crate) fn vault_id(&self) -> VaultId {
        self.db.vault_id
    }

    /// The files in the same database, when the store came from a [`SqliteVault`].
    pub(crate) fn colocated_files(&self) -> Option<SqliteStorage> {
        self.db
            .colocated
            .then(|| SqliteStorage::new(Arc::clone(&self.db)))
    }

    /// One write transaction. Natively on `Env::spawn_blocking`; on Wasm inline.
    pub(crate) async fn write<R, E>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> core::result::Result<R, E> + MaybeSend + 'static,
    ) -> core::result::Result<R, E>
    where
        R: MaybeSend + 'static,
        E: From<StorageError> + MaybeSend + 'static,
    {
        self.db.write(f).await
    }

    /// A read on the reader connection (natively) or the one connection (Wasm).
    pub(crate) async fn read<R, E>(
        &self,
        f: impl FnOnce(&Connection) -> core::result::Result<R, E> + MaybeSend + 'static,
    ) -> core::result::Result<R, E>
    where
        R: MaybeSend + 'static,
        E: From<StorageError> + MaybeSend + 'static,
    {
        self.db.read(f).await
    }

    /// Brings the schema up to the newest version: runs each of `migrations` the database
    /// has not had, each in one transaction with its `user_version` bump. The vault passes
    /// its own list, so this layer does not depend on the vault's tables.
    pub(crate) async fn migrate(&self, migrations: &'static [&'static str]) -> Result<()> {
        Ok(self.db.migrate(migrations).await?)
    }

    /// Shares a [`CrashPoint`](crate::storage::CrashPoint) with the vault's files
    /// (feature `test-util`): each write transaction is one changing call; after the
    /// crash, reads fail too.
    #[cfg(any(test, feature = "test-util"))]
    pub fn crash_point(&self, point: Option<crate::storage::CrashPoint>) {
        super::db::lock(&self.db.faults).crash = point;
    }

    /// The next `n` write transactions fail with `Io` and change nothing (feature
    /// `test-util`).
    #[cfg(any(test, feature = "test-util"))]
    pub fn fail_writes(&self, n: usize) {
        let mut faults = super::db::lock(&self.db.faults);
        faults.skip_writes = 0;
        faults.fail_writes = n;
    }

    /// After `skip` more write transactions succeed, the next `n` fail with `Io` and
    /// change nothing (feature `test-util`): a failure part way through a flow.
    #[cfg(any(test, feature = "test-util"))]
    pub fn fail_writes_after(&self, skip: usize, n: usize) {
        let mut faults = super::db::lock(&self.db.faults);
        faults.skip_writes = skip;
        faults.fail_writes = n;
    }

    /// Drops every fault: the restart after a crash (feature `test-util`).
    #[cfg(any(test, feature = "test-util"))]
    pub fn clear_faults(&self) {
        *super::db::lock(&self.db.faults) = super::db::Faults::default();
    }

    /// Closes the connections and releases the lock (and, on Wasm, the OPFS pool, so
    /// another tab can open the vault). Idempotent; later calls fail with `closed`.
    ///
    /// # Errors
    ///
    /// When SQLite fails to close, or the pool cannot be paused.
    pub fn close(&self) -> Result<()> {
        self.db.files_closed.store(true, Ordering::SeqCst);
        self.db.close()?;
        #[cfg(target_family = "wasm")]
        if let Some(pool) = &self.db.pool
            && !pool.is_paused()
        {
            pool.pause().map_err(|e| super::browser::map_opfs(&e))?;
        }
        Ok(())
    }
}

impl fmt::Debug for StateStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StateStore").finish_non_exhaustive()
    }
}

/// Files and state in one SQLite database (the web, and tests). A note write, its
/// document and its index rows commit in one transaction.
#[derive(Clone)]
pub struct SqliteVault {
    /// The vault's files.
    pub files: SqliteStorage,
    /// The vault's state, in the same database.
    pub state: StateStore,
}

impl SqliteVault {
    /// Both in memory. Mints a new [`VaultId`].
    ///
    /// # Errors
    ///
    /// When SQLite cannot open or set up the database.
    #[cfg_attr(
        target_family = "wasm",
        allow(
            clippy::arc_with_non_send_sync,
            reason = "single-threaded Wasm; the pool handle is not Send"
        )
    )]
    pub fn memory(env: Arc<dyn Env>) -> Result<SqliteVault> {
        Ok(Self::from_db(Arc::new(open_memory(env, true, None)?)))
    }

    /// Both in the file `vault.sqlite3` in `dir`, locked by the sibling `vault.lock`.
    /// Natively only: tests the browser backend's schema on a real file.
    ///
    /// # Errors
    ///
    /// As [`StateStore::open_file`].
    #[cfg(not(target_family = "wasm"))]
    pub async fn open_file(dir: std::path::PathBuf, env: Arc<dyn Env>) -> Result<SqliteVault> {
        Ok(Self::from_db(Arc::new(
            open_dir(dir, "vault", env, true).await?,
        )))
    }

    /// The vault's database in OPFS: installs the sahpool VFS `rbs-<VaultId>` on the
    /// directory `robsidian/<VaultId>/` and opens `vault.sqlite3`, creating it when new.
    ///
    /// The caller is the leader: it holds the Web Lock `robsidian-vault-<VaultId>`, and
    /// this runs in a dedicated worker.
    ///
    /// # Errors
    ///
    /// `unsupported`/`capability` without OPFS sync access handles (some private
    /// windows); `busy` when another tab holds the pool; `corrupt` when the database
    /// belongs to another vault or is damaged.
    #[cfg(target_family = "wasm")]
    #[allow(
        clippy::arc_with_non_send_sync,
        reason = "single-threaded Wasm; the pool handle is not Send"
    )]
    pub async fn open_browser(vault_id: VaultId, env: Arc<dyn Env>) -> Result<SqliteVault> {
        let db = super::browser::open(vault_id, env).await?;
        Ok(Self::from_db(Arc::new(db)))
    }

    /// A new connection to the file `file` of the vault's own pool (feature `agent`): the
    /// agent's run log, in a file of its own, on the vault's VFS and under the vault's Web
    /// Lock (docs/design/agent-loop.md, "The log"). The caller keeps to one connection per
    /// file and drops it before it closes the vault.
    ///
    /// # Errors
    ///
    /// `closed` after [`close`](Self::close); SQLite's error.
    #[cfg(all(target_family = "wasm", feature = "agent"))]
    pub(crate) fn open_pool_file(&self, file: &str) -> Result<Connection> {
        Ok(super::browser::open_file(&self.state.db, file)?)
    }

    /// Removes the vault's OPFS directory `robsidian/<VaultId>/` and everything in it.
    /// Deletes user data: the caller holds the vault's Web Lock, and no pool of this vault
    /// is open in this worker (close it first). A worker that had the vault open keeps its
    /// paused pool registered, so it cannot open that `VaultId` again; ids are never
    /// reused, and a new worker can.
    ///
    /// # Errors
    ///
    /// `busy` when the pool's files are still open somewhere.
    #[cfg(target_family = "wasm")]
    pub async fn delete_browser(vault_id: VaultId) -> Result<()> {
        Ok(super::browser::delete(vault_id).await?)
    }

    fn from_db(db: Arc<Db>) -> Self {
        Self {
            files: SqliteStorage::new(Arc::clone(&db)),
            state: StateStore { db },
        }
    }

    /// Closes files and state. Idempotent.
    ///
    /// # Errors
    ///
    /// As [`StateStore::close`].
    pub fn close(&self) -> Result<()> {
        self.state.close()
    }

    /// Watches every statement run on the database's connections from now on (feature
    /// `test-util`, row P5-09h): runs and re-prepares, by SQL text.
    ///
    /// # Errors
    ///
    /// When the database is closed or SQLite refuses the trace callback.
    #[cfg(any(test, feature = "test-util"))]
    pub fn record_statements(&self) -> Result<crate::storage::StatementLog> {
        let log = crate::storage::StatementLog::default();
        self.state.db.record_statements(&log)?;
        Ok(log)
    }

    /// The database's size in bytes, without its free pages (feature `test-util`): the
    /// storage budget "database size against the bytes of all files" (performance.md).
    ///
    /// # Errors
    ///
    /// When the database is closed or the query fails.
    #[cfg(any(test, feature = "test-util"))]
    pub async fn database_bytes(&self) -> Result<u64> {
        let bytes: i64 = self
            .state
            .db
            .read(|c| {
                c.query_row(
                    "SELECT (page_count - freelist_count) * page_size
                     FROM pragma_page_count(), pragma_freelist_count(), pragma_page_size()",
                    [],
                    |r| r.get(0),
                )
                .map_err(crate::storage::StorageError::from)
            })
            .await?;
        Ok(u64::try_from(bytes).unwrap_or(0))
    }
}

impl fmt::Debug for SqliteVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteVault").finish_non_exhaustive()
    }
}

fn open_memory(
    env: Arc<dyn Env>,
    colocated: bool,
    want: Option<VaultId>,
) -> core::result::Result<Db, StorageError> {
    let conn = Connection::open_in_memory()?;
    let opened = db::init(conn, Flavour::Memory, &*env, want)?;
    Ok(Db::new(env, Flavour::Memory, opened, None, colocated))
}

#[cfg(not(target_family = "wasm"))]
async fn open_dir(
    dir: std::path::PathBuf,
    stem: &'static str,
    env: Arc<dyn Env>,
    colocated: bool,
) -> core::result::Result<Db, StorageError> {
    use crate::storage::StorageErrorKind;
    use rusqlite::OpenFlags;

    let work_env = Arc::clone(&env);
    let opened = crate::env::blocking(&*env, move || {
        let io = |e: std::io::Error| StorageError::with_source(StorageErrorKind::Io, e);
        std::fs::create_dir_all(&dir).map_err(io)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("{stem}.lock")))
            .map_err(io)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(StorageError::new(StorageErrorKind::Busy));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(io(e)),
        }
        let path = dir.join(format!("{stem}.sqlite3"));
        let conn = Connection::open(&path)?;
        let opened = db::init(conn, Flavour::File, &*work_env, None)?;
        let reader = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        crate::sqlite_conn::configure(&reader)?;
        Ok((opened, reader, lock))
    })
    .await
    .map_err(|e| StorageError::with_source(StorageErrorKind::Io, e))??;
    let (opened, reader, lock) = opened;
    Ok(Db::new(env, Flavour::File, opened, Some(reader), colocated).with_lock_file(lock))
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::api::VaultPath;
    use crate::env::ManualEnv;
    use crate::storage::{Storage, StorageErrorKind, WriteCondition};

    fn env() -> Arc<ManualEnv> {
        Arc::new(ManualEnv::new(7))
    }

    #[test]
    fn colocated_write_commits_with_state_or_not_at_all() {
        let env = env();
        let vault = SqliteVault::memory(env.clone()).unwrap();
        assert!(
            StateStore::memory(env.clone())
                .unwrap()
                .colocated_files()
                .is_none()
        );
        let files = vault.state.colocated_files().expect("from SqliteVault");
        let path = VaultPath::new("note.md").unwrap();

        let (f, p) = (files.clone(), path.clone());
        let failed = env.run_until(
            vault.state.write(move |tx| {
                tx.execute_batch("CREATE TABLE doc (text TEXT); INSERT INTO doc VALUES ('x');")?;
                f.write_in(tx, &p, b"text", &WriteCondition::Any, None)?;
                Err::<(), _>(StorageError::new(StorageErrorKind::Io))
            }),
            4,
        );
        assert!(failed.unwrap().is_err());
        assert_eq!(
            env.run_until(vault.files.stat(&path), 4).unwrap().unwrap(),
            None
        );

        let (f, p) = (files.clone(), path.clone());
        let stat = env
            .run_until(
                vault.state.write(move |tx| {
                    tx.execute_batch(
                        "CREATE TABLE doc (text TEXT); INSERT INTO doc VALUES ('x');",
                    )?;
                    f.write_in(tx, &p, b"text", &WriteCondition::CreateNew, None)
                }),
                4,
            )
            .unwrap()
            .unwrap();
        assert_eq!(stat.size, 4);
        let rows = env
            .run_until(
                vault.state.read(|conn| {
                    conn.query_row("SELECT count(*) FROM doc", [], |r| r.get::<_, i64>(0))
                        .map_err(StorageError::from)
                }),
                4,
            )
            .unwrap()
            .unwrap();
        assert_eq!(rows, 1);
        assert_eq!(
            env.run_until(vault.files.read(&path), 4).unwrap().unwrap(),
            b"text"
        );
        assert_eq!(vault.state.vault_id(), vault.state.clone().vault_id());
    }

    /// P1-15c's layout: larger pages, and content in a rowid table, so a note's chunk row is
    /// kept in its table page rather than an overflow page of its own.
    #[test]
    fn a_new_database_has_the_p1_15c_layout() {
        let env = env();
        let vault = SqliteVault::memory(env.clone()).unwrap();
        let (page_size, chunk_sql) = env
            .run_until(
                vault.state.read(|conn| {
                    let page_size: i64 = conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
                    let sql: String = conn.query_row(
                        "SELECT sql FROM sqlite_schema WHERE name = 'fs_chunk'",
                        [],
                        |r| r.get(0),
                    )?;
                    Ok::<_, StorageError>((page_size, sql))
                }),
                4,
            )
            .unwrap()
            .unwrap();
        assert_eq!(page_size, i64::from(db::PAGE_SIZE));
        assert!(!chunk_sql.contains("WITHOUT ROWID"), "{chunk_sql}");
        assert!(chunk_sql.contains("UNIQUE (entry, seq)"), "{chunk_sql}");
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "robsidian-state-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_second_open_is_busy_and_the_id_survives() {
        let env = env();
        let dir = temp_dir("busy");
        let first = env
            .run_until(StateStore::open_file(dir.clone(), env.clone()), 4)
            .unwrap()
            .unwrap();
        let second = env
            .run_until(StateStore::open_file(dir.clone(), env.clone()), 4)
            .unwrap();
        assert!(matches!(second, Err(crate::Error::Busy)));
        let id = first.vault_id();
        first.close().unwrap();
        first.close().unwrap();
        let again = env
            .run_until(StateStore::open_file(dir.clone(), env.clone()), 4)
            .unwrap()
            .unwrap();
        assert_eq!(again.vault_id(), id);
        again.close().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_newer_schema_is_refused() {
        let env = env();
        let dir = temp_dir("newer");
        let store = env
            .run_until(StateStore::open_file(dir.clone(), env.clone()), 4)
            .unwrap()
            .unwrap();
        env.run_until(
            store.write(|tx| {
                tx.execute_batch("PRAGMA user_version = 99;")?;
                Ok::<_, StorageError>(())
            }),
            4,
        )
        .unwrap()
        .unwrap();
        store.close().unwrap();
        let reopened = env
            .run_until(StateStore::open_file(dir.clone(), env.clone()), 4)
            .unwrap();
        assert!(matches!(reopened, Err(crate::Error::Unsupported { .. })));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn staging_rows_are_removed_at_open() {
        let env = env();
        let dir = temp_dir("staging");
        let vault = env
            .run_until(SqliteVault::open_file(dir.clone(), env.clone()), 4)
            .unwrap()
            .unwrap();
        let path = VaultPath::new("big.bin").unwrap();
        let mut writer = env
            .run_until(
                vault.files.create_writer(&path, WriteCondition::Any, None),
                4,
            )
            .unwrap()
            .unwrap();
        let data = vec![7u8; 5 * super::super::CHUNK_BYTES * 4];
        env.run_until(writer.write(&data), 4).unwrap().unwrap();
        drop(writer);
        let count = |vault: &SqliteVault| {
            env.run_until(
                vault.state.read(|conn| {
                    conn.query_row("SELECT count(*) FROM fs_chunk", [], |r| r.get::<_, i64>(0))
                        .map_err(StorageError::from)
                }),
                4,
            )
            .unwrap()
            .unwrap()
        };
        assert!(
            count(&vault) > 0,
            "the writer flushed chunks to a staging row"
        );
        vault.close().unwrap();
        let vault = env
            .run_until(SqliteVault::open_file(dir.clone(), env.clone()), 4)
            .unwrap()
            .unwrap();
        assert_eq!(count(&vault), 0, "staging rows are deleted at open");
        vault.close().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
