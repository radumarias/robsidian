//! Where a vault's run log is kept (docs/design/agent-loop.md, "The log"): rig-durable's
//! SQLite backends. Natively a file beside the vault's private state; on the web a file in
//! OPFS, in the pool rig-durable keeps for the origin.
//!
//! The log holds prompts, note text and tool results in plain text. It stays on the device:
//! it is not in the vault folder, not synced and not exported.

#[cfg(target_family = "wasm")]
use crate::api::VaultId;
#[cfg(target_family = "wasm")]
use crate::env::Env;

/// The log's file name natively, in the directory of the vault's private state.
pub const LOG_FILE: &str = "agent.sqlite3";

/// How long [`open_browser`] keeps trying while another worker of the origin, or the
/// worker of the page before a reload, still holds rig-durable's OPFS pool.
#[cfg(target_family = "wasm")]
pub const OPEN_RETRY_MS: i64 = 5_000;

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

/// The log's database name in OPFS for `vault`.
#[cfg(target_family = "wasm")]
#[must_use]
pub fn browser_name(vault: VaultId) -> String {
    format!("agent-{vault}.sqlite3")
}

/// The log of `vault` in the browser: the database [`browser_name`] in rig-durable's OPFS
/// pool, with a rollback journal and `synchronous = FULL`. In the dedicated worker that
/// holds the vault (the leader).
///
/// rig-durable keeps one pool for the whole origin, in the OPFS directory `rig-durable`,
/// and while one worker has it installed every other worker's open fails. So one tab at a
/// time runs the agent; a second leader (another vault in another tab) gets the error until
/// the first closes. After a reload the old worker's handles outlive it for a moment, so a
/// refused open is tried again for [`OPEN_RETRY_MS`].
///
/// # Errors
///
/// rig-durable's storage error: no OPFS sync access handles here (not a dedicated worker,
/// not a secure context), the pool held elsewhere past the retries, or a log written by a
/// newer version.
#[cfg(target_family = "wasm")]
pub async fn open_browser(
    vault: VaultId,
    env: &dyn Env,
) -> Result<rig_durable::OpfsStorage, rig_durable::StorageError> {
    let name = browser_name(vault);
    let until = env.now().as_millis() + OPEN_RETRY_MS;
    loop {
        match rig_durable::OpfsStorage::open(&name).await {
            Ok(log) => return Ok(log),
            Err(e) if held_elsewhere(&e) && env.now().as_millis() < until => {
                env.sleep(core::time::Duration::from_millis(100)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// The browser's answer when another worker holds an OPFS file.
#[cfg(target_family = "wasm")]
fn held_elsewhere(error: &rig_durable::StorageError) -> bool {
    let text = error.to_string();
    let mut source = std::error::Error::source(error);
    let mut all = text;
    while let Some(cause) = source {
        all.push_str(&cause.to_string());
        source = cause.source();
    }
    all.contains("NoModificationAllowedError") || all.contains("InvalidStateError")
}
