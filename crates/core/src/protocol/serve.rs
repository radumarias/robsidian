//! The requests that reach a vault: the registry, opening and closing, the tree, content,
//! file and folder requests, and subscriptions (row P1-01c).
//!
//! One [`Vaults`] per [`Dispatcher`](super::Dispatcher) that has a [`Host`]. It holds at
//! most one open vault, as a core instance on the web leads one vault. The steps follow
//! `docs/design/storage.md` ("The vault registry", "Opening a vault in a tab") and
//! `docs/design/core-api.md` ("Several tabs on the web").

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::host::{Host, RegistryRow, RegistryStatus};
use crate::api::{
    ErrorCode, FileList, ListedFile, Reply, Request, ServerMessage, StorageSpec, SubscriptionId,
    VaultId, VaultInfo, VaultOptions,
};
use crate::error::{Error, Result, Target};
use crate::markdown::parse_note;
use crate::storage::{MemoryOptions, MemoryStorage, StateStore};
use crate::vault::{Subscription, Vault, VaultConfig};

/// How long `openVault` waits for the vault's lock before it says the vault is open
/// elsewhere. Long enough for a reloaded tab's old worker to let go of it.
pub const OPEN_LOCK_WAIT_MS: u32 = 2_000;

/// Which vault is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// A scratch vault in memory, not in the registry.
    Memory,
    /// A registered vault.
    Registered(VaultId),
}

struct Open {
    vault: Vault,
    key: Key,
    name: String,
    /// The clients that sent `openVault` and have not left.
    clients: BTreeSet<String>,
}

impl Open {
    fn info(&self) -> VaultInfo {
        let mut info = self.vault.info();
        info.name.clone_from(&self.name);
        info
    }
}

struct Sub {
    client: String,
    sub: Arc<Subscription>,
}

/// The vault side of a dispatcher.
pub(super) struct Vaults {
    host: Arc<dyn Host>,
    /// Held across the awaits of opening and closing, so requests that need the vault
    /// wait for an open in progress.
    slot: async_lock::Mutex<Option<Open>>,
    /// Never held across an `.await`.
    subs: Mutex<BTreeMap<SubscriptionId, Sub>>,
    next_sub: AtomicU32,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn vault_not_found() -> Error {
    Error::NotFound {
        code: ErrorCode::Vault,
        target: Target::None,
    }
}

impl Vaults {
    pub(super) fn new(host: Arc<dyn Host>) -> Self {
        Self {
            host,
            slot: async_lock::Mutex::new(None),
            subs: Mutex::new(BTreeMap::new()),
            next_sub: AtomicU32::new(1),
        }
    }

    /// Runs one request for `client`.
    pub(super) async fn dispatch(&self, client: &str, request: Request) -> Result<Reply> {
        use Request as R;
        Ok(match request {
            R::ListVaults => Reply::VaultList {
                value: self.list_vaults().await?,
            },
            R::CreateVault { name } => Reply::VaultSummary {
                value: self.create_vault(&name).await?.summary(),
            },
            R::DeleteVault { vault_id } => {
                self.delete_vault(vault_id).await?;
                Reply::Unit
            }
            R::OpenVault { spec, options } => Reply::VaultInfo {
                value: self.open(client, spec, options).await?,
            },
            R::CloseVault => {
                self.detach(client).await?;
                Reply::Unit
            }
            R::VaultInfo => Reply::VaultInfo {
                value: self.slot.lock().await.as_ref().ok_or(Error::Closed)?.info(),
            },
            R::Subscribe => Reply::Subscribed {
                value: self.subscribe(client).await?,
            },
            R::Unsubscribe { sub } => {
                self.unsubscribe(client, sub)?;
                Reply::Unit
            }
            request => return Self::on_vault(self.vault().await?, request).await,
        })
    }

    /// The tree, content, file, folder and index requests, on the open vault.
    #[allow(clippy::too_many_lines, reason = "one arm per request")]
    async fn on_vault(vault: Vault, request: Request) -> Result<Reply> {
        use Request as R;
        Ok(match request {
            R::List { dir } => Reply::DirListing {
                value: vault.list(dir.as_ref()).await?,
            },
            R::Entry { id } => Reply::FileEntry {
                value: vault.entry(id).await?,
            },
            R::IdForPath { path } => Reply::MaybeFileId {
                value: vault.id_for_path(&path).await?,
            },
            R::ListFiles { dir, recursive } => {
                let listed = vault.files()?.list(dir.as_ref(), recursive).await?;
                Reply::FileList {
                    value: FileList {
                        entries: listed
                            .into_iter()
                            .map(|e| ListedFile {
                                path: e.path,
                                kind: e.stat.kind,
                                size: e.stat.size,
                                modified: e.stat.modified,
                            })
                            .collect(),
                    },
                }
            }
            R::ReadText { id } => Reply::Text {
                value: vault.read_text(id).await?,
            },
            R::ReadBytes { id } => Reply::Bytes {
                value: vault.read_bytes(id).await?,
            },
            R::CreateNote { path, text } => Reply::FileEntry {
                value: vault.create_note(path, text).await?,
            },
            R::WriteFile {
                path,
                bytes,
                overwrite,
                modified,
            } => Reply::FileEntry {
                value: vault.write_file(path, bytes, overwrite, modified).await?,
            },
            R::Rename { id, to, options } => Reply::FileEntry {
                value: vault.rename(id, to, options).await?,
            },
            R::Delete { id, mode } => {
                vault.delete(id, mode).await?;
                Reply::Unit
            }
            R::CreateFolder { path } => {
                vault.create_folder(path).await?;
                Reply::Unit
            }
            R::RenameFolder { from, to, options } => {
                vault.rename_folder(from, to, options).await?;
                Reply::Unit
            }
            R::DeleteFolder { path, mode } => {
                vault.delete_folder(path, mode).await?;
                Reply::Unit
            }
            R::Metadata { id } => {
                // The note's current text, parsed; ranges cross as UTF-16 code units.
                let text = vault.read_text(id).await?;
                let mut meta = parse_note(&text);
                meta.to_utf16(&text);
                Reply::NoteMetadata {
                    value: Box::new(meta),
                }
            }
            R::Backlinks { id } => Reply::LinkRefs {
                value: vault.backlinks(id).await?,
            },
            R::OutgoingLinks { id } => Reply::LinkRefs {
                value: vault.outgoing_links(id).await?,
            },
            R::UnresolvedLinks { id } => Reply::LinkRefs {
                value: vault.unresolved_links(id).await?,
            },
            R::UnlinkedMentions { id } => Reply::Mentions {
                value: vault.unlinked_mentions(id).await?,
            },
            R::Tags => Reply::TagCounts {
                value: vault.tags().await?,
            },
            R::FilesWithTag { tag } => Reply::FileRefs {
                value: vault.files_with_tag(tag).await?,
            },
            R::Aliases { id } => Reply::AliasRefs {
                value: vault.aliases(id).await?,
            },
            R::Outline { id } => Reply::Headings {
                value: vault.outline(id).await?,
            },
            R::Tasks { id } => Reply::TaskRefs {
                value: vault.tasks(id).await?,
            },
            R::TaskRows => Reply::TaskRows {
                value: vault.task_rows().await?,
            },
            R::TaskSetStatus {
                id,
                line,
                text,
                status,
            } => Reply::TaskRows {
                value: vault.task_set_status(id, line, text, status).await?,
            },
            R::Search { query, limit } => Reply::SearchHits {
                value: vault.search(query, limit).await?,
            },
            R::Query { request } => Reply::QueryResult {
                value: vault.query(request).await?,
            },
            R::Graph { options } => Reply::Graph {
                value: vault.graph(options).await?,
            },
            R::KanbanBoard { id } => Reply::KanbanBoard {
                value: vault.kanban_board(id).await?,
            },
            R::Properties { id } => Reply::NoteProperties {
                value: vault.note_properties(id).await?,
            },
            R::PropertyEdit { id, op } => Reply::NoteProperties {
                value: vault.property_edit(id, op).await?,
            },
            R::KanbanEdit { id, rev, op } => Reply::KanbanBoard {
                value: Some(vault.kanban_edit(id, rev, op).await?),
            },
            R::ProposeEdit { id, request } => Reply::ProposedEdit {
                value: vault.propose_edit(id, request, None).await?,
            },
            R::ProposeCreate {
                path,
                text,
                summary,
            } => Reply::ProposedEdit {
                value: vault.propose_create(path, text, summary, None).await?,
            },
            R::ProposeMove { id, to, summary } => Reply::ProposedEdit {
                value: vault.propose_move(id, to, summary, None).await?,
            },
            R::Proposal { id } => Reply::ProposedEdit {
                value: vault.proposal(id).await?,
            },
            R::Proposals { file } => Reply::ProposedEdits {
                value: vault.proposals(file).await?,
            },
            R::AcceptEdit { id, hunks } => Reply::ProposedEdit {
                value: match hunks {
                    Some(hunks) => vault.accept_edit_hunks(id, hunks).await?,
                    None => vault.accept_edit(id).await?,
                },
            },
            R::RejectEdit { id } => Reply::ProposedEdit {
                value: vault.reject_edit(id).await?,
            },
            R::ResolveLinks { from, targets } => Reply::ResolvedTargets {
                value: vault.resolve_targets(from, &targets).await?,
            },
            R::SuggestLinks { from, query, limit } => Reply::LinkSuggestions {
                value: vault.suggest_links(from, &query, limit).await?,
            },
            R::ReadFileRange { path, offset, len } => Reply::Bytes {
                value: vault.read_file_range(path, offset, len).await?,
            },
            R::ReadFiles { reads } => Reply::FileBatch {
                value: vault.read_files(reads).await?,
            },
            // The uploads (P1-15b import), and anything a later row adds.
            _ => return Err(Error::not_yet()),
        })
    }

    /// Posts every event queued now, so the `entry*`/`folder*` events a request caused
    /// go out before its reply (core-api.md, delivery rule 4).
    pub(super) fn drain_events(&self) {
        let subs = lock(&self.subs);
        for (&id, entry) in subs.iter() {
            while let Some(event) = entry.sub.try_next() {
                self.host
                    .post(&entry.client, &ServerMessage::Event { sub: id, event });
            }
        }
    }

    /// A client is gone: its subscriptions end, and the vault closes when it was the last
    /// client.
    pub(super) async fn client_gone(&self, client: &str) {
        let _ = self.detach(client).await;
    }

    /// The open vault, if any.
    pub(super) async fn current(&self) -> Option<Vault> {
        self.slot
            .lock()
            .await
            .as_ref()
            .map(|open| open.vault.clone())
    }

    async fn vault(&self) -> Result<Vault> {
        self.slot
            .lock()
            .await
            .as_ref()
            .map(|open| open.vault.clone())
            .ok_or(Error::Closed)
    }

    // Registry.

    /// The `ready` vaults, most recently opened first. A `creating` or `deleting` row whose
    /// vault lock is free was left by a crash: its storage is removed and the row dropped.
    async fn list_vaults(&self) -> Result<Vec<crate::api::VaultSummary>> {
        let mut ready = Vec::new();
        for row in self.host.registry_list().await? {
            if row.status == RegistryStatus::Ready {
                ready.push(row);
            } else {
                self.finish_delete(row.vault_id).await;
            }
        }
        ready.sort_by(|a, b| {
            let at = |r: &RegistryRow| r.last_opened_at.unwrap_or(r.created_at);
            at(b).cmp(&at(a)).then_with(|| a.name.cmp(&b.name))
        });
        Ok(ready.iter().map(RegistryRow::summary).collect())
    }

    /// Removes a half-made or half-deleted vault when nobody holds its lock. Failures are
    /// left for the next listing.
    async fn finish_delete(&self, vault_id: VaultId) {
        if !matches!(self.host.lock_vault(vault_id, 0).await, Ok(true)) {
            return;
        }
        if self.host.delete_storage(vault_id).await.is_ok() {
            let _ = self.host.registry_remove(vault_id).await;
        }
        self.host.unlock_vault(vault_id);
    }

    /// Mints the id, makes the database, and registers the vault. The vault is not left
    /// open: the client opens it with `openVault`.
    async fn create_vault(&self, name: &str) -> Result<RegistryRow> {
        let env = self.host.env();
        let name = name.trim();
        let vault_id = VaultId::generate(&*env);
        let mut row = RegistryRow {
            vault_id,
            name: if name.is_empty() { "Vault" } else { name }.to_owned(),
            created_at: env.now(),
            last_opened_at: None,
            status: RegistryStatus::Creating,
        };
        // The lock first, so a listing in between does not take the `creating` row for
        // one a crash left.
        if !self.host.lock_vault(vault_id, 0).await? {
            return Err(Error::Busy);
        }
        let made = async {
            self.host.registry_put(row.clone()).await?;
            drop(self.host.open_storage(vault_id).await?);
            self.host.close_storage(vault_id)
        }
        .await;
        if made.is_err() {
            let _ = self.host.close_storage(vault_id);
        }
        self.host.unlock_vault(vault_id);
        made?;
        row.status = RegistryStatus::Ready;
        self.host.registry_put(row.clone()).await?;
        Ok(row)
    }

    /// Deletes a vault's storage and its row. `busy`/`vaultInUse` while it is open, here or
    /// in another tab.
    async fn delete_vault(&self, vault_id: VaultId) -> Result<()> {
        if let Some(open) = self.slot.lock().await.as_ref()
            && open.key == Key::Registered(vault_id)
        {
            return Err(Error::Busy);
        }
        let mut row = self
            .host
            .registry_list()
            .await?
            .into_iter()
            .find(|r| r.vault_id == vault_id)
            .ok_or_else(vault_not_found)?;
        if !self.host.lock_vault(vault_id, 0).await? {
            return Err(Error::Busy);
        }
        let done = async {
            row.status = RegistryStatus::Deleting;
            self.host.registry_put(row).await?;
            self.host.delete_storage(vault_id).await?;
            self.host.registry_remove(vault_id).await
        }
        .await;
        self.host.unlock_vault(vault_id);
        done
    }

    // Opening and closing.

    /// Opens the vault, or attaches `client` to it when it is the one open.
    #[cfg_attr(
        target_family = "wasm",
        allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
    )]
    async fn open(
        &self,
        client: &str,
        spec: StorageSpec,
        options: VaultOptions,
    ) -> Result<VaultInfo> {
        let key = match spec {
            StorageSpec::Memory => Key::Memory,
            StorageSpec::Browser { vault_id } => Key::Registered(vault_id),
            // A real folder is P2-04's.
            StorageSpec::Folder { .. } => return Err(Error::not_yet()),
        };
        let mut slot = self.slot.lock().await;
        if let Some(open) = slot.as_mut() {
            if open.key != key {
                return Err(Error::Invalid {
                    code: ErrorCode::VaultMismatch,
                    target: Target::None,
                });
            }
            open.clients.insert(client.to_owned());
            return Ok(open.info());
        }
        let env = self.host.env();
        let (vault, name) = match key {
            Key::Memory => {
                let files = MemoryStorage::new(Arc::clone(&env), MemoryOptions::default());
                let state = StateStore::memory(Arc::clone(&env))?;
                let config = VaultConfig::new(Arc::new(files), state, Arc::clone(&env))
                    .with_options(options);
                (Vault::open(config).await?, String::new())
            }
            Key::Registered(vault_id) => {
                let mut row = self
                    .host
                    .registry_list()
                    .await?
                    .into_iter()
                    .find(|r| r.vault_id == vault_id && r.status == RegistryStatus::Ready)
                    .ok_or_else(vault_not_found)?;
                if !self.host.lock_vault(vault_id, OPEN_LOCK_WAIT_MS).await? {
                    return Err(Error::Busy);
                }
                let opened = async {
                    let config = self.host.open_storage(vault_id).await?;
                    Vault::open(config.with_options(options)).await
                }
                .await;
                let vault = match opened {
                    Ok(vault) => vault,
                    Err(error) => {
                        let _ = self.host.close_storage(vault_id);
                        self.host.unlock_vault(vault_id);
                        return Err(error);
                    }
                };
                row.last_opened_at = Some(env.now());
                // Only the order of the vault list depends on it.
                let _ = self.host.registry_put(row.clone()).await;
                (vault, row.name)
            }
        };
        let open = Open {
            vault,
            key,
            name,
            clients: BTreeSet::from([client.to_owned()]),
        };
        let info = open.info();
        *slot = Some(open);
        Ok(info)
    }

    /// Detaches `client`: its subscriptions end, and the vault closes (flushing its
    /// writes, releasing its storage and its lock) when no client is left. Nothing when no
    /// vault is open.
    async fn detach(&self, client: &str) -> Result<()> {
        let closed: Vec<_> = {
            let mut subs = lock(&self.subs);
            let ids: Vec<_> = subs
                .iter()
                .filter(|(_, s)| s.client == client)
                .map(|(&id, _)| id)
                .collect();
            ids.into_iter().filter_map(|id| subs.remove(&id)).collect()
        };
        for entry in closed {
            entry.sub.close();
        }
        let mut slot = self.slot.lock().await;
        let Some(open) = slot.as_mut() else {
            return Ok(());
        };
        open.clients.remove(client);
        if !open.clients.is_empty() {
            return Ok(());
        }
        let Some(open) = slot.take() else {
            return Ok(());
        };
        drop(slot);
        for (_, entry) in core::mem::take(&mut *lock(&self.subs)) {
            entry.sub.close();
        }
        let flushed = open.vault.close().await;
        if let Key::Registered(vault_id) = open.key {
            let released = self.host.close_storage(vault_id);
            self.host.unlock_vault(vault_id);
            flushed?;
            return released;
        }
        flushed
    }

    // Subscriptions.

    async fn subscribe(&self, client: &str) -> Result<SubscriptionId> {
        let vault = self.vault().await?;
        let id = SubscriptionId(self.next_sub.fetch_add(1, Ordering::Relaxed));
        let sub = Arc::new(vault.subscribe());
        lock(&self.subs).insert(
            id,
            Sub {
                client: client.to_owned(),
                sub: Arc::clone(&sub),
            },
        );
        // Background events (a scan, a flush) are posted as they come; the ones a request
        // causes are drained before its reply. The task ends when the subscription or the
        // vault closes.
        let host = Arc::clone(&self.host);
        let client = client.to_owned();
        self.host.env().spawn(Box::pin(async move {
            while let Some(event) = sub.next().await {
                host.post(&client, &ServerMessage::Event { sub: id, event });
            }
        }));
        Ok(id)
    }

    fn unsubscribe(&self, client: &str, sub: SubscriptionId) -> Result<()> {
        let mut subs = lock(&self.subs);
        match subs.get(&sub) {
            Some(entry) if entry.client == client => {
                if let Some(entry) = subs.remove(&sub) {
                    entry.sub.close();
                }
                Ok(())
            }
            _ => Err(Error::NotFound {
                code: ErrorCode::Subscription,
                target: Target::None,
            }),
        }
    }
}
