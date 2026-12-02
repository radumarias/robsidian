//! What the dispatcher asks of the facade that runs it, for the requests that reach a vault:
//! the vault registry, the vault lock, the vault's storage and a way to post messages that
//! are not replies (vault events).
//!
//! `docs/design/storage.md` ("The vault registry", "Opening a vault in a tab") fixes the
//! steps; the dispatcher runs them and the host does each one where its platform keeps
//! the thing: on the web the registry is `IndexedDB` and the lock a Web Lock, both owned by
//! the worker glue in TypeScript, and the storage is `SqliteVault::open_browser`.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::api::{ServerMessage, Timestamp, VaultId, VaultSummary};
use crate::env::{BoxFuture, Env, MaybeSend, MaybeSync};
use crate::error::Result;
use crate::vault::VaultConfig;

/// Where a registry row is in its life. Rows that are not `ready` are left out of
/// `listVaults`; one whose vault lock is free is finished (deleted) the next time the
/// list is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RegistryStatus {
    /// `createVault` has added the row and not yet made the database.
    Creating,
    /// A vault that opens.
    Ready,
    /// `deleteVault` has started removing the vault's storage.
    Deleting,
}

/// One vault in the registry, in the shape the web keeps in the `IndexedDB` store
/// `robsidian-registry`/`vaults` (keyed by `vaultId`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryRow {
    /// The vault's local id.
    pub vault_id: VaultId,
    /// Its display name. Not safe in an error report.
    pub name: String,
    /// When it was created on this device.
    pub created_at: Timestamp,
    /// When it was last opened on this device.
    pub last_opened_at: Option<Timestamp>,
    /// Where the row is in its life.
    pub status: RegistryStatus,
}

impl RegistryRow {
    /// The row as `listVaults` and `createVault` return it.
    #[must_use]
    pub fn summary(&self) -> VaultSummary {
        VaultSummary {
            vault_id: self.vault_id,
            name: self.name.clone(),
            created_at: self.created_at,
            last_opened_at: self.last_opened_at,
        }
    }
}

/// The platform under a [`Dispatcher`](super::Dispatcher) that serves vaults.
///
/// Object-safe; the dispatcher holds it as `Arc<dyn Host>`. Every method may be called
/// while another is pending, from one task at a time on Wasm.
pub trait Host: MaybeSend + MaybeSync + 'static {
    /// The `Env` vaults run on.
    fn env(&self) -> Arc<dyn Env>;

    /// Posts a message that is not a reply (a vault event) to one client.
    fn post(&self, client: &str, message: &ServerMessage);

    /// Every row of the registry, in any order.
    fn registry_list(&self) -> BoxFuture<'_, Result<Vec<RegistryRow>>>;

    /// Adds or replaces the row with `row.vault_id`. On the web it is written under the
    /// short Web Lock `robsidian-registry`.
    fn registry_put(&self, row: RegistryRow) -> BoxFuture<'_, Result<()>>;

    /// Removes the row of `vault_id`; nothing when there is none.
    fn registry_remove(&self, vault_id: VaultId) -> BoxFuture<'_, Result<()>>;

    /// Takes the vault's lock (`robsidian-vault-<VaultId>` on the web) and keeps it until
    /// [`Host::unlock_vault`]. `wait_ms` 0 asks only if it is free; otherwise the host
    /// waits up to that long, which covers a reloaded tab whose old worker has not let go
    /// yet. `false` when another holder keeps it, including this host itself.
    fn lock_vault(&self, vault_id: VaultId, wait_ms: u32) -> BoxFuture<'_, Result<bool>>;

    /// Releases the lock [`Host::lock_vault`] took. Nothing when it is not held.
    fn unlock_vault(&self, vault_id: VaultId);

    /// Opens (creating when new) the storage of a registered vault, for `Vault::open`.
    /// The caller holds the vault's lock.
    fn open_storage(&self, vault_id: VaultId) -> BoxFuture<'_, Result<VaultConfig>>;

    /// Closes what [`Host::open_storage`] opened, after `Vault::close`, so that the lock
    /// can be released and another tab can open the files. Idempotent.
    ///
    /// # Errors
    ///
    /// When the storage cannot be closed; the caller releases the lock all the same.
    fn close_storage(&self, vault_id: VaultId) -> Result<()>;

    /// Removes the vault's storage for good. The caller holds the vault's lock and no
    /// storage of the vault is open.
    fn delete_storage(&self, vault_id: VaultId) -> BoxFuture<'_, Result<()>>;
}
