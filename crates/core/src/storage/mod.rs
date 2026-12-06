//! Where a vault's files and private state live (`docs/design/storage.md`).
//!
//! | Item | What it is |
//! |---|---|
//! | [`Storage`] | The file trait every backend implements: path-addressed, whole-file, atomic writes |
//! | [`MemoryStorage`] | A tree in memory: every core test that is not about a real backend |
//! | [`SqliteStorage`] | A file table in SQLite: the browser backend, also built natively |
//! | [`StateStore`] | A vault's private state, one SQLite database |
//! | [`SqliteVault`] | Files and state in one database (the web, and tests) |
//! | `conformance` | The suite every backend passes (feature `test-util`) |

// Single-threaded Wasm: `Arc<dyn Env>` and the OPFS pool are not `Send` there.
#![cfg_attr(
    target_family = "wasm",
    allow(
        clippy::arc_with_non_send_sync,
        reason = "single-threaded Wasm, where MaybeSend is empty"
    )
)]

use crate::api::{Timestamp, VaultPath};
use crate::env::{BoxFuture, BoxStream, MaybeSend, MaybeSync};
use crate::error::BoxError;

pub use crate::api::StorageCaps;

mod memory;
mod sqlite;

#[cfg(any(test, feature = "test-util"))]
pub mod conformance;
#[cfg(any(test, feature = "test-util"))]
mod fault;

#[cfg(any(test, feature = "test-util"))]
pub use fault::CrashPoint;

#[cfg(any(test, feature = "test-util"))]
pub use crate::sqlite_conn::{StatementLog, StatementRuns};
pub use memory::{MemoryOptions, MemoryStorage};
#[cfg(any(test, feature = "test-util"))]
pub use memory::{OpKind, OpRecord};
pub use sqlite::{SqliteStorage, SqliteVault, StateStore};

/// A vault's files: what the user sees and Obsidian opens. Object-safe; the core holds it
/// as `Arc<dyn Storage>`. Every backend stores file bytes and names unchanged.
///
/// Ten methods are required; [`read_range`](Storage::read_range),
/// [`create_writer`](Storage::create_writer), [`batch`](Storage::batch),
/// [`watch`](Storage::watch) and [`open_file`](Storage::open_file) have defaults. The rules
/// each method follows are the Semantics table of `docs/design/storage.md`, and the
/// conformance suite checks them.
pub trait Storage: MaybeSend + MaybeSync + 'static {
    /// What the backend can do. Fixed for the life of the handle.
    fn caps(&self) -> StorageCaps;

    /// `Ok(None)` when nothing is at `path`, also when a parent is a file. Follows no
    /// symlink.
    fn stat<'a>(
        &'a self,
        path: &'a VaultPath,
    ) -> BoxFuture<'a, Result<Option<FileStat>, StorageError>>;

    /// The whole file, exactly the bytes last written. `NotFound` if missing,
    /// `IsADirectory` on a folder. The core checks `stat.size` first and uses
    /// [`read_range`](Storage::read_range) for large files.
    fn read<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<Vec<u8>, StorageError>>;

    /// Replaces the file, or creates it, atomically. The parent folder must exist:
    /// `NotFound` if it is missing, `NotADirectory` if a parent is a file, `IsADirectory`
    /// if the path is a folder. The returned `version` differs from every earlier one for
    /// this path.
    fn write<'a>(
        &'a self,
        path: &'a VaultPath,
        data: Vec<u8>,
        when: WriteCondition,
    ) -> BoxFuture<'a, Result<FileStat, StorageError>>;

    /// Moves a file, or a folder with everything under it. The target's parent must exist.
    /// File onto file replaces it when `overwrite`, else `AlreadyExists`; anything onto a
    /// folder, and a folder onto a file, is `AlreadyExists`; a folder into its own subtree
    /// is `InvalidPath`; `from == to` is a no-op.
    fn rename<'a>(
        &'a self,
        from: &'a VaultPath,
        to: &'a VaultPath,
        overwrite: bool,
    ) -> BoxFuture<'a, Result<(), StorageError>>;

    /// Removes a file. `NotFound`, `IsADirectory`.
    fn remove_file<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<(), StorageError>>;

    /// Removes a folder. `recursive: false` fails with `NotEmpty` unless it is empty.
    /// `NotFound`, `NotADirectory`.
    fn remove_dir<'a>(
        &'a self,
        path: &'a VaultPath,
        recursive: bool,
    ) -> BoxFuture<'a, Result<(), StorageError>>;

    /// Creates the folder and any missing parents. Succeeds if it already exists;
    /// `NotADirectory` if a file is in the way.
    fn create_dir_all<'a>(&'a self, path: &'a VaultPath)
    -> BoxFuture<'a, Result<(), StorageError>>;

    /// Entries under `dir` (`None` is the root), one level or all levels, dot-files
    /// included, in no order. `path` is the stored spelling.
    fn list<'a>(
        &'a self,
        dir: Option<&'a VaultPath>,
        recursive: bool,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>, StorageError>>;

    /// Flushes, stops watching, releases locks and handles. Idempotent. Every later call
    /// fails with `Closed`.
    fn close(&self) -> BoxFuture<'_, Result<(), StorageError>>;

    // ---- With default implementations ----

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

    /// [`read_range`](Storage::read_range) for each of `reads`, in order: the bytes of the
    /// ones that succeeded, one after another in one buffer, and for each read how many
    /// bytes it took from it, or why it failed (a missing file fails only its own entry).
    /// Default: one `read_range` after another. A backend that pays a hop for each read (the
    /// browser's database sits behind a worker's queue) answers them all in one (P5-09g).
    #[allow(
        clippy::type_complexity,
        reason = "one buffer and one result for each read"
    )]
    fn read_ranges<'a>(
        &'a self,
        reads: &'a [(VaultPath, u64, u64)],
    ) -> BoxFuture<'a, (Vec<u8>, Vec<Result<u32, StorageError>>)> {
        Box::pin(async move {
            let mut bytes = Vec::new();
            let mut results = Vec::with_capacity(reads.len());
            for (path, offset, len) in reads {
                results.push(match self.read_range(path, *offset, *len).await {
                    Ok(data) => {
                        bytes.extend_from_slice(&data);
                        Ok(u32::try_from(data.len()).unwrap_or(u32::MAX))
                    }
                    Err(e) => Err(e),
                });
            }
            (bytes, results)
        })
    }

    /// A staged write for large files: chunks go out of sight and
    /// [`commit`](FileWriter::commit) checks `when` and publishes them atomically. Nothing
    /// is visible at the path or in `list` before the commit. Dropping the writer discards
    /// it. `modified` is the file time to set (imports); `None` means now.
    ///
    /// Default: buffers in memory and calls [`write`](Storage::write) on commit, which
    /// cannot set `modified`. A backend's own writer borrows nothing from the storage;
    /// the default one borrows it, hence the `'a` on the box.
    fn create_writer<'a>(
        &'a self,
        path: &'a VaultPath,
        when: WriteCondition,
        modified: Option<Timestamp>,
    ) -> BoxFuture<'a, Result<Box<dyn FileWriter + 'a>, StorageError>> {
        let _ = modified;
        Box::pin(async move {
            let writer: Box<dyn FileWriter + 'a> = Box::new(BufferedWriter {
                storage: self,
                path,
                when,
                data: Vec::new(),
            });
            Ok(writer)
        })
    }

    /// Applies `ops` in order. All or nothing when `caps().atomic_batch`; otherwise it
    /// stops at the first failure and the ops before it stay. Default: one call per op,
    /// not atomic, and `BatchOp::Write`'s `modified` is not applied.
    fn batch(&self, ops: Vec<BatchOp>) -> BoxFuture<'_, Result<Vec<BatchResult>, BatchError>> {
        Box::pin(async move {
            let mut results = Vec::with_capacity(ops.len());
            for (index, op) in ops.into_iter().enumerate() {
                let result = match op {
                    BatchOp::Write {
                        path, data, when, ..
                    } => self
                        .write(&path, data, when)
                        .await
                        .map(BatchResult::Written),
                    BatchOp::Rename {
                        from,
                        to,
                        overwrite,
                    } => self
                        .rename(&from, &to, overwrite)
                        .await
                        .map(|()| BatchResult::Done),
                    BatchOp::RemoveFile { path } => {
                        self.remove_file(&path).await.map(|()| BatchResult::Done)
                    }
                    BatchOp::RemoveDir { path, recursive } => self
                        .remove_dir(&path, recursive)
                        .await
                        .map(|()| BatchResult::Done),
                    BatchOp::CreateDirAll { path } => {
                        self.create_dir_all(&path).await.map(|()| BatchResult::Done)
                    }
                };
                match result {
                    Ok(done) => results.push(done),
                    Err(error) => {
                        return Err(BatchError {
                            index,
                            applied: true,
                            error,
                        });
                    }
                }
            }
            Ok(results)
        })
    }

    /// Changes made by anyone. Each call gets its own stream. Events are hints: the core
    /// re-stats before acting. Default: `None`, and `caps().watch` is false; the core
    /// rescans.
    fn watch(&self) -> Option<BoxStream<'static, StorageEvent>> {
        None
    }

    /// Random access to one file. Not atomic: a crash can leave any mix of old and new
    /// blocks. Default: `Unsupported`, and `caps().random_access` is false.
    fn open_file<'a>(
        &'a self,
        path: &'a VaultPath,
        mode: OpenMode,
    ) -> BoxFuture<'a, Result<Box<dyn FileHandle>, StorageError>> {
        let _ = (path, mode);
        Box::pin(async { Err(StorageError::new(StorageErrorKind::Unsupported)) })
    }
}

/// The default [`Storage::create_writer`]: bytes in memory, one `write` at commit.
struct BufferedWriter<'a, S: ?Sized> {
    storage: &'a S,
    path: &'a VaultPath,
    when: WriteCondition,
    data: Vec<u8>,
}

impl<S: Storage + ?Sized> FileWriter for BufferedWriter<'_, S> {
    fn write<'b>(&'b mut self, chunk: &'b [u8]) -> BoxFuture<'b, Result<(), StorageError>> {
        self.data.extend_from_slice(chunk);
        Box::pin(async { Ok(()) })
    }

    fn commit<'s>(self: Box<Self>) -> BoxFuture<'s, Result<FileStat, StorageError>>
    where
        Self: 's,
    {
        Box::pin(async move {
            let Self {
                storage,
                path,
                when,
                data,
            } = *self;
            storage.write(path, data, when).await
        })
    }
}

/// A staged write from [`Storage::create_writer`].
pub trait FileWriter: MaybeSend {
    /// Appends a chunk, out of sight.
    fn write<'b>(&'b mut self, chunk: &'b [u8]) -> BoxFuture<'b, Result<(), StorageError>>;

    /// Checks the condition and publishes the file atomically.
    fn commit<'s>(self: Box<Self>) -> BoxFuture<'s, Result<FileStat, StorageError>>
    where
        Self: 's;
}

/// Random access to one file, from [`Storage::open_file`]. Not atomic: a crash can leave
/// any mix of old and new blocks. rencfs's own format makes its writes safe on top of it.
pub trait FileHandle: MaybeSend {
    /// Up to `len` bytes from `offset`; shorter only at the end.
    fn read_at(&mut self, offset: u64, len: u64) -> BoxFuture<'_, Result<Vec<u8>, StorageError>>;
    /// Writes `data` at `offset`, growing the file with zeros if needed.
    fn write_at<'a>(
        &'a mut self,
        offset: u64,
        data: &'a [u8],
    ) -> BoxFuture<'a, Result<(), StorageError>>;
    /// Cuts or grows (with zeros) the file to `len` bytes.
    fn set_len(&mut self, len: u64) -> BoxFuture<'_, Result<(), StorageError>>;
    /// Afterwards, what was written survives a process kill (if `caps().durable`).
    fn sync(&mut self) -> BoxFuture<'_, Result<(), StorageError>>;
    /// Releases the handle and returns the file's stat.
    fn close(self: Box<Self>) -> BoxFuture<'static, Result<FileStat, StorageError>>;
}

/// How [`Storage::open_file`] opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the three independent flags of an open(2) mode"
)]
pub struct OpenMode {
    /// Writes are allowed.
    pub write: bool,
    /// Create the file when missing (needs `write`).
    pub create: bool,
    /// Cut the file to zero bytes at open (needs `write`).
    pub truncate: bool,
}

/// One operation of [`Storage::batch`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BatchOp {
    /// As [`Storage::write`]. `modified`: the file time to set, for imports; `None`
    /// means now.
    Write {
        /// The file.
        path: VaultPath,
        /// Its new bytes.
        data: Vec<u8>,
        /// When the write may go ahead.
        when: WriteCondition,
        /// The file time to set.
        modified: Option<Timestamp>,
    },
    /// As [`Storage::rename`].
    Rename {
        /// From.
        from: VaultPath,
        /// To.
        to: VaultPath,
        /// Replace a file at `to`.
        overwrite: bool,
    },
    /// As [`Storage::remove_file`].
    RemoveFile {
        /// The file.
        path: VaultPath,
    },
    /// As [`Storage::remove_dir`].
    RemoveDir {
        /// The folder.
        path: VaultPath,
        /// Remove what is in it too.
        recursive: bool,
    },
    /// As [`Storage::create_dir_all`].
    CreateDirAll {
        /// The folder.
        path: VaultPath,
    },
}

/// The result of one [`BatchOp`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BatchResult {
    /// A write, with the file's new stat.
    Written(FileStat),
    /// Any other operation.
    Done,
}

/// Why a [`Storage::batch`] stopped.
#[derive(Debug, thiserror::Error)]
#[error("storage batch failed at operation {index}: {error}")]
pub struct BatchError {
    /// The operation that failed.
    pub index: usize,
    /// Whether the operations before `index` stay applied: `false` on an `atomic_batch`
    /// backend, where nothing was applied.
    pub applied: bool,
    /// Why it failed.
    #[source]
    pub error: StorageError,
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

impl WriteCondition {
    /// Checks the condition against what is at the path now (`None`: nothing). A folder
    /// at the path is the caller's to refuse first.
    ///
    /// # Errors
    ///
    /// `AlreadyExists` for [`CreateNew`](Self::CreateNew) when something is there;
    /// `Conflict` for [`Unchanged`](Self::Unchanged) when nothing is there or it differs.
    pub fn check(&self, current: Option<&FileStat>) -> Result<(), StorageError> {
        let refused = match self {
            Self::Any => None,
            Self::CreateNew => current.is_some().then_some(StorageErrorKind::AlreadyExists),
            Self::Unchanged(expected) => (!current.is_some_and(|now| expected.unchanged(now)))
                .then_some(StorageErrorKind::Conflict),
        };
        refused.map_or(Ok(()), |kind| Err(kind.into()))
    }
}

impl FileStat {
    /// Whether `now` is the file this stat was taken of, unchanged: `version` when both
    /// have one, else kind, `size` and `modified`.
    #[must_use]
    pub fn unchanged(&self, now: &FileStat) -> bool {
        if self.kind != now.kind {
            return false;
        }
        match (&self.version, &now.version) {
            (Some(a), Some(b)) => a == b,
            _ => self.size == now.size && self.modified == now.modified,
        }
    }
}

/// `NameTooLong` when a segment or the whole path is over the backend's limits.
pub(crate) fn check_lengths(path: &VaultPath, caps: &StorageCaps) -> Result<(), StorageError> {
    let too_long = |bytes: usize, max: u32| u32::try_from(bytes).map_or(true, |b| b > max);
    if too_long(path.as_str().len(), caps.max_path_bytes)
        || path
            .as_str()
            .split('/')
            .any(|seg| too_long(seg.len(), caps.max_name_bytes))
    {
        return Err(StorageErrorKind::NameTooLong.into());
    }
    Ok(())
}

/// `true` when `inner` is `outer` or lies under it, compared as given.
pub(crate) fn is_within(inner: &str, outer: &str) -> bool {
    inner == outer
        || (inner.len() > outer.len()
            && inner.starts_with(outer)
            && inner.as_bytes()[outer.len()] == b'/')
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
