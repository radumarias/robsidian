//! Where a vault's run log is kept (docs/design/agent-loop.md, "The log"): rig-durable's
//! SQLite backends. Natively a file beside the vault's private state; on the web a file of
//! its own in the vault's own OPFS pool.
//!
//! The log holds prompts, note text and tool results in plain text. It stays on the device:
//! it is not in the vault folder, not synced and not exported.

#[cfg(target_family = "wasm")]
use crate::storage::SqliteVault;

/// The log's file name natively, in the directory of the vault's private state, and on the
/// web in the vault's pool (with a leading `/`, as the pool names its files).
pub const LOG_FILE: &str = "agent.sqlite3";

/// The log of a vault whose private state is in `dir`: the SQLite file [`LOG_FILE`] there,
/// in WAL mode with `synchronous = FULL`, created when missing.
///
/// Open it only while this process holds the vault: the vault's lock is what lets every
/// run's lease be taken back at once after a crash.
///
/// # Errors
///
/// rig-durable's storage error: the file cannot be opened or was written by a newer
/// version.
#[cfg(not(target_family = "wasm"))]
pub fn open_file(
    dir: &std::path::Path,
) -> Result<rig_durable::SqliteStorage, rig_durable::StorageError> {
    rig_durable::SqliteStorage::open(dir.join(LOG_FILE))
}

/// The log of the vault `vault` in the browser: the file [`LOG_FILE`] in the vault's own
/// sahpool `rbs-<VaultId>` (OPFS directory `robsidian/<VaultId>/`), a database of its own
/// beside `vault.sqlite3`, opened on the vault's VFS and handed to rig-durable's
/// `OpfsStorage::from_connection`. Rollback journal, `synchronous = FULL`. In the dedicated
/// worker that holds the vault (the leader).
///
/// The log lives and dies with the vault's hold on its pool. A second tab of the same vault
/// never gets here: it does not hold the vault's Web Lock and cannot install the pool. Two
/// vaults in two tabs of one origin each have a pool and a log of their own, so their agents
/// run at the same time. After a reload the old worker's handles outlive it for a moment;
/// that is the vault's open to wait out (`SqliteVault::open_browser` fails `busy` until
/// they are released), and the log opens right after it, with nothing of its own to retry.
///
/// Keep to one log per vault in a worker, and drop it (and everything that holds a clone)
/// before closing the vault: the pool VFS does not coordinate two connections to one file.
/// The pool keeps free slots for the log (`POOL_CAPACITY` of the storage module).
///
/// # Errors
///
/// `closed` when the vault was closed; rig-durable's storage error when the file belongs
/// to something that is not a log, or was written by a newer version.
#[cfg(target_family = "wasm")]
pub fn open_browser(
    vault: &SqliteVault,
) -> Result<rig_durable::OpfsStorage, rig_durable::StorageError> {
    let conn = vault
        .open_pool_file(&format!("/{LOG_FILE}"))
        .map_err(rig_durable::StorageError::backend)?;
    rig_durable::OpfsStorage::from_connection(conn)
}
