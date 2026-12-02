//! The vault handle.
//!
//! One [`Vault`] per open vault: cheap to clone, `Send + Sync` natively, every method an
//! `async fn` taking `&self`. Reads and writes go by [`FileId`]; paths are used to create,
//! rename and look up.
//!
//! In this skeleton (P0-03b) the lifecycle, `info` and subscriptions work; every method
//! whose logic belongs to a later row returns [`Error::Unsupported`] with
//! [`ErrorCode::Capability`], or [`Error::Closed`] once the vault is closed.

mod doc;
mod subscription;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::api::{
    DeleteMode, DirListing, DocSnapshot, Event, FileEntry, FileId, RenameOptions, Timestamp,
    VaultInfo, VaultOptions, VaultPath, VaultState,
};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::storage::{StateStore, Storage};

pub use doc::{DocEventStream, DocSession};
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

struct VaultInner {
    config: VaultConfig,
    /// Never held across an `.await`.
    state: Mutex<VaultState>,
    /// Never held across an `.await`.
    subscribers: Mutex<Vec<async_channel::Sender<Event>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[allow(
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    reason = "the signatures are the API; later rows fill in the bodies"
)]
impl Vault {
    /// Loads the path map and starts the scan. Returns once reads by id work.
    ///
    /// The skeleton has no scan: the vault is `ready` at once.
    ///
    /// # Errors
    ///
    /// Natively, [`Error::Busy`] when another process has the vault open (P1-01b).
    #[cfg_attr(
        target_family = "wasm",
        allow(
            clippy::arc_with_non_send_sync,
            reason = "on single-threaded Wasm a host backend may hold non-Send values"
        )
    )]
    pub async fn open(config: VaultConfig) -> Result<Vault> {
        Ok(Vault {
            inner: Arc::new(VaultInner {
                config,
                state: Mutex::new(VaultState::Ready),
                subscribers: Mutex::new(Vec::new()),
            }),
        })
    }

    /// What clients learn about the vault. Works in every state.
    #[must_use]
    pub fn info(&self) -> VaultInfo {
        let config = &self.inner.config;
        VaultInfo {
            vault_id: config.state.vault_id(),
            name: String::new(),
            state: self.state(),
            caps: config.files.caps(),
            read_only: config.options.read_only,
        }
    }

    /// Where the vault is in its lifecycle.
    #[must_use]
    pub fn state(&self) -> VaultState {
        *lock(&self.inner.state)
    }

    /// Resolves when the first scan and index build are done.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`] after [`Vault::close`].
    pub async fn ready(&self) -> Result<()> {
        self.check_open()
    }

    /// Flushes pending writes, ends sessions and subscriptions. Idempotent. After it, every
    /// method returns [`Error::Closed`].
    ///
    /// # Errors
    ///
    /// None in the skeleton. Later rows report a write that could not be flushed.
    pub async fn close(&self) -> Result<()> {
        {
            let mut state = lock(&self.inner.state);
            if *state == VaultState::Closed {
                return Ok(());
            }
            *state = VaultState::Closed;
        }
        self.emit(&Event::VaultState {
            state: VaultState::Closed,
        });
        // Dropping the senders ends every subscription once its queue is drained.
        lock(&self.inner.subscribers).clear();
        Ok(())
    }

    /// One level of a folder. `None` lists the root.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-02b.
    pub async fn list(&self, _dir: Option<&VaultPath>) -> Result<DirListing> {
        self.not_yet()
    }

    /// The file with this id.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-02b.
    pub async fn entry(&self, _id: FileId) -> Result<FileEntry> {
        self.not_yet()
    }

    /// The id of the file at `path`, if the core tracks one.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-02b.
    pub async fn id_for_path(&self, _path: &VaultPath) -> Result<Option<FileId>> {
        self.not_yet()
    }

    /// A note's text: its document's when one is loaded, the stored file's otherwise.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-02b.
    pub async fn read_text(&self, _id: FileId) -> Result<String> {
        self.not_yet()
    }

    /// A file's bytes.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-02b.
    pub async fn read_bytes(&self, _id: FileId) -> Result<Vec<u8>> {
        self.not_yet()
    }

    /// Creates a note.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-02b.
    pub async fn create_note(&self, _path: VaultPath, _text: String) -> Result<FileEntry> {
        self.not_yet()
    }

    /// Writes a file. Onto a note whose document is loaded, the new text is diffed in.
    /// `modified` is the file time to keep (imports); `None` means now.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-02b.
    pub async fn write_file(
        &self,
        _path: VaultPath,
        _bytes: Vec<u8>,
        _overwrite: bool,
        _modified: Option<Timestamp>,
    ) -> Result<FileEntry> {
        self.not_yet()
    }

    /// Moves a file, rewriting links to it when asked (P1-08a).
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-08a.
    pub async fn rename(
        &self,
        _id: FileId,
        _to: VaultPath,
        _options: RenameOptions,
    ) -> Result<FileEntry> {
        self.not_yet()
    }

    /// Deletes a file.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-08b.
    pub async fn delete(&self, _id: FileId, _mode: DeleteMode) -> Result<()> {
        self.not_yet()
    }

    /// Creates a folder.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-08a.
    pub async fn create_folder(&self, _path: VaultPath) -> Result<()> {
        self.not_yet()
    }

    /// Moves a folder and everything under it, as one operation.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-08a.
    pub async fn rename_folder(
        &self,
        _from: VaultPath,
        _to: VaultPath,
        _options: RenameOptions,
    ) -> Result<()> {
        self.not_yet()
    }

    /// Deletes a folder and everything under it, as one operation.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-08b.
    pub async fn delete_folder(&self, _path: VaultPath, _mode: DeleteMode) -> Result<()> {
        self.not_yet()
    }

    /// Opens a document session on a note.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`]; [`Error::Unsupported`] until P1-05a.
    pub async fn open_doc(&self, _id: FileId) -> Result<(DocSession, DocSnapshot)> {
        self.not_yet()
    }

    /// A new stream of vault events. Ends (`None`) once the vault closes.
    #[must_use]
    pub fn subscribe(&self) -> Subscription {
        let (tx, rx) = async_channel::bounded(SUBSCRIPTION_QUEUE);
        if self.state() != VaultState::Closed {
            lock(&self.inner.subscribers).push(tx);
        }
        Subscription::new(rx)
    }

    fn check_open(&self) -> Result<()> {
        match self.state() {
            VaultState::Closing | VaultState::Closed => Err(Error::Closed),
            _ => Ok(()),
        }
    }

    fn not_yet<T>(&self) -> Result<T> {
        self.check_open()?;
        Err(Error::not_yet())
    }

    /// Sends `event` to every subscription. Lag accounting is a later row's.
    fn emit(&self, event: &Event) {
        lock(&self.inner.subscribers).retain(|tx| match tx.try_send(event.clone()) {
            Ok(()) | Err(async_channel::TrySendError::Full(_)) => true,
            Err(async_channel::TrySendError::Closed(_)) => false,
        });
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
mod tests {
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
        env.run_until(Vault::open(config), 1).unwrap().unwrap()
    }

    #[test]
    fn lifecycle_and_info() {
        let env = Arc::new(ManualEnv::new(3));
        let vault = open(&env);
        let info = vault.info();
        assert_eq!(info.state, VaultState::Ready);
        assert!(info.read_only);
        assert!(!info.caps.persistent);
        assert_eq!(vault.clone().info().vault_id, info.vault_id);

        assert!(env.run_until(vault.ready(), 1).unwrap().is_ok());
        let err = env.run_until(vault.list(None), 1).unwrap().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported);
        assert_eq!(err.code(), ErrorCode::Capability);

        let sub = vault.subscribe();
        env.run_until(vault.close(), 1).unwrap().unwrap();
        env.run_until(vault.close(), 1).unwrap().unwrap();
        assert_eq!(vault.state(), VaultState::Closed);
        assert_eq!(
            env.run_until(sub.next(), 1).unwrap(),
            Some(Event::VaultState {
                state: VaultState::Closed
            })
        );
        assert_eq!(env.run_until(sub.next(), 1).unwrap(), None);
        assert!(matches!(
            env.run_until(vault.read_text(FileId::generate(&*env)), 1)
                .unwrap(),
            Err(Error::Closed)
        ));
        assert_eq!(env.run_until(vault.subscribe().next(), 1).unwrap(), None);
    }
}
