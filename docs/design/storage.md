# Storage: the file trait, the state store and the backends

Row: P1-01a ([#18](https://github.com/radumarias/robsidian/issues/18)). Status: draft for
review.

This note fixes how `robsidian-core` reads and writes a vault's files and its private
state, on every platform. It owns the `Storage` trait that `docs/design/core-api.md`
sketched, the `StateStore` that the revised core API note hands to it, the memory,
browser and native backends, the conformance suite, and the shape that rencfs adopts for
its own storage abstraction (rencfs issue #111, row E-07a). P1-01b builds the trait, the
memory backend and the browser backend from it. P2-04 builds the native backend. L-01
puts rencfs on it.

Inputs: the core API note (P0-03a, with the changes from its review: `StateStore`,
`StorageSpec::Browser { vault_id }`, `Env::spawn_blocking`, folder operations, app data
keyed by `VaultId`, no JS handle across the worker boundary) and the P0-S1 finding
(SQLite in OPFS with the `sahpool` VFS, one leader worker chosen by Web Locks).

## Decisions in one list

1. A vault has two stores. **Files** is a `Storage`: the `.md` files, attachments and
   folders the user sees and Obsidian opens. **State** is a `StateStore`: one SQLite
   database with the path map, note ids, Yjs documents and the index. Neither is inside
   the other on any platform except the browser, where both live in one database file.
2. `Storage` is an object-safe trait of path-addressed whole-file operations: `stat`,
   `read`, `read_range`, `write` (atomic replace, with a condition), a staged writer for
   large files, `rename` (files and whole folders), `remove_file`, `remove_dir`,
   `create_dir_all`, `list` (one level or recursive), `batch`, `watch` and `close`.
   Random-access file handles are an optional capability that only rencfs needs.
3. Every write replaces a file atomically: a reader, and a reader after a crash, sees the
   old bytes or the new bytes, never a mix. Bytes are stored exactly as given; no backend
   touches line endings, a BOM or encoding.
4. `FileStat` carries an opaque `version` that changes on every content change, and an
   opaque `identity` that survives a rename. Conditional writes compare `version`, so a
   same-size edit within one mtime tick is still caught. The scan uses `identity` to see
   a file moved outside the app.
5. Capability flags say what a backend can do: atomic rename and batch, durability,
   watching, other writers, case and Unicode sensitivity, random access, persistence,
   encryption at rest, and name and path length limits. The core reads them; it never
   asks a backend's type.
6. `StorageError` is a small struct of a closed `kind` and an optional source. It does
   not depend on Robsidian, its `Display` never holds a path, and it maps onto the core's
   `Error` by one table.
7. The browser backend is **a file table in the vault's SQLite database in OPFS**, not
   raw OPFS files. Note text and attachments are byte-exact BLOBs in chunk rows, folders
   are rows, and a note write commits in the same transaction as its state and index
   rows. Export to a real folder or a zip goes out through the worker protocol as
   `ReadBytes`, and import comes in as `WriteFile`.
8. One worker per vault per origin owns the database, chosen by a Web Lock named for the
   protocol version and the `VaultId`. Other tabs relay worker-protocol messages to it.
   Storage never sees a second tab, so the browser backend has no outside writers and no
   watch.
9. The native backend (P2-04) is `std::fs` on the vault folder through
   `Env::spawn_blocking`, atomic writes by temp file and rename, watching through
   `notify`. State is a SQLite file in app data keyed by `VaultId`, outside the vault.
10. One conformance suite, written only against the trait, runs natively on every
    backend and in a dedicated worker in Chromium, Firefox and WebKit through
    `wasm-bindgen-test`. A seeded differential test compares each backend with the memory
    backend set to the same capabilities.
11. rencfs defines the same trait in its own crate with no Robsidian dependency
    ([Proposed shape for E-07a](#proposed-shape-for-e-07a)). rencfs both consumes it (for
    its ciphertext) and implements it (as the plaintext view of a locked vault), so a
    locked vault is `EncryptedStorage` stacked on any Robsidian backend.

## Rows this note serves

| Row | What it takes from here |
|---|---|
| P0-03b | The trait, `StorageCaps`, `StorageError`, `FileStat`, `StateStore` as stubs; the changes to the core API sketch in [Changes to the core API sketch](#changes-to-the-core-api-sketch) |
| P1-01b | The trait, `MemoryStorage`, `SqliteStorage` and the browser opening sequence, the conformance suite |
| P1-02a/b | `version` and `identity`, the write-ordering rule and the colocated transaction, `WriteCondition` |
| P1-04a | The index lives in the `StateStore` database and commits with the note on the web |
| P1-08a/b | Folder rename and delete are one storage call |
| P1-15a | Crash safety in the browser: one transaction per note write, kill tests |
| P1-15b | Export and import through `ReadBytes` and `WriteFile`; byte-exact content |
| P1-16b | The budgets in [Budgets](#budgets) |
| P2-04 | The native backend sketch, watching, the case probe |
| A-05 | The capability flags an Android Storage Access Framework backend sets |
| E-07a/b/c | The shared shape, the mapping of rencfs's file operations, the suite |
| L-01 | `EncryptedStorage` over any backend |

## Two stores: files and state

```rust
pub struct VaultConfig {
    /// The vault's files: what the user sees and Obsidian opens.
    pub files: Arc<dyn Storage>,
    /// The vault's private state: path map, ids, Yjs documents, index. Opaque.
    pub state: StateStore,
    pub env: Arc<dyn Env>,
    pub options: VaultOptions,
}
```

| Platform | `files` | `state` |
|---|---|---|
| Web | `SqliteStorage` on the vault database in OPFS | The same database |
| Desktop | `FsStorage` on the vault folder (P2-04) | `<app data>/vaults/<vault-id>/state.sqlite3` |
| Android | SAF backend (A-05) | App data, as on desktop |
| Tests | `MemoryStorage`, or `SqliteStorage` on an in-memory database | An in-memory database |
| Locked vault (L-01) | `EncryptedStorage` over one of the above | Inside the encrypted store; L-01 decides how |

State is SQLite on every platform because `rusqlite` is always built (it is not behind
the `index` feature) and because on the web a note write and its index rows must commit
together. Two `Storage` objects cannot express one transaction; one database can.

### `StateStore`

`StateStore` is a concrete, opaque type of the core. A host builds one and hands it over;
only the core looks inside.

```rust
pub struct StateStore { /* Arc: connection, how blocking work runs, store id */ }

impl StateStore {
    /// SQLite in memory. Tests, and a scratch vault.
    pub fn memory(env: Arc<dyn Env>) -> Result<StateStore>;
    /// A SQLite file. Natively in app data, keyed by VaultId.
    #[cfg(not(target_family = "wasm"))]
    pub async fn open_file(path: PathBuf, env: Arc<dyn Env>) -> Result<StateStore>;
}

// Inside the core only:
impl StateStore {
    pub(crate) fn id(&self) -> StoreId;
    /// Runs `f` in one write transaction. Natively on Env::spawn_blocking, on Wasm inline.
    pub(crate) async fn write<R: MaybeSend + 'static>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<R> + Send + 'static,
    ) -> Result<R>;
    pub(crate) async fn read<R: MaybeSend + 'static>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<R> + Send + 'static,
    ) -> Result<R>;
}
```

- Natively the connection sits behind a `std::sync::Mutex` that is only taken inside the
  blocking closure, never across an `.await`. Journal mode WAL, `synchronous = FULL`.
- On Wasm the closure runs inline on the worker thread (`Env::spawn_blocking` is inline
  there). Journal mode `delete`, `synchronous = FULL`; WAL is not available on sahpool.
- The schema of the path map, the documents and the index belongs to P1-02a and P1-04a.
  This note owns only the file tables ([Schema](#schema)) and the `meta` table with the
  schema version (`PRAGMA user_version`) and the version counter.
- The lock that stops a second process opening the same vault natively is an exclusive
  lock on the state file (taken at `open_file`, giving `Busy`). On the web it is the Web
  Lock.

### One transaction on the web, ordered writes elsewhere

When `files` is a `SqliteStorage` on the same database as `state`, the core writes a
note, its document state and its index rows in one transaction:

```rust
// Robsidian-only hook on the trait; not part of the shared shape. Default: None.
fn as_sqlite(&self) -> Option<&SqliteStorage> { None }

// In the core:
if let Some(files) = config.files.as_sqlite().filter(|f| f.store_id() == state.id()) {
    let files = files.clone();                                  // an Arc inside
    state.write(move |tx| {
        let stat = files.write_in(tx, &path, &bytes, when)?;   // file rows
        docs::save(tx, note_id, &doc_state)?;                   // P1-02b
        index::update(tx, note_id, &metadata)?;                 // P1-04a
        Ok(stat)
    }).await
}
```

Otherwise (native, Android, locked vaults, and the memory backend in tests) there is no
shared transaction, and the core orders the writes. This path exists anyway and is the
one tested most, so the colocated path is an optimisation of it, not a second design:

1. Commit to state: the document state, and an intent record `{ note_id, path,
   new_hash }`.
2. Write the file through `Storage::write`. Keep the returned `FileStat`.
3. Commit to state: the recorded `{ hash, version, identity }` of the file, the index
   rows, and drop the intent.

On open, the scan compares each file with the record. The same hash or version as
recorded means it is in step. A pending intent whose file still has the old content means
the crash came between steps 1 and 2, and the core writes the file again from the
document. Anything else is an outside change and is diffed in (P1-02a). P1-02a and
P1-15a fix the exact records; storage supplies the atomic write, the `FileStat` it
returns and nothing more. Storage never hashes content; the core does.

## The `Storage` trait

Async model as in the core API note: object-safe, `BoxFuture`, `MaybeSend + MaybeSync`.

```rust
pub trait Storage: MaybeSend + MaybeSync + 'static {
    /// Fixed for the life of the handle.
    fn caps(&self) -> StorageCaps;

    /// `Ok(None)` when nothing is at `path`. Follows no symlink.
    fn stat<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<Option<FileStat>, StorageError>>;

    /// The whole file.
    fn read<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<Vec<u8>, StorageError>>;

    /// Up to `len` bytes from `offset`. Shorter only at the end of the file; empty past it.
    fn read_range<'a>(&'a self, path: &'a VaultPath, offset: u64, len: u64)
        -> BoxFuture<'a, Result<Vec<u8>, StorageError>>;

    /// Replaces the file, or creates it, atomically. The parent folder must exist.
    fn write<'a>(&'a self, path: &'a VaultPath, data: Vec<u8>, when: WriteCondition)
        -> BoxFuture<'a, Result<FileStat, StorageError>>;

    /// A staged write for large files: chunks are appended out of sight and published
    /// atomically by `commit`. Dropping the writer without `commit` discards it.
    fn create_writer<'a>(&'a self, path: &'a VaultPath, when: WriteCondition)
        -> BoxFuture<'a, Result<Box<dyn FileWriter>, StorageError>>;

    /// Moves a file, or a folder with everything under it. The target's parent must exist.
    fn rename<'a>(&'a self, from: &'a VaultPath, to: &'a VaultPath, overwrite: bool)
        -> BoxFuture<'a, Result<(), StorageError>>;

    fn remove_file<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<(), StorageError>>;

    /// `recursive: false` fails with `NotEmpty` unless the folder is empty.
    fn remove_dir<'a>(&'a self, path: &'a VaultPath, recursive: bool)
        -> BoxFuture<'a, Result<(), StorageError>>;

    /// Creates the folder and any missing parents. Succeeds if it already exists.
    fn create_dir_all<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<(), StorageError>>;

    /// Entries under `dir` (`None` is the root), one level or all levels. No order.
    fn list<'a>(&'a self, dir: Option<&'a VaultPath>, recursive: bool)
        -> BoxFuture<'a, Result<Vec<DirEntry>, StorageError>>;

    /// Applies `ops` in order. All or nothing when `caps().atomic_batch`; otherwise it
    /// stops at the first failure and reports its index.
    fn batch<'a>(&'a self, ops: Vec<BatchOp>)
        -> BoxFuture<'a, Result<Vec<BatchResult>, BatchError>> { /* default: in order */ }

    /// Changes made by anyone. `None` when `caps().watch` is false.
    fn watch(&self) -> Option<BoxStream<'static, StorageEvent>>;

    /// Random access. `Unsupported` unless `caps().random_access`. rencfs uses it;
    /// the Robsidian core does not.
    fn open_file<'a>(&'a self, path: &'a VaultPath, mode: OpenMode)
        -> BoxFuture<'a, Result<Box<dyn FileHandle>, StorageError>> { /* Unsupported */ }

    /// Flushes, stops watching, releases locks and handles. Idempotent. Every later
    /// call fails with `Closed`.
    fn close(&self) -> BoxFuture<'_, Result<(), StorageError>>;

    /// Robsidian only, see above. Not part of the shape rencfs shares.
    fn as_sqlite(&self) -> Option<&SqliteStorage> { None }
}
```

### Types

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind { File, Dir, Other }   // Other: a symlink, a device, a socket

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FileStat {
    pub kind: EntryKind,
    pub size: u64,                    // 0 for folders
    pub modified: Timestamp,          // ms since the Unix epoch, as the backend reports it
    /// Changes whenever the content may have changed. Equal versions mean equal content.
    /// `None` when the backend cannot give one; then size and modified are compared.
    pub version: Option<Version>,
    /// Stays the same through a rename by anyone. May change when a file is replaced
    /// (an atomic write is a replace). `None` when the backend cannot give one.
    pub identity: Option<Identity>,
}

/// Opaque. Compared for equality only. Stable across restarts, so the core may store it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Version(pub [u8; 16]);
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Identity(pub [u8; 16]);

pub struct DirEntry { pub path: VaultPath, pub stat: FileStat }   // path as stored

pub enum WriteCondition {
    /// Write whatever is there, or create.
    Any,
    /// Fail with `AlreadyExists` if anything is at the path.
    CreateNew,
    /// Write only if the file still matches this stat: `version` when both sides have
    /// one, else `size` and `modified`. A missing file, or a mismatch, fails with
    /// `Conflict`.
    Unchanged(FileStat),
}

pub enum BatchOp {
    Write { path: VaultPath, data: Vec<u8>, when: WriteCondition },
    Rename { from: VaultPath, to: VaultPath, overwrite: bool },
    RemoveFile { path: VaultPath },
    RemoveDir { path: VaultPath, recursive: bool },
    CreateDirAll { path: VaultPath },
}
pub enum BatchResult { Written(FileStat), Done }
pub struct BatchError { pub index: usize, pub applied: bool /* earlier ops kept */,
                        pub error: StorageError }

pub trait FileWriter: MaybeSend {
    fn write<'a>(&'a mut self, chunk: &'a [u8]) -> BoxFuture<'a, Result<(), StorageError>>;
    /// Checks the condition and publishes the file atomically.
    fn commit(self: Box<Self>) -> BoxFuture<'static, Result<FileStat, StorageError>>;
}

pub struct OpenMode { pub write: bool, pub create: bool, pub truncate: bool }

/// Not atomic: a crash can leave any mix of old and new blocks. rencfs's own format
/// makes its writes safe on top of this.
pub trait FileHandle: MaybeSend {
    fn read_at<'a>(&'a mut self, offset: u64, len: u64)
        -> BoxFuture<'a, Result<Vec<u8>, StorageError>>;
    fn write_at<'a>(&'a mut self, offset: u64, data: &'a [u8])
        -> BoxFuture<'a, Result<(), StorageError>>;
    fn set_len<'a>(&'a mut self, len: u64) -> BoxFuture<'a, Result<(), StorageError>>;
    /// After this resolves, what was written survives a crash (if `caps().durable`).
    fn sync<'a>(&'a mut self) -> BoxFuture<'a, Result<(), StorageError>>;
    fn close(self: Box<Self>) -> BoxFuture<'static, Result<FileStat, StorageError>>;
}

pub enum StorageEvent {
    /// Created or modified.
    Changed { path: VaultPath },
    Removed { path: VaultPath },
    /// Only when the backend knows both ends for certain.
    Renamed { from: VaultPath, to: VaultPath },
    /// Events were lost or cannot be trusted. Rescan everything.
    Rescan,
}
```

`Vec<u8>` is used for data, not `bytes::Bytes`. Every backend produces a `Vec` anyway
(a SQLite BLOB, `std::fs::read`), the worker boundary copies, and rencfs gets no extra
dependency. A writer borrows nothing from the storage (`'static`), so it can outlive the
call that made it.

### Semantics

The conformance suite checks each line of this table.

| Call | Rule |
|---|---|
| any | Paths are compared the way `caps()` says: exactly, or by `VaultPath::key` (NFC plus case folding) when the backend is case- or normalization-insensitive |
| `stat` | `None` if nothing is there. A symlink is `Other` and is never followed |
| `read` | `NotFound` if missing, `IsADirectory` on a folder. Bytes exactly as written |
| `write` | Atomic replace. `NotFound` if the parent folder is missing, `NotADirectory` if a parent is a file, `IsADirectory` if the path is a folder. Never creates parents. Returns the new `FileStat`, whose `version` differs from every earlier one for this path |
| `write` to a case variant | On a case-insensitive backend, writing `A.md` when `a.md` exists with `Any` replaces it; afterwards there is one entry with the new bytes, and which spelling it keeps is not specified. The core always writes with the stored spelling, so this only arises from outside |
| `create_writer` | The condition is checked at `commit`, not at creation. Nothing is visible at the path or in `list` before `commit`. A dropped writer leaves nothing behind once the backend next opens |
| `rename` | `NotFound` if `from` is missing or `to`'s parent is missing. `from == to` is a no-op. A case-only rename (`a.md` to `A.md`) works on every backend. A file onto an existing file: replaced when `overwrite`, else `AlreadyExists`. Anything onto an existing folder: `AlreadyExists`; folders are never merged. A folder into its own subtree: `InvalidPath`. Atomic when `caps().atomic_rename` |
| `remove_file` | `NotFound`, `IsADirectory` |
| `remove_dir` | `NotFound`, `NotADirectory`, `NotEmpty` when not recursive. Recursive removal is atomic on backends with `atomic_batch`, and may stop half way elsewhere; the scan then reconciles |
| `create_dir_all` | Succeeds when the folder exists. `NotADirectory` if a file is in the way |
| `list` | Every entry, dot-files included; storage filters nothing that is the user's. A backend's own temporary files never appear. `path` is the stored spelling. Order is not specified |
| `batch` | In order. With `atomic_batch`, a failure leaves nothing applied (`applied: false`). Without it, the ops before `index` stay applied (`applied: true`) |
| `watch` | Each call returns its own stream. Events are hints: they may be coalesced, may include the core's own writes, and arrive after the change. The core re-stats before acting. `Rescan` on overflow |
| cancellation | Dropping a `write`, `rename` or `batch` future leaves the old state or the new, never a mix. The core finishes started writes in a spawned task (core API rule 3), so it does not rely on this alone |
| `close` | Idempotent. Later calls fail with `Closed` |

### Capability flags

```rust
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct StorageCaps {
    /// A reader, also after a crash, sees old or new bytes, never a mix.
    pub atomic_write: bool,
    /// A rename of a file or a whole folder is one step.
    pub atomic_rename: bool,
    /// `batch` is all or nothing.
    pub atomic_batch: bool,
    /// A write, rename or remove survives a crash once its future resolves.
    pub durable: bool,
    /// `watch` returns a stream.
    pub watch: bool,
    /// Something other than this handle can change the files (another app, a sync
    /// client, the user's file manager). If true and `watch` is false, the core rescans
    /// on focus and on a timer.
    pub external_writers: bool,
    /// `a.md` and `A.md` can both exist.
    pub case_sensitive: bool,
    /// The NFC and NFD spellings of a name are different files.
    pub normalization_sensitive: bool,
    /// `open_file` works.
    pub random_access: bool,
    /// Data outlives the process.
    pub persistent: bool,
    /// Content and names are encrypted where they are stored (a locked vault).
    pub encrypted_at_rest: bool,
    /// Longest name of one segment, in UTF-8 bytes.
    pub max_name_bytes: u32,
    /// Longest vault-relative path, in UTF-8 bytes.
    pub max_path_bytes: u32,
}
```

| Flag | Memory | Browser (`SqliteStorage`) | Native (`FsStorage`) | SAF (A-05) | rencfs `EncryptedStorage` |
|---|---|---|---|---|---|
| `atomic_write` | yes | yes | yes | no: best effort, see below | yes (E-07c) |
| `atomic_rename` | yes | yes | yes (one volume) | no | as its backend |
| `atomic_batch` | yes | yes | no | no | no |
| `durable` | no | yes | yes | yes | as its backend |
| `watch` | configurable | no | yes | no | no |
| `external_writers` | configurable | no | yes | yes | no |
| `case_sensitive` | configurable | no | probed | no | E-07a decides |
| `normalization_sensitive` | configurable | no | probed | no | E-07a decides |
| `random_access` | yes | no in v1, yes for L-01 | yes | yes | yes |
| `persistent` | no | yes | yes | yes | yes |
| `encrypted_at_rest` | no | no | no | no | yes |
| `max_name_bytes` | 255 | 255 | 255 | 255 | 255 |
| `max_path_bytes` | 1024 | 1024 | from the OS and the root, below | 1024 | 1024 |

A backend that cannot make `write` atomic (SAF, where a document cannot be replaced in
one step) still writes a sibling temp file and swaps it in, so the file may be missing
for a moment but is never torn. The core then trusts its own copy (the Yjs document)
over a file that is missing or differs at open.

The core checks names against the length limits before it creates anything, so the user
gets a clean `Invalid` error rather than an I/O failure.

`StorageCaps` crosses the W and U boundaries inside `VaultInfo`. Its TypeScript shape
becomes `{ atomicWrite, atomicRename, atomicBatch, durable, watch, externalWriters,
caseSensitive, normalizationSensitive, randomAccess, persistent, encryptedAtRest:
boolean, maxNameBytes, maxPathBytes: number }`. `FileStat`, `Version` and `Identity` do
not cross.

## Path rules

`Storage` takes `VaultPath`, so every rule `VaultPath::new` checks holds before a backend
sees a path: relative, `/`-separated, no empty, `.` or `..` segment, no `\0`, no `\`,
valid UTF-8. On top of that:

- **Names are kept exactly.** No backend changes case, Unicode normalization, line
  endings or bytes. A backend that normalizes underneath (HFS+ stores NFD) reports what
  it stores, and the core records that spelling.
- **Sensitivity is a capability.** An insensitive backend finds `Notes/Á.md` under any
  spelling whose `VaultPath::key` matches, and refuses to create a second entry with the
  same key (`AlreadyExists`).
- **The browser is case- and normalization-insensitive on purpose.** Its vault must export
  to macOS and Windows without two files collapsing into one. A vault imported from Linux
  that has both `A.md` and `a.md` keeps the first and skips the second with a warning
  (open question 4).
- **Lengths.** One segment is at most 255 UTF-8 bytes everywhere: that is the ext4 limit,
  and 255 UTF-8 bytes are never more than 255 UTF-16 units (the APFS, HFS+ and NTFS
  limit). Paths are at most `max_path_bytes`. Natively that is the OS limit minus the
  root's length (4,096 on Linux, 1,024 on macOS; on Windows the backend uses `\\?\`
  paths, so about 32,000, and `VaultPath::portability` warns past 260 characters).
- **Names a backend cannot store** (a Windows reserved name, `:` on Windows, a trailing
  dot or space) fail with `InvalidPath`. Elsewhere they are stored, and `portability()`
  warns before the app creates one.
- **Symlinks** are reported as `Other` and never followed, so the core cannot loop or
  leave the vault root. The scan skips them with a warning.
- **Temporary files** a backend makes are its own business: dot-prefixed, filtered out
  of `list`, removed at the next open. The core never sees them.

## Error model

```rust
#[derive(Debug)]
pub struct StorageError {
    pub kind: StorageErrorKind,
    pub source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum StorageErrorKind {
    NotFound, AlreadyExists, Conflict,
    NotADirectory, IsADirectory, NotEmpty,
    InvalidPath, NameTooLong,
    PermissionDenied, ReadOnly, QuotaExceeded,
    Busy,          // another tab or process holds the store
    Unavailable,   // for now: a permission prompt pending, a drive gone, a key not loaded
    Unsupported,   // the capability is off
    Closed,        // after close()
    Corrupt,       // the backend's own data is damaged, or a ciphertext failed to verify
    Io,            // anything else
}

impl Display for StorageError { /* the kind only, e.g. "storage: not found" */ }
impl StorageError {
    pub fn new(kind: StorageErrorKind) -> Self;
    pub fn with_source(kind: StorageErrorKind, source: impl Into<BoxError>) -> Self;
    pub fn is_retryable(&self) -> bool;   // Busy, Unavailable, Io
}
```

A struct with a kind, not a large enum, so that backends add sources without new
variants, and rencfs can mirror it field for field. `Display` holds the kind only. A
source may hold a path (a `notify` error does), so it reaches the user only as the
sensitive `detail` field of `CoreError`, as the core API note says.

Mapping into the core's `Error`, done in one `From` impl:

| `StorageErrorKind` | `Error` | `code` |
|---|---|---|
| `NotFound` | `NotFound` | |
| `AlreadyExists` | `AlreadyExists` | |
| `Conflict` | `Conflict` | |
| `NotADirectory`, `IsADirectory`, `NotEmpty` | `Invalid` | `notADirectory`, `isADirectory`, `notEmpty` |
| `InvalidPath`, `NameTooLong` | `Invalid` | `pathRejected`, `nameTooLong` |
| `Unsupported` | `Unsupported` | the capability's name |
| `Busy` | `Busy` | |
| `Closed` | `Closed` | |
| `Corrupt` | `Corrupt` | `storage` |
| `PermissionDenied`, `ReadOnly`, `QuotaExceeded`, `Unavailable`, `Io` | `Storage` | `permissionDenied`, `readOnly`, `quotaExceeded`, `unavailable`, `io` |

Each backend maps its own errors in one place:

| Source | Mapping |
|---|---|
| `std::io::ErrorKind` | `NotFound`, `AlreadyExists`, `NotADirectory`, `IsADirectory`, `DirectoryNotEmpty`, `InvalidFilename`, `PermissionDenied`, `ReadOnlyFilesystem`, `StorageFull` and `QuotaExceeded` map by name; `FileTooLarge` to `QuotaExceeded`; the rest to `Io` |
| SQLite | `SQLITE_FULL` to `QuotaExceeded`; `SQLITE_BUSY`, `SQLITE_LOCKED` to `Busy`; `SQLITE_CORRUPT`, `SQLITE_NOTADB` to `Corrupt`; `SQLITE_READONLY` to `ReadOnly`; the rest to `Io` |
| OPFS (`DOMException`) | `NoModificationAllowedError` (handle held elsewhere) to `Busy`; `QuotaExceededError` to `QuotaExceeded`; `NotAllowedError` to `PermissionDenied`; the rest to `Io`, with the message as a string source |

## The memory backend

`MemoryStorage`, in the core, always built. Every core test that is not about a real
backend runs on it.

- A tree of nodes behind a `std::sync::Mutex` that is never held across an `.await`.
  Each call does its work synchronously inside its future, so every operation and every
  batch is atomic.
- Built with `MemoryStorage::new(env, MemoryOptions { case_sensitive,
  normalization_sensitive, watch, external_writers, max_name_bytes, max_path_bytes })`
  and `MemoryStorage::like(env, caps)`, which copies another backend's flags. The core's
  tests run once per flavour that matters: like the browser, like macOS, like Linux.
- `modified` comes from `Env::now`, `version` and `identity` from counters, so runs under
  `ManualEnv` are deterministic.
- `reopen()` returns a new handle on the same tree, which stands in for a restart.

With the `test-util` feature it also has:

| Tool | For |
|---|---|
| `outside()` | A second handle whose writes count as outside changes and emit `watch` events. Tests of the P1-02a diff-in rule |
| `fail_next(op, kind)`, `fail_after(n, kind)` | Error paths: quota, busy, I/O in the middle of a scan |
| `crash_after(n)` | Every operation after the `n`th is dropped, then `reopen()`. Tests the ordered-write recovery at every step |
| `latency(op, duration)` | Slow storage, through `Env::sleep` |
| `ops()` | The log of calls, for asserting that an edit wrote one file and nothing else |

## The browser backend

### What the finding supports

P0-S1 measured, on Chromium: commits of about 2.4 ms, bulk inserts of 33,000 to 46,000
rows a second, open in 40 to 90 ms whatever the size, no committed batch lost under
`SIGKILL`, and an uncommitted transaction rolled back. Two tabs cannot both open the
pool; a Web Lock leader with forwarding works, with takeover in 60 to 94 ms. Firefox and
Safari were not measured.

### Decision: a file table in SQLite, not raw OPFS files

A browser has no folder the user or Obsidian can open, so the vault is stored in a form
that suits the app and leaves through export. Two forms were weighed:

| | File table in the vault's SQLite database | Raw files in OPFS |
|---|---|---|
| A note write with its state and index rows | One transaction | Separate writes; a crash between them needs recovery |
| Crash safety | Measured in P0-S1 | Not measured; `createWritable` swaps on close, sync access handles do not |
| Folder rename | One `UPDATE` of one row | `FileSystemHandle.move` per entry, not atomic for folders, not in every browser |
| Listing 5,000 entries | One indexed query | Async iteration per folder, one promise per entry |
| Other tabs | The leader owns the database; no stray writer | The async OPFS API lets any tab write; a second writer appears |
| Names | Any `VaultPath`, stored exactly | OPFS refuses some names, and its rules differ by browser |
| Cost | Content is not visible as files; export is the way out | Files still not visible to the user; OPFS is private to the origin either way |

The file table wins on every line that matters to data. The one thing raw OPFS would give,
files someone could see, it does not give either: OPFS is not reachable from outside the
browser. So the vault is rows, and export makes files.

### Schema

In the vault database, next to the state tables:

```sql
-- One row per file or folder. The root is the row with id 1 and no parent.
CREATE TABLE fs_entry (
  id        INTEGER PRIMARY KEY,         -- the Identity
  parent    INTEGER REFERENCES fs_entry(id),
  name      TEXT NOT NULL,               -- stored spelling, exactly as given
  name_key  TEXT NOT NULL,               -- VaultPath::key of the name (NFC + case fold)
  kind      INTEGER NOT NULL,            -- 1 file, 2 folder, 3 staging (no parent, never listed)
  size      INTEGER NOT NULL DEFAULT 0,
  modified  INTEGER NOT NULL,            -- ms since the epoch, from Env::now
  version   INTEGER NOT NULL,            -- from fs_meta.next_version, never reused
  UNIQUE (parent, name_key)
);

-- Content in chunks of 256 KiB. A note is usually one row. Bytes exactly as written.
CREATE TABLE fs_chunk (
  entry  INTEGER NOT NULL REFERENCES fs_entry(id) ON DELETE CASCADE,
  seq    INTEGER NOT NULL,
  data   BLOB NOT NULL,
  PRIMARY KEY (entry, seq)
) WITHOUT ROWID;

CREATE TABLE fs_meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;   -- next_version
```

- **A tree by parent id**, so a folder rename touches one row and is one statement, and
  `identity` is the row id, which a rename keeps.
- **`name_key` is unique per folder**, which makes the store case- and
  normalization-insensitive while `name` keeps the spelling.
- **Content is BLOB, never TEXT**, so a BOM, CRLF line endings, invalid UTF-8 in an
  attachment and trailing bytes all come back unchanged, and export changes no bytes.
- **Chunks** keep large attachments within SQLite's BLOB limit (1 GB by default) and keep
  a large file out of Wasm memory: `read_range` reads only the chunks it needs, and a
  staged writer appends chunks in transactions of a few MB under a `staging` row, then
  `commit` swaps them onto the target in one transaction. Leftover staging rows are
  deleted at open.
- **`version`** comes from a counter in `fs_meta` that only grows, so `Unchanged`
  compares exactly.
- **A write** is one transaction: check the condition, delete the old chunks, insert the
  new ones, update the row. `batch` is one transaction for all its ops; the core uses it
  for imports and for flushing several notes at once, since each commit costs about
  2.4 ms.
- Path lookups walk the segments with the `(parent, name_key)` index, through a
  path-to-id cache that the backend keeps and clears on rename and remove. A recursive
  `list` is one recursive CTE.

`SqliteStorage` builds on every target. Natively it runs on an in-memory or temporary
database, which tests the colocated transaction and the schema without a browser.

### Opening a vault in a tab

`StorageSpec::Browser { vault_id }` resolves inside the worker:

1. Ask for the Web Lock `robsidian/v<protocol>/vault/<vault-id>` (`<protocol>` is the
   worker protocol version, so two app versions never relay to each other). The holder is
   the leader. Others become followers and queue for the lock.
2. The leader installs a sahpool VFS named `rbs-<vault-id>` on the OPFS directory
   `robsidian/vaults/<vault-id>/` with a small initial capacity (the database and its
   journal need two slots), and opens `vault.sqlite3` with `synchronous = FULL`. One pool
   per vault means two tabs can lead two different vaults.
3. It checks `PRAGMA user_version`, migrates if needed, deletes staging rows, and hands
   back the `SqliteStorage` and the `StateStore` on one connection.
4. Followers send their worker-protocol messages to the leader over the BroadcastChannel
   with the same name, each with the tab's id and its request id, and receive replies,
   events and document updates the same way.

The relay is at the worker protocol, not at the storage trait, for four reasons. Two tabs
editing one note are two document sessions on one core, so they converge through Yjs
without a second sync path (P1-05a's check). There is one index and one scan. Storage
has one writer, so it needs no watch and its conditions are exact. And the relay cost
P0-S1 measured, 0.1 to 0.4 ms a call, is paid once per request, not once per storage call.

When the leader goes, the next tab takes the lock, opens the vault and announces itself.
Followers resend what had no reply. Requests must be safe to resend, because the old
leader may have applied one before it died: document updates are idempotent under Yjs,
`CreateNew` and `Unchanged` conditions turn a repeat into a detectable `AlreadyExists` or
`Conflict` that the core recognises as its own, and a rename to where the note already is
succeeds. P0-05a and P1-15a fix the protocol side; editors reopen their sessions, as the
core API note already requires after a worker restart.

The UI thread calls `navigator.storage.persist()` when a vault is created (it is not
available in workers), and shows `navigator.storage.estimate()` in settings. The backend
reports `QuotaExceeded` from `SQLITE_FULL`. A `PRAGMA quick_check` runs in the background
after `Ready`, not during open; a failure is a `Warning` that offers an export.

Data in OPFS is not encrypted at rest, as files on a desktop disk are not. Locked vaults
(L-01) are the answer for both.

### Export and import

JS handles (`File`, `Blob`, `FileSystemHandle`) never cross the worker boundary in v1.
Data crosses as bytes:

- **Export** (P1-15b): the UI lists the vault and fetches each file with `ReadBytes`,
  then writes a zip in the UI thread (or, on Chromium, into a folder the user picks with
  `showDirectoryPicker`). Bytes are exactly as stored, empty folders become folder
  entries, and `modified` becomes each entry's time. The zip opens in Obsidian unchanged.
- **Import**: the UI reads a zip, a folder chosen with `<input webkitdirectory>`, or
  dropped files, and sends `WriteFile` requests. The core groups them into storage
  batches of a few hundred files, so an import commits a few times a second rather than
  once per file.

Two gaps for P1-15b and P0-05a to close: export must also reach files the core does not
track (`.obsidian/`), which have no `NoteId`; and a large attachment should come out in
ranges rather than as one `ReadBytes` (open question 1).

### Later and optional: a real folder through the File System Access API

On Chromium, `showDirectoryPicker` gives a handle to a real local folder, which could be
a `files` backend so the web app edits a folder Obsidian also opens. It is not in v1:

- It needs one exception to the no-JS-handle rule: the directory handle is posted to the
  worker once at open and kept in IndexedDB for the next session, where permission is
  asked again.
- Its flags would be `atomic_write` yes (`createWritable` swaps on close),
  `atomic_rename` no, `atomic_batch` no, `external_writers` yes, `watch` no until
  `FileSystemObserver` ships widely (so the core rescans on focus), `version` none (only
  `lastModified`), `identity` none.
- State stays in OPFS, so the colocated transaction is lost and the ordered-write path
  runs, which is the path native already uses.

A row after v1 can add it with no change to the trait.

## The native backend (sketch for P2-04)

`FsStorage`, feature `fs`, native only. `FsStorage::open(root, env)`.

- **Blocking I/O** runs on `Env::spawn_blocking`. The backend pulls in no crate with its
  own thread pool.
- **Paths**: `root` is canonicalized once. A `VaultPath` maps to `root` joined with its
  segments; on Windows with `/` turned into `\` and a `\\?\` prefix. `symlink_metadata`
  everywhere, so nothing is followed.
- **Atomic write**: a temp file `.<name>.rbs-<random>.tmp` in the same folder, written,
  `fsync`ed, then renamed over the target, then the folder `fsync`ed (not on Windows).
  The temp name starts with a dot, so Obsidian and the core ignore it if it is ever seen.
  On Linux an unnamed `O_TMPFILE` linked into place is used where the filesystem allows,
  so no temp name is visible at all. `atomic-write-file` (0.3.1, which rencfs already
  uses) does both; P2-04 checks its Windows behaviour before adopting it. The file's
  permission bits are copied to the new file. Extended attributes and hard links are not
  kept; a replace makes a new file, as most editors do.
- **No-replace rename** uses `renameat2(RENAME_NOREPLACE)` on Linux,
  `renamex_np(RENAME_EXCL)` on macOS, and `MoveFileExW` without
  `MOVEFILE_REPLACE_EXISTING` on Windows, so `overwrite: false` has no race.
- **`Unchanged`** is checked by `stat` just before the rename. A program that writes in
  the microseconds between is overwritten; the watcher then reports a change whose
  version is ours, and nothing is diffed. This is the window every desktop editor has.
- **`version`**: 16 bytes packed from size, mtime in nanoseconds, ctime in nanoseconds
  and the inode (Unix), or size, `LastWriteTime`, `ChangeTime` and the file index
  (Windows). The ctime catches a tool that restores an old mtime.
- **`identity`**: device and inode (Unix), volume serial and file index (Windows). Our
  own atomic writes change it, so the core records the identity each write returns. The
  scan treats a missing path and a new path with the same identity and version as a move
  made outside the app.
- **Case and normalization** are probed without writing to the vault: stat the root
  through its own name with the case of its letters swapped and compare identities;
  where the name has no letters, use the platform default (insensitive on macOS and
  Windows, sensitive on Linux). Normalization the same way with an NFD spelling.
- **Watching** through `notify` 9.0.0 with the `notify-debouncer-full` release that
  matches it (0.8.0 is the latest on 2 December 2026), which tracks renames by file id. Events for the backend's own temp names are dropped. An overflow
  or a watcher error gives `Rescan`.
- **Lengths**: `max_path_bytes` is the OS limit minus the root's length, as in
  [Path rules](#path-rules).
- **Durability**: `fsync` on Linux and Windows. On macOS `fsync` does not flush the
  drive cache and `F_FULLFSYNC` costs tens of milliseconds; v1 uses `fsync` and records
  the choice in P2-04.

State for the vault is `<app data>/vaults/<vault-id>/state.sqlite3`, outside the vault
folder, so the folder stays byte for byte as Obsidian left it.

## Conformance suite

One suite, written only against the trait, decides whether a backend is correct.

### Shape

```rust
// robsidian_core::storage::conformance, feature `test-util`.
pub trait Fixture {
    fn storage(&self) -> Arc<dyn Storage>;
    /// A fresh handle on the same data after close(), or None if not persistent.
    fn reopen(&self) -> BoxFuture<'_, Option<Arc<dyn Storage>>>;
    /// A second writer that the storage counts as outside, or None if there is none.
    fn outside(&self) -> Option<Arc<dyn Storage>>;
}

pub type Case = for<'a> fn(&'a dyn Fixture) -> BoxFuture<'a, Outcome>;
pub enum Outcome { Pass, Skip(&'static str) /* a capability is off */, Fail(String) }
pub const CASES: &[(&str, Case)] = &[ /* ... */ ];

// One #[test] natively, one #[wasm_bindgen_test] in Wasm, per case:
storage_conformance!(memory_like_browser, || MemoryFixture::like(BROWSER_CAPS));
```

- Each case is a plain async function on `&dyn Storage` and the fixture. It reads
  `caps()` and returns `Skip` only for a capability that is off; there is no other way
  to skip. Cases for required behaviour never skip.
- The macro turns each case into its own test, so a failure names the case.
- Natively the tests run on `futures-executor` (0.3.34) with a test `Env` whose
  `spawn_blocking` uses a plain thread. No tokio.
- In Wasm, `wasm-bindgen-test` (0.3.80) with `run_in_dedicated_worker`, because sahpool
  needs a dedicated worker. Each test opens a vault with a random `VaultId` and removes
  its OPFS directory at the end.

### What it covers

| Group | Cases |
|---|---|
| Bytes | Empty file; 1 byte; 10 MB; every byte value; CRLF, a BOM and invalid UTF-8 come back unchanged; `read_range` inside, across chunk edges, at and past the end |
| Write conditions | `CreateNew` on an existing file; `Unchanged` with a stale stat; two writes of the same size in the same millisecond give different versions and the stale condition fails; `Unchanged` on a deleted file is `Conflict` |
| Atomicity | A reader polled while a 10 MB write is in progress sees old or new bytes only; a dropped `write` future leaves old or new; a dropped writer leaves nothing in `list` after `reopen` |
| Names | NFC and NFD names round-trip as stored; a case-only rename; insensitive lookups and `AlreadyExists` on a key collision where the flags say so; the length limits from `caps()`; dot-files and spaces; emoji |
| Rename | File; file over file with and without `overwrite`; folder with a subtree, entries keep their `identity`; onto an existing folder; into its own subtree; missing parent |
| Remove and folders | `remove_file` on a folder; `remove_dir` not empty; recursive; `create_dir_all` over a file; idempotent `create_dir_all` |
| List | One level and recursive agree; kinds right; stored spellings; no backend temp files after many writes |
| Batch | Order kept; with `atomic_batch` a failing third op leaves nothing; without it, `applied` and `index` are right |
| Watch | With `watch` and an `outside()` writer: `Changed`, `Removed` and a rename (as `Renamed` or as a remove and a change) within the budget |
| Persistence | With `persistent`: data, versions and identities survive `reopen` |
| Errors | Each kind on its trigger; `Display` of every error holds no part of a path (the paths carry a marker string the test searches for) |
| Close | Calls after `close` fail with `Closed`; `close` twice is fine |

Plus a **differential test**: seeded random sequences of operations run against the
backend and against `MemoryStorage::like(backend.caps())`; after each step `stat`,
`list` and `read` must agree, except the `version` and `identity` values themselves.
Natively 500 seeds per backend in CI, with `proptest` (1.12.0) shrinking; in the browser
50 seeds. A failing seed is printed and replays.

### Where it runs

| Backend | Natively | Browser | Row |
|---|---|---|---|
| `MemoryStorage` (each flavour) | yes | yes | P1-01b |
| `SqliteStorage` on an in-memory or temp database | yes | | P1-01b |
| `SqliteStorage` on sahpool | | Chromium in CI; Firefox and WebKit before P1-01b is done (the P0-S1 gap) | P1-01b |
| `FsStorage` on a temp folder | Linux, macOS, Windows in CI | | P2-04 |
| SAF | Android instrumented tests | | A-05 |
| `EncryptedStorage` over memory and over `SqliteStorage` | yes | yes | L-01 |

Crash tests that kill a process are not in this suite: P1-15a kills the browser during
writes as P0-S1 did, and P2-04 kills a child process in a write loop and checks that each
file holds old or new bytes.

## Budgets

On the reference laptop, p95, for a 5,000-note vault. P1-16b measures these; P5-09b
measures them again across platforms.

| Operation | Web | Native | Why this number |
|---|---|---|---|
| Open the stores: lock, Wasm init, pool, database, schema check | 150 ms | 50 ms | P0-S1 measured 40 to 93 ms, flat in size |
| Recursive `list` of the vault | 30 ms | 150 ms warm | One query on the web; a directory walk natively |
| `read` of one 20 KB note | 2 ms | 2 ms warm | One row or one file |
| Durable write of one 20 KB note with its state and index rows | 10 ms | 25 ms (file 15, state 10) | One 2.4 ms commit plus the index work on the web; `fsync` of file and folder natively |
| Import 1,000 notes through `batch` | 1.5 s | 3 s | Batches of a few hundred files per transaction |
| Rename a folder with 1,000 notes, storage part | 10 ms | 10 ms | One row, or one `rename` |
| Outside edit to `StorageEvent` | | 500 ms | Debouncer window |
| Leader takeover until requests flow again | 250 ms plus open | | P0-S1 measured 60 to 94 ms for the lock |

From keystroke to durable is `write_debounce_ms` plus the write budget. Killing the tab
then loses at most what was typed within that time, which is P1-15a's check.

## Proposed shape for E-07a

E-07a designs rencfs's storage abstraction (rencfs issue #111). This section is what
Robsidian asks of it, so that E-07a can be written to match and P1-01a and E-07a are
consistent when both are merged.

### Why the same shape

rencfs plays both roles in a locked vault:

```
Robsidian core
   │  Storage (plaintext paths)
   ▼
rencfs EncryptedStorage ── wraps EncryptedFs ── implements Storage
   │  Storage (ciphertext: inode files, encrypted names, key files)
   ▼
any backend: MemoryStorage, SqliteStorage in OPFS, FsStorage, SAF
```

If rencfs consumes and implements the same trait, a locked vault works on every platform
Robsidian has a backend for, including the browser, with no rencfs code per platform.

### What rencfs declares, in its own crate

rencfs cannot depend on Robsidian, and Robsidian's P1 work cannot wait for rencfs
(E-07a follows E-06, which follows E-05 and E-01). So rencfs declares the trait itself,
in a module such as `rencfs::storage`, with this shape:

| Item | Robsidian | rencfs | Must match |
|---|---|---|---|
| Path | `VaultPath` | its own type, e.g. `StoragePath`: a validated relative `/`-separated UTF-8 string | The rules in [Path rules](#path-rules) exactly |
| Async markers | `MaybeSend`, `MaybeSync`, `BoxFuture`, `BoxStream` | the same, with the same `cfg(target_family = "wasm")` (Rig's `WasmCompatSend` pattern) | Yes |
| Trait | `Storage` | `Storage` | Method set, signatures and the [Semantics](#semantics) table, except `as_sqlite` |
| Data | `StorageCaps`, `FileStat`, `EntryKind`, `Version`, `Identity`, `DirEntry`, `WriteCondition`, `BatchOp`, `BatchResult`, `BatchError`, `OpenMode`, `StorageEvent` | same names and fields | Yes |
| Handles | `FileWriter`, `FileHandle` | same | Yes |
| Errors | `StorageError { kind, source }`, `StorageErrorKind` | same | The kind list; rencfs maps its `FsError` into it (wrong password and a failed tag check to `Corrupt` or `Unavailable`, as E-07a decides) |
| Extensions | `as_sqlite`, `StateStore` | none | Not part of the shape |

Robsidian then has an adapter, in the core behind a `rencfs` feature (L-01), that wraps a
rencfs `Storage` as a Robsidian `Storage` and the reverse. Each method converts the path
and forwards; the adapters hold no logic, and the conformance suite runs through them.

When both shapes have held still through L-01, the trait can move into one small crate
that both depend on (no dependencies beyond `futures-core`) and the adapters go away.
That is a published crate, so the owner decides.

### What rencfs does today, and the trait method for each

From rencfs 0.14.11 (`src/encryptedfs.rs`, `src/fs_util.rs`):

| Today in rencfs | On the trait |
|---|---|
| `data_dir: PathBuf`, `std::fs` throughout | `Arc<dyn Storage>` given to `EncryptedFs::new` |
| `ensure_structure_created`: `fs::create_dir_all`, `tokio::fs::read_dir` | `create_dir_all`, `list` |
| Inode attribute files written whole (`bincode`) | `write(Any)` |
| Key and salt files under `security/`, then `sync_all` on the folder | `write` on a backend with `durable` |
| `open_atomic_write` (the `atomic-write-file` crate) | `write`, or `create_writer` then `commit` |
| Content files opened `read + write + seek` under the crypto writer, `set_len`, `sync_all` | `open_file` with `FileHandle::read_at`, `write_at`, `set_len`, `sync` (needs `random_access`) |
| Whole-file content rewrite | `create_writer` |
| `ls/` and `hash/` entry files per folder: create, remove, `read_dir` | `write(CreateNew)`, `remove_file`, `list(dir, false)` |
| `fs::remove_dir_all` on a folder's contents | `remove_dir(path, true)` |
| `fs::rename` in `rename`, and moving entry files | `rename`; several entry changes as one `batch` where `atomic_batch` |
| `File::open(parent).sync_all()` after a change | Part of `write`, `rename` and remove on a `durable` backend |
| `exists`, `is_dir`, `is_file` (sync, by path) | `stat` (async): these become async in rencfs's API |

### What it means for rencfs

1. **Sync crypto over async storage.** rencfs's crypto readers and writers wrap
   `std::io::Read`, `Write` and `Seek`. Over an async `FileHandle` that needs either
   block functions (read a ciphertext block with `read_at`, decrypt in memory, encrypt,
   `write_at`) or a `block_on`, and E-06 removes the `block_in_place` helpers. This note
   proposes block functions; E-07a decides (open question 3).
2. **Atomic replace in `EncryptedStorage`.** Robsidian needs `atomic_write`. rencfs can
   give it by writing a new inode with `create_writer` and swapping the directory entry
   in one `batch` or `rename`. E-07c proves it with the suite.
3. **Case and normalization.** rencfs compares encrypted names exactly, which is
   case-sensitive. A locked browser vault would then accept `A.md` and `a.md`, which the
   plaintext browser vault refuses. Robsidian asks for insensitive lookups (keying the
   name hash on `VaultPath::key`) or, failing that, `case_sensitive: true` reported
   honestly so the core warns.
4. **No path in an error's `Display`**, which rencfs's `FsError` messages must respect at
   the mapping.
5. **Wasm.** The shape needs nothing beyond what E-03 already makes rencfs do, with the
   `MaybeSend` markers relaxing `Send` on Wasm.

### The check for "consistent"

E-07a is consistent with this note when: its trait has the methods and data types of
[The `Storage` trait](#the-storage-trait) under the same names; its semantics are the
[Semantics](#semantics) table; its error kinds are the list in
[Error model](#error-model); its capability fields are those of `StorageCaps`; and the
conformance cases, copied into rencfs by E-07b, pass on its `std::fs` and memory
backends. A difference either side finds is changed in both notes in the same week.

## Changes to the core API sketch

What this note changes in `docs/design/core-api.md`'s storage sketch, for P0-03b:

| Was | Now | Why |
|---|---|---|
| `VaultConfig.state: Arc<dyn Storage>` | `StateStore`, opaque, SQLite | One transaction for note, state and index on the web |
| `remove(path)` | `remove_file(path)`, `remove_dir(path, recursive)` | Folder delete |
| `rename` of files | Files and folders | Folder rename is one call |
| `list(dir)` | `list(dir, recursive)` | One query for the scan |
| `FileStat { size, modified }` | adds `kind`, `version`, `identity` | Same-size edits; moves made outside |
| `DirEntry { path, is_dir, stat }` | `DirEntry { path, stat }` with `stat.kind` | Symlinks are `Other` |
| `StorageError` enum, `Changed`, `Locked` | Struct with `kind`; `Conflict`, `Busy` | Mirrors the core's names; rencfs can copy it |
| `StorageCaps { atomic_write, atomic_rename, watch, case_insensitive, persistent, encrypted_at_rest }` | The struct in [Capability flags](#capability-flags) | `case_sensitive` reads the right way round; batch, durability, outside writers and limits were missing |
| Streaming and ranged reads left open | `read_range`, `create_writer`; `open_file` optional | Large attachments; rencfs |
| `Vec<u8>` or `Bytes` left open | `Vec<u8>` | See [Types](#types) |
| `StorageSpec::Opfs { root }` | `StorageSpec::Browser { vault_id }` | The backend is not raw OPFS; one pool and lock per vault |
| — | `read`, `close`, `create_writer`, `batch`, `as_sqlite` added | |

## Open questions

1. **Export of untracked files and large attachments.** `.obsidian/` has no `NoteId`, and
   a 500 MB video should not cross as one `ReadBytes`. P1-15b and P0-05a choose: a read by
   path for untracked files, ranged reads, or an export request that streams.
2. **The state schema.** Path map, intent records, documents and index tables are P1-02a's
   and P1-04a's; this note only reserves the `fs_` table prefix.
3. **Sync crypto in rencfs over an async `FileHandle`.** Block functions or a sync
   variant of the trait. E-07a decides.
4. **Case collisions on import into the browser.** A Linux vault with `A.md` and `a.md`
   keeps one and warns. The owner may prefer a case-sensitive browser store that warns at
   export instead.
5. **Power loss in the browser.** P0-S1 killed processes but did not cut power. Nothing
   here depends on more than what SQLite with `synchronous = FULL` promises.
6. **Firefox and Safari.** The P0-S1 gap must close (the suite runs there) before P1-01b
   is done.
7. **macOS `F_FULLFSYNC`.** Durability against power loss on macOS costs tens of
   milliseconds per write. P2-04 measures and decides.
8. **A shared crate for the trait.** After L-01, if both shapes held. The owner decides.
