//! The vault handle.
//!
//! One [`Vault`] per open vault: cheap to clone, `Send + Sync` natively, every method an
//! `async fn` taking `&self`. Reads and writes go by [`FileId`]; paths are used to create,
//! rename and look up.
//!
//! The document model (docs/design/document-model.md, P1-02b) lives here: the vault
//! document and the note documents, the view, the scan, outside changes, the file writes
//! through the op log, and the replica seam sync will build on. Every mutating flow runs
//! as a task spawned through [`Env`]; the caller awaits its result, so a caller that is
//! dropped never leaves a flow half done.

mod after;
mod attachments;
mod doc;
mod events;
mod files;
mod flush;
mod indexing;
pub(crate) mod join;
pub(crate) mod journal;
mod kanban;
mod mend;
pub(crate) mod model;
mod open;
mod oplog;
mod ops;
mod outside;
pub(crate) mod persist;
mod properties;
pub(crate) mod proposals;
mod propose;
mod queries;
mod relink;
pub(crate) mod replica;
mod scan;
mod subscription;
mod tasks;
#[cfg(test)]
pub(crate) mod testkit;
#[cfg(test)]
mod tests;

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::api::{
    CoreError, DeleteMode, DirListing, DocSnapshot, ErrorCode, Event, FileBatch, FileEntry, FileId,
    FileRead, FileReadResult, READ_FILES_MAX_BYTES, READ_FILES_MAX_COUNT, RenameOptions,
    StorageCaps, Timestamp, VaultInfo, VaultOptions, VaultPath, VaultState,
};
use crate::env::{BoxFuture, Env, MaybeSend};
use crate::error::{Error, Result, Target};
use crate::storage::{SqliteStorage, SqliteVault, StateStore, Storage};

pub use doc::{DocEventStream, DocSession};
#[cfg(feature = "agent")]
pub(crate) use propose::CallKey;
pub use propose::{
    EditRequest, MAX_EDITS, MAX_HUNKS, MAX_KEY_BYTES, MAX_NEW_BYTES, MAX_NOTE_BYTES,
    MAX_OPEN_PER_NOTE, MAX_OPEN_PER_VAULT, MAX_SUMMARY_CHARS, TextEdit,
};
pub use subscription::Subscription;

/// How many events a subscription queues before it lags.
pub const SUBSCRIPTION_QUEUE: usize = 1024;

/// What [`Vault::open`] needs.
#[non_exhaustive]
pub struct VaultConfig {
    /// The vault's files: what the user sees and Obsidian opens.
    pub files: Arc<dyn Storage>,
    /// Private state: path map, alias table, Yjs documents, index. Opaque; P1-01a defines
    /// it. On the web it shares one SQLite database with `files`; natively it lives in app
    /// data, keyed by `VaultId`, outside the vault.
    pub state: StateStore,
    /// The host.
    pub env: Arc<dyn Env>,
    /// Options.
    pub options: VaultOptions,
    /// The files' own store when they share the state's database: note writes then go in
    /// the same transaction as their records.
    colocated: Option<SqliteStorage>,
}

impl VaultConfig {
    /// A config with default options.
    #[must_use]
    pub fn new(files: Arc<dyn Storage>, state: StateStore, env: Arc<dyn Env>) -> Self {
        Self {
            files,
            state,
            env,
            options: VaultOptions::default(),
            colocated: None,
        }
    }

    /// Files and state in one SQLite database (the web, P0-S1): note writes and their
    /// records commit in one transaction, with no op-log row.
    #[must_use]
    #[cfg_attr(
        target_family = "wasm",
        allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
    )]
    pub fn from_sqlite(vault: SqliteVault, env: Arc<dyn Env>) -> Self {
        let colocated = vault.state.colocated_files();
        Self {
            files: Arc::new(vault.files),
            state: vault.state,
            env,
            options: VaultOptions::default(),
            colocated,
        }
    }

    /// Replaces the options.
    #[must_use]
    pub fn with_options(mut self, options: VaultOptions) -> Self {
        self.options = options;
        self
    }
}

/// An open vault. Cheap to clone; every clone is the same vault.
#[derive(Clone)]
pub struct Vault {
    inner: Arc<VaultInner>,
}

/// A subscriber's queue and the events it missed while full.
struct Subscriber {
    tx: async_channel::Sender<Event>,
    missed: u32,
}

#[derive(Default)]
struct Tasks {
    flush: bool,
    repair: bool,
}

/// The fetch of a note's pending remote updates, step 4 of an outside change. P4-08
/// installs the real one; tests install one that hands over another replica's updates.
pub(crate) trait RemoteFetch: MaybeSend + crate::env::MaybeSync {
    /// The note's updates this replica lacks, as received items.
    fn fetch(&self, id: FileId) -> BoxFuture<'static, Vec<replica::SyncItem>>;
}

pub(crate) struct VaultInner {
    pub(crate) config: VaultConfig,
    pub(crate) caps: StorageCaps,
    pub(crate) model: async_lock::Mutex<model::Model>,
    /// Never held across an `.await`.
    lifecycle: Mutex<VaultState>,
    /// Never held across an `.await`.
    subscribers: Mutex<Vec<Subscriber>>,
    /// Never held across an `.await`.
    tasks: Mutex<Tasks>,
    /// Set when the vault is dropped by a simulated crash: its queued tasks never run.
    killed: Arc<AtomicBool>,
    /// Closed when the first scan is done.
    ready: async_channel::Receiver<()>,
    ready_tx: Mutex<Option<async_channel::Sender<()>>>,
    fetch: Mutex<Option<Arc<dyn RemoteFetch>>>,
    /// The next document session's id: a counter from 1.
    pub(crate) next_session: AtomicU32,
    /// The index (P1-04a): in memory, built after the scan, kept in step by the
    /// after-change step.
    pub(crate) index: crate::index::Index,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A spawned task that stops at its next poll once the vault is killed.
struct Killable {
    task: BoxFuture<'static, ()>,
    killed: Arc<AtomicBool>,
}

impl Future for Killable {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.killed.load(Ordering::SeqCst) {
            return Poll::Ready(());
        }
        self.task.as_mut().poll(cx)
    }
}

impl Vault {
    /// The vault's `Env`: the agent loop's clock (feature `agent`, agent-loop.md).
    #[cfg(feature = "agent")]
    pub(crate) fn env_handle(&self) -> Arc<dyn Env> {
        Arc::clone(&self.inner.config.env)
    }
}

impl VaultInner {
    pub(crate) fn env(&self) -> &dyn Env {
        &*self.config.env
    }

    pub(crate) fn files(&self) -> &dyn Storage {
        &*self.config.files
    }

    /// Spawns a background task of this vault.
    pub(crate) fn spawn(&self, task: impl Future<Output = ()> + MaybeSend + 'static) {
        self.config.env.spawn(Box::pin(Killable {
            task: Box::pin(task),
            killed: Arc::clone(&self.killed),
        }));
    }

    /// Runs a flow as a spawned task and waits for its result. A dropped caller does not
    /// stop it.
    pub(crate) async fn run<T, F>(self: &Arc<Self>, flow: impl FnOnce(Arc<Self>) -> F) -> Result<T>
    where
        T: MaybeSend + 'static,
        F: Future<Output = Result<T>> + MaybeSend + 'static,
    {
        let (tx, rx) = async_channel::bounded(1);
        let task = flow(Arc::clone(self));
        self.spawn(async move {
            let out = task.await;
            let _ = tx.try_send(out);
        });
        rx.recv().await.unwrap_or(Err(Error::Cancelled))
    }

    /// Sends `event` to every subscription. A full queue counts a missed event, and the
    /// next event that fits is preceded by `Lagged`.
    pub(crate) fn emit(&self, event: &Event) {
        lock(&self.subscribers).retain_mut(|sub| {
            if sub.missed > 0 {
                match sub.tx.try_send(Event::Lagged { missed: sub.missed }) {
                    Ok(()) => sub.missed = 0,
                    Err(async_channel::TrySendError::Full(_)) => {
                        sub.missed = sub.missed.saturating_add(1);
                        return true;
                    }
                    Err(async_channel::TrySendError::Closed(_)) => return false,
                }
            }
            match sub.tx.try_send(event.clone()) {
                Ok(()) => true,
                Err(async_channel::TrySendError::Full(_)) => {
                    sub.missed = sub.missed.saturating_add(1);
                    true
                }
                Err(async_channel::TrySendError::Closed(_)) => false,
            }
        });
    }

    /// Whether a fetch of pending remote updates is installed (step 4).
    pub(crate) fn has_fetch(&self) -> bool {
        lock(&self.fetch).is_some()
    }

    pub(crate) fn fetcher(&self) -> Option<Arc<dyn RemoteFetch>> {
        lock(&self.fetch).clone()
    }

    pub(crate) fn warn(&self, error: &Error) {
        self.emit(&Event::Warning {
            error: CoreError::from(error),
        });
    }

    pub(crate) fn set_state(&self, state: VaultState) {
        *lock(&self.lifecycle) = state;
        self.emit(&Event::VaultState { state });
    }

    fn state(&self) -> VaultState {
        *lock(&self.lifecycle)
    }

    pub(crate) fn check_open(&self) -> Result<()> {
        match self.state() {
            VaultState::Closing | VaultState::Closed => Err(Error::Closed),
            _ => Ok(()),
        }
    }

    pub(crate) fn check_writable(&self, m: &model::Model) -> Result<()> {
        self.check_open()?;
        if self.config.options.read_only || m.read_only {
            return Err(Error::Denied {
                code: ErrorCode::ReadOnlyVault,
                target: crate::error::Target::None,
            });
        }
        Ok(())
    }

    /// Locks the model for a flow, once [`heal`] has put right what an earlier flow left.
    pub(crate) async fn lock_model(self: &Arc<Self>) -> async_lock::MutexGuard<'_, model::Model> {
        let mut m = self.model.lock().await;
        heal(self, &mut m).await;
        m
    }

    /// Arms the debounced flush when it is not armed. A flush that fails waits twice as
    /// long before the next try, up to [`FLUSH_BACKOFF_MAX`]; it stops once the vault is
    /// closing.
    pub(crate) fn arm_flush(self: &Arc<Self>) {
        {
            let mut tasks = lock(&self.tasks);
            if tasks.flush {
                return;
            }
            tasks.flush = true;
        }
        let weak = Arc::downgrade(self);
        let env = Arc::clone(&self.config.env);
        let debounce =
            core::time::Duration::from_millis(u64::from(self.config.options.write_debounce_ms));
        self.spawn(async move {
            let mut delay = debounce;
            loop {
                env.sleep(delay).await;
                let Some(cx) = weak.upgrade() else { return };
                let mut m = cx.lock_model().await;
                // Closing, or read-only since: the edits stay in state.
                if cx.check_writable(&m).is_err() {
                    lock(&cx.tasks).flush = false;
                    return;
                }
                delay = match flush::flush_all(&cx, &mut m).await {
                    Ok(()) => debounce,
                    Err(_) => (delay * 2).min(FLUSH_BACKOFF_MAX.max(debounce)),
                };
                if !flush::pending(&m) {
                    lock(&cx.tasks).flush = false;
                    return;
                }
            }
        });
    }

    /// Arms the repair task when it is not armed: a random 0 to 2 s wait, then the view
    /// again and what is still needed written.
    pub(crate) fn arm_repair(self: &Arc<Self>) {
        {
            let mut tasks = lock(&self.tasks);
            if tasks.repair {
                return;
            }
            tasks.repair = true;
        }
        let weak = Arc::downgrade(self);
        let env = Arc::clone(&self.config.env);
        let mut jitter = [0u8; 2];
        env.fill_random(&mut jitter);
        let wait = u64::from(u16::from_le_bytes(jitter)) % 2001;
        self.spawn(async move {
            env.sleep(core::time::Duration::from_millis(wait)).await;
            let Some(cx) = weak.upgrade() else { return };
            let mut m = cx.lock_model().await;
            lock(&cx.tasks).repair = false;
            if cx.check_open().is_err() {
                return;
            }
            if let Err(error) = after::write_repairs(&cx, &mut m).await {
                cx.warn(&error);
            }
        });
    }
}

/// The longest wait between two tries of a failing flush.
pub(crate) const FLUSH_BACKOFF_MAX: core::time::Duration = core::time::Duration::from_secs(60);

/// Puts memory back in step with private state before a flow goes on (the diff review's
/// MUSTs 1 and 3): documents a failed flow changed in memory and never committed are
/// loaded again from state, and op-log rows whose closing commit failed are recovered as
/// at open, so the file and its record agree again before anything reads them. A row
/// that cannot be recovered turns the vault read-only, with a warning; the next open
/// recovers it. Then the warnings raised under the lock are sent.
///
/// It runs when a flow takes the lock, and again where a flow goes on past an error it
/// only warns about: before an outside change is merged, a note written, the files made
/// to follow the view, and each scan batch.
pub(crate) async fn heal(cx: &Arc<VaultInner>, m: &mut model::Model) {
    m.reload_unstored().await;
    if !m.track.open_ops.is_empty() {
        let ops: Vec<(i64, persist::FileOp)> =
            core::mem::take(&mut m.track.open_ops).into_iter().collect();
        // A read-only vault leaves them for the next open.
        if !(cx.config.options.read_only || m.read_only) {
            let failed = recover_boxed(cx, m, ops).await;
            if !failed.is_empty() {
                m.read_only = true;
                m.track.warnings.extend(failed);
            }
        }
    }
    for warning in core::mem::take(&mut m.track.warnings) {
        cx.warn(&warning);
    }
}

/// The op-log recovery from [`heal`], boxed: the recovery merges files, and a merge heals
/// first.
fn recover_boxed<'a>(
    cx: &'a Arc<VaultInner>,
    m: &'a mut model::Model,
    ops: Vec<(i64, persist::FileOp)>,
) -> BoxFuture<'a, Vec<Error>> {
    Box::pin(oplog::recover_rows(cx, m, ops))
}

impl Vault {
    /// Loads the path map, recovers what a crash left, settles the view, and starts the
    /// scan. Returns once reads by id work; [`Vault::ready`] resolves after the scan.
    ///
    /// # Errors
    ///
    /// Natively, [`Error::Busy`] when another process has the vault open (P1-01b);
    /// [`Error::Corrupt`] when the stored vault document cannot be read.
    #[cfg_attr(
        target_family = "wasm",
        allow(
            clippy::arc_with_non_send_sync,
            reason = "on single-threaded Wasm a host backend may hold non-Send values"
        )
    )]
    pub async fn open(config: VaultConfig) -> Result<Vault> {
        open::open(config).await
    }

    /// What clients learn about the vault. Works in every state.
    #[must_use]
    pub fn info(&self) -> VaultInfo {
        let config = &self.inner.config;
        VaultInfo {
            vault_id: config.state.vault_id(),
            name: String::new(),
            state: self.state(),
            caps: self.inner.caps,
            read_only: config.options.read_only,
        }
    }

    /// Where the vault is in its lifecycle.
    #[must_use]
    pub fn state(&self) -> VaultState {
        self.inner.state()
    }

    /// Resolves when the first scan and the index build are done.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`] after [`Vault::close`].
    pub async fn ready(&self) -> Result<()> {
        let _ = self.inner.ready.recv().await;
        self.inner.check_open()
    }

    /// Flushes pending writes, ends sessions and subscriptions. Idempotent. After it, every
    /// method returns [`Error::Closed`].
    ///
    /// # Errors
    ///
    /// A note that could not be written: the vault closes all the same.
    pub async fn close(&self) -> Result<()> {
        if matches!(self.state(), VaultState::Closing | VaultState::Closed) {
            return Ok(());
        }
        // Closing first: every method and background task stops before the last flush.
        self.inner.set_state(VaultState::Closing);
        let flushed = self
            .inner
            .run(|cx| async move {
                let mut m = cx.lock_model().await;
                let flushed = flush::flush_all(&cx, &mut m).await;
                // Ends every document session: its forwarder stops and its events end.
                for (_, list) in m.listeners.drain() {
                    for tx in list {
                        tx.close();
                    }
                }
                flushed
            })
            .await;
        self.inner.set_state(VaultState::Closed);
        // Dropping the senders ends every subscription once its queue is drained.
        lock(&self.inner.subscribers).clear();
        flushed
    }

    /// One level of a folder. `None` lists the root.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`] for a folder the view does not hold.
    pub async fn list(&self, dir: Option<&VaultPath>) -> Result<DirListing> {
        self.inner.check_open()?;
        let m = self.inner.model.lock().await;
        ops::list(&m, dir)
    }

    /// The file with this id; a merged id answers for its keeper.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`] when the entry is not visible.
    pub async fn entry(&self, id: FileId) -> Result<FileEntry> {
        self.inner.check_open()?;
        let m = self.inner.model.lock().await;
        ops::entry(&m, m.resolve(id))
    }

    /// The id of the file at `path`, if the core tracks one. Compares keys when the
    /// local storage ignores case.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`].
    pub async fn id_for_path(&self, path: &VaultPath) -> Result<Option<FileId>> {
        self.inner.check_open()?;
        let m = self.inner.model.lock().await;
        Ok(m.vault.file_at(path, m.case))
    }

    /// A note's text. With outside writers, a change to the file is merged first.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`]; [`Error::Invalid`] (`notANote`) for an
    /// attachment; [`Error::Denied`] (`notEditable`) for a note held as bytes.
    pub async fn read_text(&self, id: FileId) -> Result<String> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { ops::read_text(&cx, id).await })
            .await
    }

    /// A file's bytes; a note's current text encoded as its file would be.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`]; a storage error.
    pub async fn read_bytes(&self, id: FileId) -> Result<Vec<u8>> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                ops::read_bytes(&cx, &mut m, id).await
            })
            .await
    }

    /// Up to `len` bytes of the file at `path`, from `offset`: shorter only at the end of
    /// the file, empty past it. For export in ranges. Notes with edits not yet written are
    /// written first, so the bytes are what the file will hold, not what it held a moment
    /// ago.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`] when there is no file at `path`;
    /// [`Error::Invalid`] for a folder; a storage error.
    pub async fn read_file_range(&self, path: VaultPath, offset: u64, len: u32) -> Result<Vec<u8>> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                {
                    let mut m = cx.lock_model().await;
                    if flush::pending(&m) {
                        flush::flush_all(&cx, &mut m).await?;
                    }
                }
                Ok(cx.files().read_range(&path, offset, u64::from(len)).await?)
            })
            .await
    }

    /// Many [`read_file_range`](Vault::read_file_range)s in one call (P5-09g): the reads are
    /// served in order while their `len`s add up to at most [`READ_FILES_MAX_BYTES`] and
    /// there are at most [`READ_FILES_MAX_COUNT`]; the batch has one result for each read
    /// served, and the caller asks again for the rest. The bound on the core's heap is the
    /// one of a single range. A read with a `len` over the byte cap fails alone, serves
    /// nothing and uses none of the allowance. A missing file, a folder, or a failing read
    /// fails its own entry only. Pending edits are written first, once.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`], or the flush's error. Everything else is per entry.
    pub async fn read_files(&self, reads: Vec<FileRead>) -> Result<FileBatch> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                {
                    let mut m = cx.lock_model().await;
                    if flush::pending(&m) {
                        flush::flush_all(&cx, &mut m).await?;
                    }
                }
                // Which reads are served, and which of those are over the cap.
                let mut served = 0;
                let mut budget = u64::from(READ_FILES_MAX_BYTES);
                let mut asks: Vec<(VaultPath, u64, u64)> = Vec::new();
                let mut too_big = Vec::new();
                for read in reads.iter().take(READ_FILES_MAX_COUNT) {
                    let len = u64::from(read.len);
                    if len > u64::from(READ_FILES_MAX_BYTES) {
                        too_big.push(served);
                    } else if len > budget {
                        break;
                    } else {
                        budget -= len;
                        asks.push((read.path.clone(), read.offset, len));
                    }
                    served += 1;
                }
                let (bytes, results) = cx.files().read_ranges(&asks).await;
                let mut results = results.into_iter();
                let mut batch = FileBatch {
                    results: Vec::with_capacity(served),
                    bytes,
                };
                for (i, read) in reads.iter().take(served).enumerate() {
                    let outcome = if too_big.contains(&i) {
                        Err(Error::Invalid {
                            code: ErrorCode::BadMessage,
                            target: Target::Path(read.path.clone()),
                        })
                    } else {
                        results.next().unwrap_or(Ok(0)).map_err(Error::from)
                    };
                    batch.results.push(match outcome {
                        Ok(len) => FileReadResult { len, error: None },
                        Err(e) => FileReadResult {
                            len: 0,
                            error: Some(CoreError::from(e)),
                        },
                    });
                }
                Ok(batch)
            })
            .await
    }

    /// Creates a note. `\r\n` and a BOM in `text` are kept in the file, as for imported
    /// bytes.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::AlreadyExists`] when a sibling has the name;
    /// [`Error::Invalid`] (`nameCollision`) when a sibling has its key, (`notANote`) for a
    /// path that is not `.md`.
    pub async fn create_note(&self, path: VaultPath, text: String) -> Result<FileEntry> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                ops::create_note(&cx, &mut m, path, text, ops::Via::user()).await
            })
            .await
    }

    /// Writes a file. Onto a note, the new text is merged in as an outside change with
    /// origin `Local` (E23), once a change made to the note's file outside the app and not
    /// merged yet is merged. `modified`, the file time an import would keep, is accepted
    /// and not applied yet: the file gets the time of the write.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::AlreadyExists`] when the path is taken and `overwrite`
    /// is false; [`Error::Denied`] (`notEditable`) onto a note held as bytes.
    pub async fn write_file(
        &self,
        path: VaultPath,
        bytes: Vec<u8>,
        overwrite: bool,
        modified: Option<Timestamp>,
    ) -> Result<FileEntry> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = scan::merge_before_write(&cx, &path).await?;
                ops::write_file(&cx, &mut m, path, bytes, overwrite, modified).await
            })
            .await
    }

    /// Moves a file. With `update_links`, the links in other notes that named it, and the
    /// note's own links that read differently from its new folder, are rewritten so that
    /// each still names the same file (P1-08a, link-resolution.md "Rewriting links"), in
    /// the same commit as the move.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; the collision errors of [`Vault::create_note`]; with
    /// `update_links`, [`Error::Busy`] (retryable) while a note's document has not arrived.
    pub async fn rename(
        &self,
        id: FileId,
        to: VaultPath,
        options: RenameOptions,
    ) -> Result<FileEntry> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                ops::rename(&cx, &mut m, id, to, options.update_links, ops::Via::user()).await
            })
            .await
    }

    /// Deletes a file: into `.trash/` or for good. A dirty note is written first.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`]; [`Error::Busy`] (retryable) when the
    /// note's document has not arrived yet.
    pub async fn delete(&self, id: FileId, mode: DeleteMode) -> Result<()> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                ops::delete(&cx, &mut m, id, mode).await
            })
            .await
    }

    /// Creates a folder.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; the collision errors of [`Vault::create_note`].
    pub async fn create_folder(&self, path: VaultPath) -> Result<()> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                ops::create_folder(&cx, &mut m, path).await
            })
            .await
    }

    /// Moves a folder and everything under it, as one operation. `update_links` rewrites
    /// links as [`Vault::rename`] does, for every file under the folder.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Invalid`] for a move into itself; the collision errors
    /// of [`Vault::create_note`]; [`Error::Busy`] as for [`Vault::rename`].
    pub async fn rename_folder(
        &self,
        from: VaultPath,
        to: VaultPath,
        options: RenameOptions,
    ) -> Result<()> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                ops::rename_folder(&cx, &mut m, from, to, options.update_links).await
            })
            .await
    }

    /// Deletes a folder and everything under it, as one operation.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`]; as [`Vault::delete`].
    pub async fn delete_folder(&self, path: VaultPath, mode: DeleteMode) -> Result<()> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                ops::delete_folder(&cx, &mut m, path, mode).await
            })
            .await
    }

    /// Opens a document session on a note: the note's whole state, and a session whose
    /// [`DocSession::events`] carry every later change the session's own editor did not
    /// make. With outside writers, a change to the file is merged first.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`]; [`Error::Invalid`] (`notANote`) for an
    /// attachment; [`Error::Denied`] (`notEditable`) for a note held as bytes.
    pub async fn open_doc(&self, id: FileId) -> Result<(DocSession, DocSnapshot)> {
        doc::open(self, id).await
    }

    /// Proposes an edit of a note for the user to review (docs/design/agent-tools.md): the
    /// change is made on a copy of the note's Yjs document and stored as a proposal. The
    /// note is not changed until [`Vault::accept_edit`]; the one change this call may make
    /// to it is the merge of an outside change to its file, as any read makes. Agent tools
    /// call it, with the tool call's idempotency key: a key that comes again with the same
    /// arguments returns the proposal it made.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`], `notANote` and `notEditable` as for
    /// [`Vault::read_text`]; [`Error::Denied`] with `outOfReach` for a note under a hidden
    /// path, `tooManyProposals` past the caps, `readOnlyVault`; [`Error::Invalid`] with
    /// `editNotFound`, `editAmbiguous`, `editOverlap` (the edits' indexes in the target),
    /// `editNoChange`, `editTooLarge`, `keyReused`.
    pub async fn propose_edit(
        &self,
        id: FileId,
        request: EditRequest,
        key: Option<String>,
    ) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                propose::propose(&cx, id, request, propose::CallKey::plain(key)).await
            })
            .await
    }

    /// A note's path and text, for an agent tool: the checks of the tool boundary (reach,
    /// text not bytes) and the merge of an outside change first, as a read makes.
    #[cfg(feature = "agent")]
    pub(crate) async fn read_in_reach(&self, id: FileId) -> Result<(VaultPath, String)> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { propose::read_in_reach(&cx, id).await })
            .await
    }

    /// The tool layer's `propose_edit`: the key comes with the hash of the tool's own
    /// arguments, for tools that derive their edits from the note as it is now.
    #[cfg(feature = "agent")]
    pub(crate) async fn propose_edit_for_call(
        &self,
        id: FileId,
        request: EditRequest,
        key: propose::CallKey,
    ) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { propose::propose(&cx, id, request, Some(key)).await })
            .await
    }

    /// The proposal a tool call's key made before, found by the hash of the tool's own
    /// arguments; `keyReused` when the key was made with other arguments.
    #[cfg(feature = "agent")]
    pub(crate) async fn replayed_proposal(
        &self,
        key: String,
        args: [u8; 32],
    ) -> Result<Option<crate::api::ProposedEdit>> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { propose::replay(&cx, &key, args).await })
            .await
    }

    /// Proposes a new note for the user to review (docs/design/agent-tools.md, "Create and
    /// move"). Nothing is created until [`Vault::accept_edit`]; accepting makes the note
    /// through the vault's own path, in one transaction with the proposal's new state. A key
    /// that comes again with the same arguments returns the proposal it made.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Denied`] with `outOfReach` for a hidden path,
    /// `tooManyProposals`, `readOnlyVault`; [`Error::Invalid`] with `notANote` for a path
    /// that is not `.md`, `editTooLarge`, `keyReused`; [`Error::AlreadyExists`] or `nameCollision`
    /// when the path is taken now.
    pub async fn propose_create(
        &self,
        path: VaultPath,
        text: String,
        summary: Option<String>,
        key: Option<String>,
    ) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                propose::propose_create(&cx, path, text, summary, propose::CallKey::plain(key))
                    .await
            })
            .await
    }

    /// The tool layer's `propose_create`, with the hash of the tool's own arguments.
    #[cfg(feature = "agent")]
    pub(crate) async fn propose_create_for_call(
        &self,
        path: VaultPath,
        text: String,
        summary: Option<String>,
        key: propose::CallKey,
    ) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                propose::propose_create(&cx, path, text, summary, Some(key)).await
            })
            .await
    }

    /// Proposes moving a note for the user to review. The note stays until
    /// [`Vault::accept_edit`]; accepting moves it as [`Vault::rename`] does, links to it
    /// rewritten, in one transaction with the proposal's new state.
    ///
    /// # Errors
    ///
    /// As [`Vault::propose_create`], and [`Error::NotFound`] for a note that is not there,
    /// `editNoChange` when it already is at `to`.
    pub async fn propose_move(
        &self,
        id: FileId,
        to: VaultPath,
        summary: Option<String>,
        key: Option<String>,
    ) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                propose::propose_move(&cx, id, to, summary, propose::CallKey::plain(key)).await
            })
            .await
    }

    /// The tool layer's `propose_move`, with the hash of the tool's own arguments.
    #[cfg(feature = "agent")]
    pub(crate) async fn propose_move_for_call(
        &self,
        id: FileId,
        to: VaultPath,
        summary: Option<String>,
        key: propose::CallKey,
    ) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                propose::propose_move(&cx, id, to, summary, Some(key)).await
            })
            .await
    }

    /// One proposed edit, with its stale hunks worked out against the note as it is.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`] (`proposal`).
    pub async fn proposal(&self, id: crate::api::ProposalId) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { propose::get(&cx, id).await })
            .await
    }

    /// Every proposed edit kept, or one note's, oldest first.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`].
    pub async fn proposals(&self, file: Option<FileId>) -> Result<Vec<crate::api::ProposedEdit>> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { propose::list(&cx, file).await })
            .await
    }

    /// Accepts every open hunk of a proposal: merges them into the note as it is now, with
    /// origin [`Origin::Agent`](crate::api::Origin::Agent). All or nothing: when the note changed where a hunk
    /// applies, nothing is written. Accepting a closed proposal returns it as it is.
    /// [`Vault::accept_edit_hunks`] accepts only some of the hunks.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`] (`proposal`, or `file` when the note is
    /// gone); [`Error::Conflict`] (`proposalStale`, the stale hunks' indexes in the
    /// target); [`Error::Denied`] (`readOnlyVault`, `notEditable`, `outOfReach`).
    pub async fn accept_edit(
        &self,
        id: crate::api::ProposalId,
    ) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { propose::accept(&cx, id, None).await })
            .await
    }

    /// Accepts only the hunks in `hunks` (their `index`es) of a proposal, on the same flow as
    /// [`Vault::accept_edit`] (docs/design/agent-tools.md, "Accept part, for P3-09"): the
    /// note gets the base text with the hunks accepted before and these applied, merged with
    /// what the user typed since; only these hunks are marked accepted, and the proposal
    /// closes when no hunk is left open. All or nothing: one stale hunk refuses the call.
    /// Hunks already closed are skipped, so an empty list changes nothing.
    ///
    /// # Errors
    ///
    /// As [`Vault::accept_edit`], and [`Error::Invalid`] (`badMessage`) for an index the
    /// proposal has no hunk for.
    pub async fn accept_edit_hunks(
        &self,
        id: crate::api::ProposalId,
        hunks: Vec<u32>,
    ) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { propose::accept(&cx, id, Some(hunks)).await })
            .await
    }

    /// Rejects every open hunk of a proposal and closes it. The note is not touched.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::NotFound`] (`proposal`); [`Error::Denied`]
    /// (`readOnlyVault`).
    pub async fn reject_edit(
        &self,
        id: crate::api::ProposalId,
    ) -> Result<crate::api::ProposedEdit> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { propose::reject(&cx, id).await })
            .await
    }

    /// A new stream of vault events. Ends (`None`) once the vault closes.
    #[must_use]
    pub fn subscribe(&self) -> Subscription {
        let (tx, rx) = async_channel::bounded(SUBSCRIPTION_QUEUE);
        if self.state() != VaultState::Closed {
            lock(&self.inner.subscribers).push(Subscriber { tx, missed: 0 });
        }
        Subscription::new(rx)
    }

    /// The vault's file storage, for requests that see untracked files too (`listFiles`).
    ///
    /// # Errors
    ///
    /// [`Error::Closed`].
    pub(crate) fn files(&self) -> Result<&dyn Storage> {
        self.inner.check_open()?;
        Ok(self.inner.files())
    }
}

/// Seams for later rows (P1-05a's sessions, P4-08's sync, P2-04's watcher). Crate-internal
/// until their row needs more.
#[allow(dead_code, reason = "seams other rows call; the tests call each")]
impl Vault {
    /// Applies an editor's update to a note (P1-05a's `DocSession::apply_update`).
    pub(crate) async fn apply_local_update(&self, id: FileId, update: Vec<u8>) -> Result<()> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                ops::apply_local_update(&cx, &mut m, id, &update, None).await
            })
            .await
    }

    /// Listens to a note's committed updates and reloads (P1-05a).
    pub(crate) async fn listen(&self, id: FileId) -> async_channel::Receiver<model::NoteSignal> {
        let (tx, rx) = async_channel::unbounded();
        self.inner
            .model
            .lock()
            .await
            .listeners
            .entry(id)
            .or_default()
            .push(tx);
        rx
    }

    /// Looks at one path now (P2-04's watcher, P1-15a's rescan on focus).
    pub(crate) async fn check_path(&self, path: VaultPath) -> Result<()> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { scan::check_path(&cx, &path).await })
            .await
    }

    /// Scans the whole vault again.
    pub(crate) async fn rescan(&self) -> Result<()> {
        self.inner.check_open()?;
        self.inner
            .run(|cx| async move { scan::scan(&cx).await })
            .await
    }

    /// Restores a trashed or deleted entry at its last name (crate-internal: core-api.md
    /// has no restore method yet).
    pub(crate) async fn restore(&self, id: FileId) -> Result<FileEntry> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                ops::restore(&cx, &mut m, id).await
            })
            .await
    }

    /// The vault's index. Its rows are complete once [`Vault::ready`] has resolved.
    pub(crate) fn index(&self) -> &crate::index::Index {
        &self.inner.index
    }

    /// Runs an index query the way P1-04b's queries run: waits for `Ready` (the first
    /// build), then runs `f` on the index's connection through `Env::spawn_blocking`.
    pub(crate) async fn query_index<T: MaybeSend + 'static>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T> + MaybeSend + 'static,
    ) -> Result<T> {
        self.ready().await?;
        let index = self.inner.index.clone();
        crate::env::blocking(self.inner.env(), move || index.read(f)).await?
    }

    /// The vault's index, for tests outside the crate (feature `test-util`).
    #[cfg(feature = "test-util")]
    #[must_use]
    pub fn test_index(&self) -> crate::index::Index {
        self.inner.index.clone()
    }

    pub(crate) fn inner(&self) -> &Arc<VaultInner> {
        &self.inner
    }

    pub(crate) fn from_inner(inner: Arc<VaultInner>) -> Self {
        Self { inner }
    }

    /// Stops every task of this vault for good: a simulated crash (tests).
    #[cfg(test)]
    pub(crate) fn kill(&self) {
        self.inner.killed.store(true, Ordering::SeqCst);
    }
}

// The P0-03b check that UniFFI's needs hold: natively, `Vault` and its kin are
// `Send + Sync` and every public future is `Send`.
#[cfg(all(test, not(target_family = "wasm")))]
mod send_tests {
    use super::*;

    fn assert_send<T: Send>(_: &T) {}
    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn handles_are_send_and_sync() {
        assert_send_sync::<Vault>();
        assert_send_sync::<VaultConfig>();
        assert_send_sync::<DocSession>();
        assert_send_sync::<DocEventStream>();
        assert_send_sync::<Subscription>();
        assert_send_sync::<StateStore>();
        assert_send_sync::<Error>();
    }

    #[test]
    fn every_public_future_is_send() {
        #[allow(clippy::needless_pass_by_value, reason = "only type-checked")]
        fn check(
            config: VaultConfig,
            v: &Vault,
            s: DocSession,
            sub: &Subscription,
            p: &VaultPath,
            id: FileId,
            lineage: crate::api::LineageId,
        ) {
            let options = RenameOptions::default();
            assert_send(&Vault::open(config));
            assert_send(&v.ready());
            assert_send(&v.close());
            assert_send(&v.list(Some(p)));
            assert_send(&v.entry(id));
            assert_send(&v.id_for_path(p));
            assert_send(&v.read_text(id));
            assert_send(&v.read_bytes(id));
            assert_send(&v.create_note(p.clone(), String::new()));
            assert_send(&v.write_file(p.clone(), Vec::new(), false, None));
            assert_send(&v.rename(id, p.clone(), options));
            assert_send(&v.delete(id, DeleteMode::Trash));
            assert_send(&v.create_folder(p.clone()));
            assert_send(&v.rename_folder(p.clone(), p.clone(), options));
            assert_send(&v.delete_folder(p.clone(), DeleteMode::Permanent));
            assert_send(&v.open_doc(id));
            let proposal = crate::api::ProposalId::parse("0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44");
            if let Ok(proposal) = proposal {
                assert_send(&v.propose_edit(id, EditRequest::default(), None));
                assert_send(&v.proposal(proposal));
                assert_send(&v.proposals(Some(id)));
                assert_send(&v.accept_edit(proposal));
                assert_send(&v.accept_edit_hunks(proposal, Vec::new()));
                assert_send(&v.reject_edit(proposal));
            }
            assert_send(&sub.next());
            assert_send(&s.events().next());
            assert_send(&s.apply_update(lineage, Vec::new()));
            assert_send(&s.close());
            assert_send(&crate::env::blocking(&*v.inner.config.env, || 1));
        }
        let _ = check;
    }
}

#[cfg(test)]
#[cfg_attr(
    target_family = "wasm",
    allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
)]
mod skeleton_tests {
    use super::*;
    use crate::api::{ErrorCode, ErrorKind, StorageCaps};
    use crate::env::BoxFuture;
    use crate::env::ManualEnv;
    use crate::storage::{DirEntry, FileStat, StorageError, StorageErrorKind, WriteCondition};

    /// A storage that has nothing and can do nothing; enough for the skeleton.
    struct NoStorage;

    fn refuse<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T, StorageError>> {
        Box::pin(async { Err(StorageErrorKind::Unsupported.into()) })
    }

    impl Storage for NoStorage {
        fn caps(&self) -> StorageCaps {
            StorageCaps::default()
        }
        fn stat<'a>(
            &'a self,
            _: &'a VaultPath,
        ) -> BoxFuture<'a, Result<Option<FileStat>, StorageError>> {
            Box::pin(async { Ok(None) })
        }
        fn read<'a>(&'a self, _: &'a VaultPath) -> BoxFuture<'a, Result<Vec<u8>, StorageError>> {
            Box::pin(async { Err(StorageErrorKind::NotFound.into()) })
        }
        fn write<'a>(
            &'a self,
            _: &'a VaultPath,
            _: Vec<u8>,
            _: WriteCondition,
        ) -> BoxFuture<'a, Result<FileStat, StorageError>> {
            refuse()
        }
        fn rename<'a>(
            &'a self,
            _: &'a VaultPath,
            _: &'a VaultPath,
            _: bool,
        ) -> BoxFuture<'a, Result<(), StorageError>> {
            refuse()
        }
        fn remove_file<'a>(&'a self, _: &'a VaultPath) -> BoxFuture<'a, Result<(), StorageError>> {
            refuse()
        }
        fn remove_dir<'a>(
            &'a self,
            _: &'a VaultPath,
            _: bool,
        ) -> BoxFuture<'a, Result<(), StorageError>> {
            refuse()
        }
        fn create_dir_all<'a>(
            &'a self,
            _: &'a VaultPath,
        ) -> BoxFuture<'a, Result<(), StorageError>> {
            refuse()
        }
        fn list<'a>(
            &'a self,
            _: Option<&'a VaultPath>,
            _: bool,
        ) -> BoxFuture<'a, Result<Vec<DirEntry>, StorageError>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn close(&self) -> BoxFuture<'_, Result<(), StorageError>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[test]
    fn read_range_defaults_to_a_slice() {
        struct Fixed;
        impl Storage for Fixed {
            fn caps(&self) -> StorageCaps {
                StorageCaps::default()
            }
            fn stat<'a>(
                &'a self,
                _: &'a VaultPath,
            ) -> BoxFuture<'a, Result<Option<FileStat>, StorageError>> {
                refuse()
            }
            fn read<'a>(
                &'a self,
                _: &'a VaultPath,
            ) -> BoxFuture<'a, Result<Vec<u8>, StorageError>> {
                Box::pin(async { Ok(b"0123456789".to_vec()) })
            }
            fn write<'a>(
                &'a self,
                _: &'a VaultPath,
                _: Vec<u8>,
                _: WriteCondition,
            ) -> BoxFuture<'a, Result<FileStat, StorageError>> {
                refuse()
            }
            fn rename<'a>(
                &'a self,
                _: &'a VaultPath,
                _: &'a VaultPath,
                _: bool,
            ) -> BoxFuture<'a, Result<(), StorageError>> {
                refuse()
            }
            fn remove_file<'a>(
                &'a self,
                _: &'a VaultPath,
            ) -> BoxFuture<'a, Result<(), StorageError>> {
                refuse()
            }
            fn remove_dir<'a>(
                &'a self,
                _: &'a VaultPath,
                _: bool,
            ) -> BoxFuture<'a, Result<(), StorageError>> {
                refuse()
            }
            fn create_dir_all<'a>(
                &'a self,
                _: &'a VaultPath,
            ) -> BoxFuture<'a, Result<(), StorageError>> {
                refuse()
            }
            fn list<'a>(
                &'a self,
                _: Option<&'a VaultPath>,
                _: bool,
            ) -> BoxFuture<'a, Result<Vec<DirEntry>, StorageError>> {
                refuse()
            }
            fn close(&self) -> BoxFuture<'_, Result<(), StorageError>> {
                refuse()
            }
        }
        let env = ManualEnv::new(0);
        let path = VaultPath::new("f").unwrap();
        let read = |offset, len| env.run_until(Fixed.read_range(&path, offset, len), 1);
        assert_eq!(read(2, 3).unwrap().unwrap(), b"234");
        assert_eq!(read(8, 5).unwrap().unwrap(), b"89");
        assert_eq!(read(20, 5).unwrap().unwrap(), b"");
        assert_eq!(read(0, u64::MAX).unwrap().unwrap(), b"0123456789");
        assert!(Fixed.watch().is_none());
    }

    fn open(env: &Arc<ManualEnv>) -> Vault {
        let state = StateStore::memory(env.clone()).unwrap();
        let config =
            VaultConfig::new(Arc::new(NoStorage), state, env.clone()).with_options(VaultOptions {
                read_only: true,
                write_debounce_ms: 10,
            });
        env.run_until(Vault::open(config), 1000).unwrap().unwrap()
    }

    #[test]
    fn lifecycle_and_info() {
        let env = Arc::new(ManualEnv::new(3));
        let vault = open(&env);
        assert!(env.run_until(vault.ready(), 1000).unwrap().is_ok());
        let info = vault.info();
        assert_eq!(info.state, VaultState::Ready);
        assert!(info.read_only);
        assert!(!info.caps.persistent);
        assert_eq!(vault.clone().info().vault_id, info.vault_id);

        assert!(env.run_until(vault.ready(), 1000).unwrap().is_ok());
        let listing = env.run_until(vault.list(None), 10).unwrap().unwrap();
        assert_eq!(listing, DirListing::default());
        let Some(Err(err)) = env.run_until(vault.open_doc(FileId::generate(&*env)), 1000) else {
            panic!("an unknown note cannot be opened");
        };
        assert_eq!(err.kind(), ErrorKind::NotFound);
        assert_eq!(err.code(), ErrorCode::File);

        let sub = vault.subscribe();
        env.run_until(vault.close(), 1000).unwrap().unwrap();
        env.run_until(vault.close(), 1000).unwrap().unwrap();
        assert_eq!(vault.state(), VaultState::Closed);
        for state in [VaultState::Closing, VaultState::Closed] {
            assert_eq!(
                env.run_until(sub.next(), 1).unwrap(),
                Some(Event::VaultState { state })
            );
        }
        assert_eq!(env.run_until(sub.next(), 1).unwrap(), None);
        assert!(matches!(
            env.run_until(vault.read_text(FileId::generate(&*env)), 1)
                .unwrap(),
            Err(Error::Closed)
        ));
        assert_eq!(env.run_until(vault.subscribe().next(), 1).unwrap(), None);
    }
}
