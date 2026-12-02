//! Where a vault's files and private state live. A sketch: P1-01a owns the full design
//! (`docs/design/storage.md`) and P1-01b builds it.

use core::fmt;
use std::sync::Arc;

use crate::api::{Timestamp, VaultId, VaultPath};
use crate::env::{BoxFuture, BoxStream, Env, MaybeSend, MaybeSync};
use crate::error::BoxError;

pub use crate::api::StorageCaps;

/// A vault's files: what the user sees and Obsidian opens. Object-safe; the core holds it
/// as `Arc<dyn Storage>`. Every backend stores file bytes unchanged.
///
/// The shape follows `docs/design/storage.md` (P1-01a). `create_writer`, `batch` and
/// `open_file`, with their types, are added by P1-01b.
pub trait Storage: MaybeSend + MaybeSync + 'static {
    /// What the backend can do. Fixed for the life of the handle.
    fn caps(&self) -> StorageCaps;

    /// `Ok(None)` when nothing is at `path`, also when a parent is a file. Follows no
    /// symlink.
    fn stat<'a>(
        &'a self,
        path: &'a VaultPath,
    ) -> BoxFuture<'a, Result<Option<FileStat>, StorageError>>;

    /// The whole file, exactly the bytes last written.
    fn read<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<Vec<u8>, StorageError>>;

    /// Replaces the file, or creates it, atomically. The parent folder must exist.
    fn write<'a>(
        &'a self,
        path: &'a VaultPath,
        data: Vec<u8>,
        when: WriteCondition,
    ) -> BoxFuture<'a, Result<FileStat, StorageError>>;

    /// Moves a file, or a folder with everything under it. The target's parent must exist.
    fn rename<'a>(
        &'a self,
        from: &'a VaultPath,
        to: &'a VaultPath,
        overwrite: bool,
    ) -> BoxFuture<'a, Result<(), StorageError>>;

    /// Removes a file.
    fn remove_file<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<(), StorageError>>;

    /// Removes a folder. `recursive: false` fails with `NotEmpty` unless it is empty.
    fn remove_dir<'a>(
        &'a self,
        path: &'a VaultPath,
        recursive: bool,
    ) -> BoxFuture<'a, Result<(), StorageError>>;

    /// Creates the folder and any missing parents. Succeeds if it already exists.
    fn create_dir_all<'a>(&'a self, path: &'a VaultPath)
    -> BoxFuture<'a, Result<(), StorageError>>;

    /// Entries under `dir` (`None` is the root), one level or all levels. No order.
    fn list<'a>(
        &'a self,
        dir: Option<&'a VaultPath>,
        recursive: bool,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>, StorageError>>;

    /// Flushes, stops watching, releases locks and handles. Idempotent. Every later call
    /// fails with `Closed`.
    fn close(&self) -> BoxFuture<'_, Result<(), StorageError>>;

    /// Up to `len` bytes from `offset`; shorter only at the end, empty past it. Default:
    /// [`read`](Storage::read), then slice.
    fn read_range<'a>(
        &'a self,
        path: &'a VaultPath,
        offset: u64,
        len: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, StorageError>> {
        Box::pin(async move {
            let mut data = self.read(path).await?;
            let start = usize::try_from(offset).map_or(data.len(), |o| o.min(data.len()));
            let end = usize::try_from(len)
                .map_or(data.len(), |l| start.saturating_add(l).min(data.len()));
            data.truncate(end);
            data.drain(..start);
            Ok(data)
        })
    }

    /// Changes made by anyone. Default: `None`, and `caps().watch` is false; the core
    /// rescans.
    fn watch(&self) -> Option<BoxStream<'static, StorageEvent>> {
        None
    }
}

/// What a path holds. Crosses W, T and U inside [`ListedFile`](crate::api::ListedFile).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum EntryKind {
    /// A file.
    File,
    /// A folder.
    Dir,
    /// A symlink, a device, a socket. Never followed.
    Other,
}

/// What storage knows about an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStat {
    /// File, folder or other.
    pub kind: EntryKind,
    /// Size in bytes; 0 for folders.
    pub size: u64,
    /// Last modified.
    pub modified: Timestamp,
    /// Equal means unchanged; unequal means it may have changed. `None` when the backend
    /// cannot give one.
    pub version: Option<Version>,
    /// Stays the same through a rename by anyone (inode, file index). May change when a
    /// file is replaced. `None` when the backend cannot give one.
    pub identity: Option<FileIdentity>,
}

/// Opaque bytes, compared for equality only, stable across restarts. Backends choose the
/// length.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version(pub Box<[u8]>);

/// Opaque bytes, compared for equality only, stable across restarts. Backends choose the
/// length.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileIdentity(pub Box<[u8]>);

/// When a [`Storage::write`] may go ahead.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteCondition {
    /// Write whatever is there, or create.
    Any,
    /// `AlreadyExists` if anything is at the path.
    CreateNew,
    /// Write only if the file still matches: `version` when both sides have one, else
    /// `size` and `modified`. A missing file or a mismatch fails with `Conflict`.
    Unchanged(FileStat),
}

/// One entry of [`Storage::list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// The entry's path, as stored.
    pub path: VaultPath,
    /// What storage knows about it, including its kind.
    pub stat: FileStat,
}

/// A change made by someone other than the core. A hint: the core re-stats before acting.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StorageEvent {
    /// Created or modified.
    Changed {
        /// The entry.
        path: VaultPath,
    },
    /// Removed.
    Removed {
        /// The entry.
        path: VaultPath,
    },
    /// Moved. Only when the backend knows both ends for certain.
    Renamed {
        /// The old path.
        from: VaultPath,
        /// The new path.
        to: VaultPath,
    },
    /// Events were lost or cannot be trusted. Rescan everything.
    Rescan,
}

/// A storage failure. Its own type so that rencfs can implement [`Storage`] without
/// depending on Robsidian; the core maps it into [`Error`](crate::Error). `Display` holds
/// the kind only; a `source` may hold a path.
#[derive(Debug, thiserror::Error)]
#[error("storage: {kind}")]
pub struct StorageError {
    /// What went wrong.
    pub kind: StorageErrorKind,
    /// The backend's own error. Not safe in an error report.
    #[source]
    pub source: Option<BoxError>,
}

impl StorageError {
    /// An error of `kind` with no source.
    #[must_use]
    pub fn new(kind: StorageErrorKind) -> Self {
        Self { kind, source: None }
    }

    /// An error of `kind` caused by `source`.
    #[must_use]
    pub fn with_source(kind: StorageErrorKind, source: impl Into<BoxError>) -> Self {
        Self {
            kind,
            source: Some(source.into()),
        }
    }

    /// `Locked`, `Busy` and `Io` may succeed on a later try.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        matches!(
            self.kind,
            StorageErrorKind::Locked | StorageErrorKind::Busy | StorageErrorKind::Io
        )
    }
}

impl From<StorageErrorKind> for StorageError {
    fn from(kind: StorageErrorKind) -> Self {
        Self::new(kind)
    }
}

/// The kinds of [`StorageError`]. Each maps to one core error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum StorageErrorKind {
    /// Nothing at the path.
    #[error("not found")]
    NotFound,
    /// Something is already at the path.
    #[error("already exists")]
    AlreadyExists,
    /// A [`WriteCondition`] failed.
    #[error("conflict")]
    Conflict,
    /// A parent in the path is a file.
    #[error("not a directory")]
    NotADirectory,
    /// The path is a folder.
    #[error("is a directory")]
    IsADirectory,
    /// The folder is not empty.
    #[error("not empty")]
    NotEmpty,
    /// The backend cannot store this path.
    #[error("invalid path")]
    InvalidPath,
    /// A name or the path is longer than the backend allows.
    #[error("name too long")]
    NameTooLong,
    /// The OS refused this file.
    #[error("permission denied")]
    PermissionDenied,
    /// A grant was revoked (Storage Access Framework tree, File System Access handle).
    #[error("permission lost")]
    PermissionLost,
    /// The store or file system is read-only.
    #[error("read-only")]
    ReadOnly,
    /// The browser's quota for the origin is used up.
    #[error("quota exceeded")]
    QuotaExceeded,
    /// The disk is full.
    #[error("no space")]
    NoSpace,
    /// Another program holds this file.
    #[error("locked")]
    Locked,
    /// Another process or tab holds the whole store.
    #[error("busy")]
    Busy,
    /// The capability is off, or the platform lacks the API.
    #[error("unsupported")]
    Unsupported,
    /// After [`Storage::close`].
    #[error("closed")]
    Closed,
    /// The backend's own data is damaged, or a ciphertext failed to verify.
    #[error("corrupt")]
    Corrupt,
    /// Anything else.
    #[error("i/o error")]
    Io,
}

/// A vault's private state: path map, alias table, Yjs documents, index, later the agent
/// log. Opaque: a host builds one and hands it over; only the core looks inside.
///
/// A placeholder until P1-01b makes it SQLite. Today it holds only the vault's
/// [`VaultId`], which the real store keeps in its `meta` table.
#[derive(Clone)]
pub struct StateStore {
    inner: Arc<StateStoreInner>,
}

struct StateStoreInner {
    vault_id: VaultId,
}

impl StateStore {
    /// State held in memory, for tests and a scratch vault. Mints a new [`VaultId`].
    #[must_use]
    pub fn memory(env: &dyn Env) -> Self {
        Self {
            inner: Arc::new(StateStoreInner {
                vault_id: VaultId::generate(env),
            }),
        }
    }

    /// The vault this state belongs to.
    pub(crate) fn vault_id(&self) -> VaultId {
        self.inner.vault_id
    }
}

impl fmt::Debug for StateStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StateStore").finish_non_exhaustive()
    }
}
