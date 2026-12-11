# Storage: the file trait, the state store and the backends

Row: P1-01a ([#18](https://github.com/radumarias/robsidian/issues/18)). Status: revised
after the advisor's review (see [Advisor review](#advisor-review)), then built by P1-01b
([#19](https://github.com/radumarias/robsidian/issues/19)), which changed what
[Changes made by P1-01b](#changes-made-by-p1-01b) lists.

This note fixes how `robsidian-core` reads and writes a vault's files and its private
state, on every platform. It owns the `Storage` trait that `docs/design/core-api.md`
sketches, the `StateStore`, the vault registry, the memory, browser and native backends,
the conformance suite, and the shape that rencfs adopts for its own storage abstraction
(rencfs issue #111, row E-07a). P1-01b builds the trait, the memory backend and the
browser backend from it. P2-04 builds the native backend. L-01 puts rencfs on it.

Inputs: the core API note as revised after its review (P0-03a: `StateStore` opaque and
owned here, `StorageSpec::Browser { vault_id }`, the multi-tab model with epochs, lock
and pool names per `VaultId`, `Env::spawn_blocking`, folder operations, the error kinds
and codes, app data keyed by `VaultId`, no JS handle across the worker boundary) and the
P0-S1 finding (SQLite in OPFS with the sahpool VFS, one leader worker per vault chosen
by a Web Lock).

## Decisions in one list

1. A vault has two stores. **Files** is a `Storage`: the `.md` files, attachments and
   folders the user sees and Obsidian opens. **State** is a `StateStore`: one SQLite
   database with the path map, file ids, Yjs documents and the op log. On the web both
   live in one database; everywhere else state is in app data, outside the vault. The
   index is not in state: it is an in-memory database rebuilt at open (P1-04a,
   [index.md](index.md)).
2. `Storage` is an object-safe trait of path-addressed whole-file operations: `stat`,
   `read`, `write` (atomic replace with a condition), `rename` (files and whole
   folders), `remove_file`, `remove_dir`, `create_dir_all`, `list` (one level or
   recursive) and `close`. `read_range`, `create_writer`, `batch`, `watch` and
   `open_file` have default implementations, so a minimal backend writes ten methods.
3. Every write replaces a file atomically: a reader, and a reader after a crash, sees the
   old bytes or the new bytes, never a mix. Bytes are stored exactly as given.
4. `FileStat` carries an opaque `version` (equal means unchanged; unequal means it may
   have changed and must be hashed again) and an opaque `identity` that survives a
   rename. Conditional writes compare the whole `FileStat`, `version` first.
5. The core never relies on one transaction across files and state. It writes an **op
   log** entry to state first, then changes the file, then records the result; recovery
   at open follows a per-operation table. On the web a colocated path commits all three
   in one transaction, which removes the window but not the rules.
6. Capability flags say what a backend can do: atomic rename and batch, durability,
   watching, other writers, case and Unicode sensitivity, random access, persistence,
   and name and path length limits.
7. `StorageError` is a small struct of a closed `kind` and an optional source. It does
   not depend on Robsidian, its `Display` never holds a path, and it maps onto the core's
   `ErrorKind` and `ErrorCode` by one table.
8. **Names are stored exactly on every backend.** The browser store is case- and
   normalization-sensitive. The core, on every backend, refuses to create or rename into
   a name whose `VaultPath::key` collides with a sibling's; collisions that arrive from
   outside, import or sync are kept and flagged. An import never drops a file.
9. The browser backend is **a file table in the vault's SQLite database in OPFS**, not
   raw OPFS files: byte-exact BLOB chunks, folders as rows of a tree. Lock, channels and
   pool directory are the core API's: `robsidian-vault-<VaultId>`,
   `robsidian-v<PROTOCOL_VERSION>-vault-<VaultId>`, `robsidian-control-<VaultId>`,
   `robsidian/<VaultId>/`.
10. The vault registry lives outside every vault: in IndexedDB on the web, readable
    without any vault lock, and in a file in app data natively.
11. The native backend (P2-04) is `std::fs` through `Env::spawn_blocking`: named temp
    file and rename, `notify` for watching, state in
    `<app data>/vaults/<VaultId>/state.sqlite3` with a sibling lock file.
12. One conformance suite, written only against the trait, runs natively and in a
    dedicated worker through `wasm-bindgen-test`, plus a seeded differential test
    against the memory backend.
13. E-07a cannot merge before P1-01b needs this trait, so **this note sets the shape**
    and rencfs adopts it in its own crate ([Proposed shape for
    E-07a](#proposed-shape-for-e-07a)). rencfs both consumes the trait (for its
    ciphertext) and implements it (as the plaintext view of a locked vault).

## Rows this note serves

| Row | What it takes from here |
|---|---|
| P0-03b | The trait, `StorageCaps`, `StorageError`, `FileStat`, `StateStore` as stubs, and the differences in [Changes to the core API sketch](#changes-to-the-core-api-sketch) |
| P0-05a | `ListFiles`, `ReadFileRange`, the chunked `WriteFile*` requests, `modified` on `WriteFile` |
| P1-01b | The trait, `MemoryStorage`, `SqliteStorage`, `SqliteVault`, the browser opening sequence, the web registry, the conformance suite |
| P1-02a/b | `version` and `identity`, the op log and its recovery tables, the name-collision rule |
| P1-04a | Changed by P1-04a: the index is an in-memory database of its own, not in the `StateStore` ([index.md](index.md)) |
| P1-08a/b | Folder rename and delete are one storage call and one op-log entry |
| P1-15a | Crash safety in the browser; kill tests. Changed by P1-15a: see [Changes made by P1-15a](#changes-made-by-p1-15a) |
| P1-15b | Export and import: byte-exact content, path-addressed reads, chunked writes, file times kept. Export done: see [Changes made by P1-15b](#changes-made-by-p1-15b) |
| P1-16b | The budgets in [Budgets](#budgets) |
| P5-09c | Export deflates in Web Workers; the page's memory bound for it: see [Changes made by P5-09c](#changes-made-by-p5-09c) |
| P2-04 | The native backend sketch, the native registry, watching, the case probe |
| A-05 | The flags an Android Storage Access Framework backend sets |
| E-07a/b/c | The shared shape, the mapping of rencfs's file operations, the suite |
| L-01 | `EncryptedStorage` over any backend; the encrypted state store |

## Two stores: files and state

```rust
#[non_exhaustive]
pub struct VaultConfig {
    pub files: Arc<dyn Storage>,
    pub state: StateStore,
    pub env: Arc<dyn Env>,
    pub options: VaultOptions,
    // private: whether files and state share one database
}

impl VaultConfig {
    /// Files and state are separate. The op log orders every change.
    pub fn new(files: Arc<dyn Storage>, state: StateStore, env: Arc<dyn Env>) -> Self;
    /// Files and state in one SQLite database (the web, and tests). Changes commit in
    /// one transaction.
    pub fn from_sqlite(vault: SqliteVault, env: Arc<dyn Env>) -> Self;
}
```

| Platform | `files` | `state` |
|---|---|---|
| Web | `SqliteStorage` of a `SqliteVault` in OPFS | The same database |
| Desktop | `FsStorage` on the vault folder (P2-04) | `<app data>/vaults/<VaultId>/state.sqlite3` |
| Android | SAF backend (A-05) | App data, as on desktop |
| Tests | `MemoryStorage`, or a `SqliteVault` in memory | An in-memory database, or the same `SqliteVault` |
| Locked vault (L-01) | `EncryptedStorage` over one of the above | An encrypted SQLite database (see [What it means for rencfs](#what-it-means-for-rencfs)) |

State is SQLite on every platform because `rusqlite` is always built and on the web a
note write and its state should commit together.

### `StateStore`

A concrete, opaque type of the core. A host builds one and hands it over; only the core
looks inside.

```rust
pub struct StateStore { /* Arc: writer and reader connections, Env, store id, colocated files */ }

impl StateStore {
    /// SQLite in memory: tests, and a scratch vault.
    pub fn memory(env: Arc<dyn Env>) -> Result<StateStore>;
    /// A SQLite file in app data, keyed by VaultId. Natively only.
    #[cfg(not(target_family = "wasm"))]
    pub async fn open_file(dir: PathBuf, env: Arc<dyn Env>) -> Result<StateStore>;
}

/// Files and state in one database.
pub struct SqliteVault { pub files: SqliteStorage, pub state: StateStore }
impl SqliteVault {
    pub fn memory(env: Arc<dyn Env>) -> Result<SqliteVault>;
    #[cfg(target_family = "wasm")]
    pub async fn open_browser(vault_id: VaultId, env: Arc<dyn Env>) -> Result<SqliteVault>;
}

// Inside the core only:
impl StateStore {
    pub(crate) fn colocated_files(&self) -> Option<SqliteStorage>;
    /// One write transaction. Natively on Env::spawn_blocking; on Wasm inline.
    pub(crate) async fn write<R, E>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<R, E> + MaybeSend + 'static,
    ) -> Result<R, E>
    where R: MaybeSend + 'static, E: From<StorageError> + MaybeSend + 'static;
    /// A read on the reader connection (natively) or the one connection (Wasm).
    pub(crate) async fn read<R, E>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<R, E> + MaybeSend + 'static,
    ) -> Result<R, E>
    where R: MaybeSend + 'static, E: From<StorageError> + MaybeSend + 'static;
}
// `E: From<StorageError>`, because a closed store and a failed commit are storage
// errors. `StorageError` and the core's `Error` both convert from `rusqlite::Error`
// (by the SQLite row of the mapping table), so `?` works inside the closure.

// Also public, added by P1-01b:
impl StateStore {
    /// Closes the connections and the lock; on Wasm pauses the pool so another tab can
    /// open the vault. Idempotent.
    pub fn close(&self) -> Result<()>;
}
impl SqliteVault {
    /// Natively, files and state in `<dir>/vault.sqlite3` with `vault.lock`: tests the
    /// browser schema on a real file.
    #[cfg(not(target_family = "wasm"))]
    pub async fn open_file(dir: PathBuf, env: Arc<dyn Env>) -> Result<SqliteVault>;
    /// Removes `robsidian/<VaultId>/` from OPFS. The caller holds the vault lock.
    #[cfg(target_family = "wasm")]
    pub async fn delete_browser(vault_id: VaultId) -> Result<()>;
    pub fn close(&self) -> Result<()>;
}
```

- **Natively** there are two connections: one writer and one reader, each behind a
  `std::sync::Mutex` taken only inside the blocking closure. Journal mode WAL,
  `synchronous = FULL`. Another process is kept out by an exclusive OS lock on the
  sibling file `state.lock`, taken at `open_file` (failing with `Busy`). Nothing else
  ever locks `state.sqlite3` itself, because a second POSIX lock on a SQLite file is
  dropped when any descriptor of it closes and breaks SQLite's own locking.
  `locking_mode = EXCLUSIVE` is not used, since it would shut out the reader.
- **On Wasm** there is one connection and the closure runs inline (`spawn_blocking` is
  inline there). Journal mode `delete`, `synchronous = FULL`; WAL is not available on
  sahpool. `locking_mode = EXCLUSIVE` (P1-15a): the connection keeps its lock and page
  cache between transactions. The Web Lock keeps other tabs out.
- The schema of the path map and documents belongs to P1-02a and P1-02b. This
  note owns the `fs_` tables ([Schema](#schema)), the `op_log` table's operations and
  recovery rules, and `fs_meta` with the schema version (`PRAGMA user_version`). A core
  refuses state whose schema version is newer than its own.
- **Migrations.** `SCHEMA_VERSION` is 4. A new database starts at version 1 (the `fs_`
  schema); the vault brings it up at open with `StateStore::migrate(list)`, which runs
  each migration the database has not had, each in one transaction with its
  `user_version` bump. The list is the vault's (`vault::persist::MIGRATIONS`): version 2
  is the document model's tables, op log included (P1-02b); version 3 is the link-rewrite
  journal (P1-08c); version 4 is the agent's proposed edits, `ag_proposal` and `ag_hunk`
  (P3-06a, [agent-tools.md](agent-tools.md)), not behind the `agent` feature; the index
  adds none. The storage layer is handed the list, so it does
  not depend on the vault's tables.

### The op log: ordered writes and recovery

Every change to files is described in state before it happens. One shape for every
backend, so the path tested most is the path every platform uses:

```rust
// A row of op_log in state. The operations and rules are fixed here; P1-02a adds no field
// (a write's candidate is kept with the note's document, keyed by FileId).
pub(crate) enum FileOp {
    Write      { file_id: FileId, path: VaultPath, old_hash: Option<Hash>, new_hash: Hash },
    Rename     { file_id: FileId, from: VaultPath, to: VaultPath, hash: Hash },
    Remove     { file_id: FileId, path: VaultPath, old_hash: Hash },
    RenameDir  { from: VaultPath, to: VaultPath },
    RemoveDir  { path: VaultPath, files: Vec<(FileId, VaultPath, Hash)> },
}
```

1. **Commit to state:** the op-log entry, and for a write the document state that holds
   the new text. This is the only commit that must be durable before step 2.
2. **Change the file** through `Storage`. Keep the returned `FileStat`.
3. **Record the result:** the path map, the file's `{ hash, version, identity }`, and the
   op-log entry removed (the in-memory index follows in the after-change step). This does
   not need its own durable commit: it is folded into the next state transaction or a
   lazy flush, because recovery can redo it from the file alone. It takes effect in memory as soon as step 2 returns;
   only its commit may be lazy (P1-02b commits it at once).

Hashes are computed by the core over the bytes, never by storage: SHA-256, for notes and
attachments alike.

Temporary names: a move that has to go through a temporary name (two files swapping
paths) uses `.robsidian-move-<random>` in the file's own folder, through the op log like
any rename. That prefix belongs to the core; backends never create, remove or rename a
`.robsidian-move-` name on their own, and keep their own temporary files under `.rbs-`.

**Invariant:** no Yjs update leaves the device (sync outbox, P4-08) before the state
commit that holds it. A crash can then lose only what never left.

Recovery runs at open, before the scan, for each op-log entry left over. "Content" means
the bytes now at the path, hashed. The same recovery runs in session for an entry whose
step 3 commit failed after step 2 succeeded, before anything else touches the path
(document-model-impl-plan.md, "Diff review"). For an attachment, step 3 also holds the
entry's new `blob`; a new attachment's entry commits with step 1, and when its file never
arrived the entry is deleted.

`Write`:

| At `path` now | Meaning | Action |
|---|---|---|
| Content hash is `old_hash` (or nothing, when `old_hash` is `None`) | Crashed before step 2 | Write the file again from the document, then step 3 |
| Content hash is `new_hash` | Crashed before step 3 | Step 3 |
| Nothing, but `old_hash` was `Some` | The file was removed between steps, or a non-atomic backend lost it | Write the file again from the document, then step 3 |
| Anything else | An outside edit raced the write | Of the note's old base and the write's candidate (the state the new bytes were encoded from, kept with the document), take as the base the one whose text is nearer the file's by grapheme distance, a tie going to the candidate; merge the file into the document against it as an outside change, then write the result as a new op. The old base alone would double the text the core had just written (document-model.md, E25 c) |

`Rename`:

| `from` | `to` | Action |
|---|---|---|
| present, content hash is `hash` | missing | Crashed before step 2: rename again, then step 3 |
| missing | present, content hash is `hash` | Crashed before step 3: step 3, keeping `file_id` |
| present | present | `to` was made by someone else meanwhile: keep both; `from` keeps `file_id`; `to` is scanned as new |
| missing | missing or hash differs | Drop the entry; the scan handles what is there |

`Remove`:

| At `path` now | Action |
|---|---|
| Missing | Step 3 |
| Content hash is `old_hash` | Remove again, then step 3 |
| Anything else | Someone wrote a new file there: keep it, drop the entry, the scan adds it under a new id |

`RenameDir`: `from` missing and `to` present: step 3. `from` present and `to` missing:
rename again. Both present (a backend without `atomic_rename` stopped half way): move
the remaining entries listed in the path map one by one, then step 3.

`RemoveDir`: each listed file is handled as `Remove`; files the entry does not list are
kept, and the folder is removed only if it ends up empty. A folder deleted by the user
never takes a file the core did not know about with it.

Without the op log, a backend with no `identity` (SAF, the File System Access API) would
make a crashed rename look like a delete and a create, and the note would lose its
`FileId` and history. With it, the move is known.

### The colocated path on the web

When the `VaultConfig` came from `SqliteVault`, the three steps are one transaction:

```rust
let files = state.colocated_files().expect("from_sqlite");   // cheap clone, an Arc inside
state.write(move |tx| -> Result<FileStat> {
    let stat = files.write_in(tx, &path, &bytes, when, modified)?;   // fs_ rows
    docs::save(tx, file_id, &doc_state)?;                             // P1-02b
    path_map::record(tx, file_id, &path, hash, &stat)?;               // P1-02b
    Ok(stat)
}).await
```

No op-log entry is needed, because nothing can happen between the steps. The recovery
code still exists and is tested natively on `SqliteVault::memory` with the colocated
path switched off.

`SqliteStorage` keeps no state outside the database (no path cache; see
[Schema](#schema)), so a rolled-back `write_in` leaves nothing to undo.

## The `Storage` trait

Async model as in the core API note: object-safe, `BoxFuture`, `MaybeSend + MaybeSync`.

```rust
pub trait Storage: MaybeSend + MaybeSync + 'static {
    /// Fixed for the life of the handle.
    fn caps(&self) -> StorageCaps;

    /// `Ok(None)` when nothing is at `path`, also when a parent is a file.
    /// Follows no symlink.
    fn stat<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<Option<FileStat>, StorageError>>;

    /// The whole file. The core checks `stat.size` first and uses `read_range` for large
    /// files.
    fn read<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<Vec<u8>, StorageError>>;

    /// Replaces the file, or creates it, atomically. The parent folder must exist.
    fn write<'a>(&'a self, path: &'a VaultPath, data: Vec<u8>, when: WriteCondition)
        -> BoxFuture<'a, Result<FileStat, StorageError>>;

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

    /// Flushes, stops watching, releases locks and handles. Idempotent. Every later
    /// call fails with `Closed`.
    fn close(&self) -> BoxFuture<'_, Result<(), StorageError>>;

    // ---- With default implementations ----

    /// Up to `len` bytes from `offset`; shorter only at the end, empty past it.
    /// Default: `read`, then slice.
    fn read_range<'a>(&'a self, path: &'a VaultPath, offset: u64, len: u64)
        -> BoxFuture<'a, Result<Vec<u8>, StorageError>> { /* ... */ }

    /// A staged write for large files: chunks go out of sight and `commit` publishes them
    /// atomically. Dropping the writer discards it. Default: buffers in memory and calls
    /// `write` on commit (so it cannot set `modified`). The box is `+ 'a` so that the
    /// default writer can borrow the storage; a backend's own writer borrows nothing.
    fn create_writer<'a>(&'a self, path: &'a VaultPath, when: WriteCondition,
                         modified: Option<Timestamp>)
        -> BoxFuture<'a, Result<Box<dyn FileWriter + 'a>, StorageError>> { /* ... */ }

    /// Applies `ops` in order. All or nothing when `caps().atomic_batch`; otherwise it
    /// stops at the first failure. Default: one call per op, not atomic, and
    /// `BatchOp::Write`'s `modified` is not applied.
    fn batch<'a>(&'a self, ops: Vec<BatchOp>)
        -> BoxFuture<'a, Result<Vec<BatchResult>, BatchError>> { /* ... */ }

    /// Changes made by anyone. Default: `None`, and `caps().watch` is false.
    fn watch(&self) -> Option<BoxStream<'static, StorageEvent>> { None }

    /// Random access. Default: `Unsupported`, and `caps().random_access` is false.
    fn open_file<'a>(&'a self, path: &'a VaultPath, mode: OpenMode)
        -> BoxFuture<'a, Result<Box<dyn FileHandle>, StorageError>> { /* Unsupported */ }
}
```

Why each optional method is there:

| Method | Needed by | Without it |
|---|---|---|
| `read_range` | Large attachments out of the web worker (`ReadFileRange`), P4-09's chunked upload | A 500 MB video read whole into Wasm memory |
| `create_writer` | Chunked import (`WriteFileBegin`), P4-09's download | The same, on the way in |
| `batch` | Native and rencfs imports; one transaction per group where `atomic_batch` | One call per file; correct, slower |
| `watch` | Outside edits natively (P2-04) | Rescans on focus and on a timer |
| `open_file` | rencfs over a Robsidian backend (L-01) | rencfs rewrites whole files |

In P1-01b, `MemoryStorage` implements every method, `open_file` included, so the shape is
tested from the start. `SqliteStorage` overrides `read_range`, `create_writer` and
`batch`, and keeps the default `open_file`.

### Types

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind { File, Dir, Other }   // Other: a symlink, a device, a socket

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FileStat {
    pub kind: EntryKind,
    pub size: u64,                         // 0 for folders
    pub modified: Timestamp,               // ms since the Unix epoch
    /// Equal means unchanged. Unequal means it may have changed: hash it again.
    /// `None` when the backend cannot give one.
    pub version: Option<Version>,
    /// Stays the same through a rename by anyone. May change when a file is replaced.
    /// `None` when the backend cannot give one.
    pub identity: Option<FileIdentity>,
}

/// Opaque bytes, compared for equality only, stable across restarts so the core may
/// store them. Backends choose the length.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Version(Box<[u8]>);
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct FileIdentity(Box<[u8]>);

pub struct DirEntry { pub path: VaultPath, pub stat: FileStat }   // path as stored

pub enum WriteCondition {
    /// Write whatever is there, or create.
    Any,
    /// `AlreadyExists` if anything is at the path.
    CreateNew,
    /// Write only if the file still matches: `version` when both sides have one, else
    /// `size` and `modified`. A missing file or a mismatch fails with `Conflict`.
    Unchanged(FileStat),
}

pub enum BatchOp {
    /// `modified`: the file time to set, for imports; `None` means now.
    Write { path: VaultPath, data: Vec<u8>, when: WriteCondition, modified: Option<Timestamp> },
    Rename { from: VaultPath, to: VaultPath, overwrite: bool },
    RemoveFile { path: VaultPath },
    RemoveDir { path: VaultPath, recursive: bool },
    CreateDirAll { path: VaultPath },
}
pub enum BatchResult { Written(FileStat), Done }
pub struct BatchError { pub index: usize, pub applied: bool, pub error: StorageError }

pub trait FileWriter: MaybeSend {
    fn write<'a>(&'a mut self, chunk: &'a [u8]) -> BoxFuture<'a, Result<(), StorageError>>;
    /// Checks the condition and publishes the file atomically. `'static` for a writer
    /// that borrows nothing.
    fn commit<'s>(self: Box<Self>) -> BoxFuture<'s, Result<FileStat, StorageError>>
    where Self: 's;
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
    /// Afterwards, what was written survives a process kill (if `caps().durable`).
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

`Vec<u8>` is used for data, not `bytes::Bytes`: every backend produces a `Vec` (a SQLite
BLOB, `std::fs::read`), the worker boundary copies anyway, and rencfs gets no extra
dependency. A writer borrows nothing from the storage, so it can outlive the call.

### Semantics

The conformance suite checks each line.

| Call | Rule |
|---|---|
| any | Paths are compared exactly, or by `VaultPath::key` where `caps()` says the backend is insensitive |
| `stat` | `None` if nothing is there, including when a parent is a file. A symlink is `Other` and is never followed |
| `read` | `NotFound` if missing, `IsADirectory` on a folder. Bytes exactly as written |
| `write` | Atomic replace. `NotFound` if the parent is missing, `NotADirectory` if a parent is a file, `IsADirectory` if the path is a folder (`AlreadyExists` for `CreateNew`). Never creates parents. The returned `version` differs from every earlier one for this path. `NameTooLong` past `max_name_bytes` or `max_path_bytes` |
| `write` to a case variant | On an insensitive backend, writing `A.md` over `a.md` with `Any` leaves one entry with the new bytes; which spelling it keeps is not specified. The core writes with the stored spelling, so this only arises from outside |
| `create_writer` | The condition is checked at `commit`. Nothing is visible at the path or in `list` before `commit`. A dropped writer leaves nothing behind once the backend next opens |
| `rename` | `NotFound` if `from` or `to`'s parent is missing, `NotADirectory` if a file is in `to`'s parent path. `from == to` is a no-op. A case-only rename works on every backend. File onto file: replaced when `overwrite`, else `AlreadyExists`. Anything onto a folder, and a folder onto a file: `AlreadyExists`, whatever `overwrite`; folders are never merged. A folder into its own subtree: `InvalidPath`. Keeps `identity` and `version`. Atomic when `atomic_rename` |
| `remove_file` | `NotFound`, `IsADirectory` |
| `remove_dir` | `NotFound`, `NotADirectory`, `NotEmpty` when not recursive. Recursive removal is atomic with `atomic_batch` and may stop half way elsewhere |
| `create_dir_all` | Succeeds when the folder exists. `NotADirectory` if a file is in the way |
| `list` | Every entry, dot-files included. A backend's own temporary files never appear. `path` is the stored spelling. No order |
| `batch` | In order. With `atomic_batch`, a failure leaves nothing applied (`applied: false`); without it the ops before `index` stay (`applied: true`) |
| `watch` | Each call gets its own stream. Events are hints: coalesced, may include the core's own writes, arrive after the change. The core re-stats before acting. `Rescan` on overflow |
| cancellation | A dropped `write`, `rename` or `batch` future leaves the old state or the new, never a mix |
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
    /// A change survives a kill of the process once its future resolves. (Power loss is
    /// a stronger promise that no flag makes.)
    pub durable: bool,
    /// `watch` returns a stream.
    pub watch: bool,
    /// Something other than this handle can change the files. If true and `watch` is
    /// false, the core rescans on focus and on a timer.
    pub external_writers: bool,
    /// `a.md` and `A.md` can both exist.
    pub case_sensitive: bool,
    /// The NFC and NFD spellings of a name are different files.
    pub normalization_sensitive: bool,
    /// `open_file` works.
    pub random_access: bool,
    /// Data outlives the process.
    pub persistent: bool,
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
| `case_sensitive` | configurable | yes | probed | no | yes |
| `normalization_sensitive` | configurable | yes | probed | no | yes |
| `random_access` | yes | no (L-01 may add it) | no (L-01 may add it) | no | yes, if its backend has it |
| `persistent` | no | yes | yes | yes | yes |
| `max_name_bytes` | 255 | 255 | 255 | 255 | 255 |
| `max_path_bytes` | 1024 | 1024 | from the OS and the root | 1024 | 1024 |

`encrypted_at_rest` is not a v1 flag; L-01 adds it to both shapes when locked vaults
arrive.

A backend that cannot make `write` atomic (SAF, where a document cannot be replaced in
one step) writes a sibling temp file and swaps it in, so the file may be missing for a
moment but is never torn. The `Write` recovery table covers a missing file.

`StorageCaps` crosses the W, T and U boundaries inside `VaultInfo`. Its TypeScript shape
becomes `{ atomicWrite, atomicRename, atomicBatch, durable, watch, externalWriters,
caseSensitive, normalizationSensitive, randomAccess, persistent: boolean, maxNameBytes,
maxPathBytes: number }`. `FileStat`, `Version` and `FileIdentity` do not cross.

## Path rules

`Storage` takes `VaultPath`, so every rule `VaultPath::new` checks holds before a backend
sees a path: relative, `/`-separated, no empty, `.` or `..` segment, no `\0`, no `\`,
valid UTF-8. On top of that:

- **Names are kept exactly on every backend.** No backend changes case, Unicode
  normalization, line endings or bytes. A backend that normalizes underneath (HFS+ stores
  NFD) reports what it stores, and the core records that spelling.
- **Collisions.** The core, on every backend and whatever its flags, refuses to create a
  file or folder, or rename into a name, whose `VaultPath::key` (NFC plus case folding)
  equals a sibling's: `invalid`/`nameCollision`. So a vault made in Robsidian always
  exports cleanly to macOS and Windows.
- **Collisions from outside are kept.** A vault from Linux with `A.md` and `a.md`, an
  import, or a sync from such a device keeps both. The core flags them with a `Warning`
  and in `portability()`. An import never drops a file.
- **Sensitivity is still a capability**, because native folders differ: an insensitive
  backend finds `Notes/Á.md` under any spelling with the same key, and refuses a second
  entry itself.
- **Lengths.** One segment is at most 255 UTF-8 bytes everywhere: the ext4 limit, and 255
  UTF-8 bytes are never more than 255 UTF-16 units (the APFS, HFS+ and NTFS limit). Paths
  are at most `max_path_bytes`; natively that is the OS limit minus the root's length
  (4,096 on Linux, 1,024 on macOS; on Windows the backend uses `\\?\` paths, so about
  32,000, and `portability()` warns past 260 characters). The core checks before it
  creates anything, so the user sees `invalid`/`nameTooLong`, not an I/O error.
- **Names a backend cannot store** (a Windows reserved name, `:` on Windows, a trailing
  dot or space) fail with `InvalidPath`. Elsewhere they are stored, and `portability()`
  warns before the app creates one.
- **Symlinks** are `Other` and never followed, so the core cannot loop or leave the vault
  root. The scan skips them with a warning.
- **Temporary files** a backend makes are its own: dot-prefixed, left out of `list`,
  removed at the next open.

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
    NotFound, AlreadyExists,
    Conflict,          // a WriteCondition failed
    NotADirectory, IsADirectory, NotEmpty,
    InvalidPath, NameTooLong,
    PermissionDenied,  // the OS refused this file
    PermissionLost,    // a grant was revoked (SAF tree, File System Access handle)
    ReadOnly,          // the store or filesystem is read-only
    QuotaExceeded,     // the browser's quota for the origin
    NoSpace,           // the disk is full
    Locked,            // another program holds this file (a Windows sharing violation)
    Busy,              // another process or tab holds the whole store
    Unsupported,       // the capability is off, or the platform lacks the API
    Closed,            // after close()
    Corrupt,           // the backend's own data is damaged, or a ciphertext failed to verify
    Io,                // anything else
}

impl Display for StorageError { /* the kind only, e.g. "storage: not found" */ }
impl StorageError {
    pub fn new(kind: StorageErrorKind) -> Self;
    pub fn with_source(kind: StorageErrorKind, source: impl Into<BoxError>) -> Self;
    pub fn is_retryable(&self) -> bool;   // Locked, Busy, Io
}
```

A struct with a kind, so backends add sources without new variants and rencfs can
mirror it field for field. `Display` holds the kind only. A source may hold a path (a
`notify` error does), so it reaches the user only as the sensitive `detail` of
`CoreError`.

Mapping into the core's `Error`, in one `From` impl. `target` is filled in by the core,
which knows the path and the `FileId`.

| `StorageErrorKind` | `ErrorKind` / `ErrorCode` |
|---|---|
| `NotFound` | `notFound` / `file` or `folder` |
| `AlreadyExists` | `alreadyExists` / `file` or `folder` |
| `Conflict` | `conflict` / `changedInStorage` |
| `NotADirectory`, `IsADirectory`, `NotEmpty` | `invalid` / `notADirectory`, `isADirectory`, `notEmpty` |
| `InvalidPath`, `NameTooLong` | `invalid` / `pathRejected`, `nameTooLong` |
| `PermissionDenied` | `denied` / `permissionDenied` |
| `PermissionLost` | `denied` / `permissionLost` |
| `ReadOnly` | `denied` / `readOnlyVault` |
| `QuotaExceeded`, `NoSpace`, `Locked`, `Io` | `storage` / `quotaExceeded`, `noSpace`, `locked`, `io` |
| `Busy` | `busy` / `vaultInUse` |
| `Unsupported` | `unsupported` / `capability` |
| `Closed` | `closed` / `vaultClosed` |
| `Corrupt` | `corrupt` / `stateStore` |

Codes in this table that the core API's code list lacks are listed in [Changes to the
core API sketch](#changes-to-the-core-api-sketch).

Each backend maps its own errors in one place:

| Source | Mapping |
|---|---|
| `std::io::ErrorKind` | `NotFound`, `AlreadyExists`, `NotADirectory`, `IsADirectory`, `DirectoryNotEmpty` (to `NotEmpty`), `InvalidFilename` (to `InvalidPath`), `PermissionDenied`, `ReadOnlyFilesystem` (to `ReadOnly`), `StorageFull` (to `NoSpace`), `QuotaExceeded`, `FileTooLarge` (to `NoSpace`); Windows `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION` to `Locked`; the rest to `Io` |
| SQLite | `SQLITE_FULL` to `QuotaExceeded` on the web and `NoSpace` natively; `SQLITE_BUSY`, `SQLITE_LOCKED` to `Busy`; `SQLITE_CORRUPT`, `SQLITE_NOTADB` to `Corrupt`; `SQLITE_READONLY` to `ReadOnly`; the rest to `Io` |
| OPFS (`DOMException`) | `NoModificationAllowedError` (handle held elsewhere) and `InvalidStateError` to `Busy`; `QuotaExceededError` to `QuotaExceeded`; `NotAllowedError` and `SecurityError` to `PermissionDenied`; `NotFoundError` to `NotFound`; a missing `createSyncAccessHandle` or `getDirectory` to `Unsupported`; the rest to `Io`, with the message as a string source |
| sahpool (`OpfsSAHError`) | `NotSupported` to `Unsupported`; `Busy`, `FileInUse`, `FilesInUse`, `DirectoryInUse` to `Busy`; `InvalidHeader`, `DuplicateFilename`, `NeedsRecovery` to `Corrupt`; `Opfs` by its `DOMException` as above; the rest to `Io`. Opening a database whose `vault_id` is another vault's is `Corrupt`; a newer `user_version` is `Unsupported` |
| SAF, File System Access | A revoked or expired grant to `PermissionLost` |

## The memory backend

`MemoryStorage`, in the core, always built. Every core test that is not about a real
backend runs on it.

- A tree of nodes behind a `std::sync::Mutex` that is never held across an `.await`.
  Each call does its work synchronously inside its future, so every operation and batch
  is atomic.
- Built with `MemoryStorage::new(env, MemoryOptions { case_sensitive,
  normalization_sensitive, watch, external_writers, max_name_bytes, max_path_bytes })`
  and `MemoryStorage::like(env, caps)`, which copies another backend's flags. Core tests
  run once per flavour that matters: like the browser, like macOS, like Linux.
- `modified` from `Env::now`, `version` and `identity` from counters, so runs under
  `ManualEnv` are deterministic.
- Implements every method, `open_file` included.
- `reopen()` returns a new handle on the same tree, standing in for a restart.

With the `test-util` feature it also has:

| Tool | For |
|---|---|
| `outside()` | A second handle whose calls count as outside changes: logged with `outside: true` and, with `watch`, seen by every watcher (a watcher sees every handle's changes, as events are hints). Tests of the P1-02a diff-in rule |
| `fail_next(op, kind)`, `fail_after(n, kind)` | Error paths: quota, busy, I/O in the middle of a scan. Each fires once; `fail_after` counts calls of any kind |
| `crash_after(n)` | After `n` more changing calls the process "dies": that call and every later call on any handle fails with `Io` and changes nothing, until `reopen()`. Drives the op-log recovery tables at every step |
| `crash_point(Some(point))` | Shares a `CrashPoint` with a `StateStore` (below), so one count of changing calls covers both stores: a crash stops file calls and state transactions alike (P1-02b) |
| `latency(op, duration)` | Slow storage, through `Env::sleep` |
| `ops()`, `clear_ops()` | The log of calls (`OpKind`, path, outside or not), to assert that an edit wrote one file and nothing else |

`StateStore` has matching tools under `test-util` (P1-02b): `crash_point(Some(point))`,
where each write transaction is one changing call and reads fail too after the crash;
`fail_writes(n)`, where the next `n` write transactions fail with `Io` and change nothing;
and `clear_faults()`, the restart.

## The browser backend

### What the finding supports

P0-S1 measured, on Chromium: commits of about 2.4 ms, bulk inserts of 33,000 to 46,000
rows a second, open in 40 to 90 ms whatever the size, no committed batch lost under
`SIGKILL`, and an uncommitted transaction rolled back. Two tabs cannot both open the
pool; a Web Lock leader with forwarding works, with takeover in 60 to 94 ms. Firefox and
Safari were not measured.

### Decision: a file table in SQLite, not raw OPFS files

A browser has no folder the user or Obsidian can open, so the vault is stored in the form
that suits the app and leaves through export.

| | File table in the vault's SQLite database | Raw files in OPFS |
|---|---|---|
| A note write with its state | One transaction | Separate writes, always through the op log |
| Crash safety | Measured in P0-S1 | Not measured; `createWritable` swaps on close, sync access handles do not |
| Folder rename | One `UPDATE` of one row | `FileSystemHandle.move` per entry, not atomic for folders, not in every browser |
| Listing 5,000 entries | One indexed query | Async iteration per folder, one promise per entry |
| Other tabs | The leader owns the database | The async OPFS API lets any tab write |
| Names | Any `VaultPath`, stored exactly | OPFS refuses some names, and its rules differ by browser |
| Visible to the user | No; export is the way out | No: OPFS is private to the origin either way |

The file table wins on every line that matters to data. The one thing raw files might
give, files someone could see, OPFS does not give either.

### Schema

In the vault database, next to the state tables. Set once, when the database is created:

```sql
PRAGMA page_size = 16384;             -- before the first table (P1-15c; was 4096)
PRAGMA auto_vacuum = INCREMENTAL;     -- before the first table; incremental_vacuum runs when idle
```

On every open:

```sql
PRAGMA journal_mode = DELETE;         -- WAL is not available on sahpool
PRAGMA synchronous = FULL;
PRAGMA foreign_keys = ON;
PRAGMA temp_store = MEMORY;
PRAGMA locking_mode = EXCLUSIVE;      -- the browser only (P1-15a); natively the reader needs WAL
PRAGMA cache_size = -4096;            -- the browser only (P1-15c): a page cache of 4 MB
```

Without `locking_mode = EXCLUSIVE`, every statement outside an explicit transaction is a
transaction of its own on sahpool: it takes the lock, reads the header again and drops the
cache's validity, about a millisecond each. With it, the journal is kept after each commit
with a zeroed header instead of being deleted and created again; a zeroed header is not a
hot journal, so recovery is as with `DELETE`. Nothing else can open the file: the pool's
sync access handles are exclusive, and the vault's Web Lock keeps other tabs out.

```sql
-- One row per file or folder. The root is the row with id 1 and no parent.
CREATE TABLE fs_entry (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,   -- the FileIdentity; never reused
  parent    INTEGER REFERENCES fs_entry(id),     -- NULL for the root and for staging rows
  name      TEXT NOT NULL,                       -- stored spelling, exactly as given
  name_key  TEXT NOT NULL,                       -- VaultPath::key of the name
  kind      INTEGER NOT NULL,                    -- 1 file, 2 folder, 3 staging (never listed)
  size      INTEGER NOT NULL DEFAULT 0,
  modified  INTEGER NOT NULL,                    -- ms since the epoch
  version   INTEGER NOT NULL,                    -- from fs_meta.next_version, never reused
  UNIQUE (parent, name)
);
CREATE INDEX fs_entry_key ON fs_entry (parent, name_key);   -- collision checks, lookups

-- Content in chunks of 256 KiB. A note is usually one row. Bytes exactly as written.
-- A rowid table (P1-15c): a row is kept in its table page up to almost a page.
CREATE TABLE fs_chunk (
  entry  INTEGER NOT NULL REFERENCES fs_entry(id) ON DELETE CASCADE,
  seq    INTEGER NOT NULL,
  data   BLOB NOT NULL,
  UNIQUE (entry, seq)
);

-- next_version; unicode_version and case_fold_version of name_key (see below)
CREATE TABLE fs_meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;
```

- **A tree by parent id.** A folder rename touches one row; `identity` is the row id,
  which a rename keeps and `AUTOINCREMENT` never hands out again.
- **Exact names.** `UNIQUE (parent, name)` makes the store case- and
  normalization-sensitive, like Linux. `name_key` has a plain index, used by the core's
  collision check and by key lookups.
- **`name_key` follows a Unicode version.** `fs_meta` records the Unicode version of the
  normalization and case-folding tables that computed the keys. When a new core ships
  newer tables, it recomputes every `name_key` in one transaction at open.
- **Content is BLOB, never TEXT**, so a BOM, CRLF, invalid UTF-8 in an attachment and
  trailing bytes come back unchanged, and export changes no bytes.
- **Chunks** are rows of a rowid table with a unique index on `(entry, seq)`, on 16 KB
  pages (P1-15c). A note of a few KB is one row kept in a table page beside others, so the
  database stays within 1.3 times its files. A `WITHOUT ROWID` table keeps only about a
  quarter of a page of a row in the B-tree and moves the rest of a note to an overflow
  page of its own, which made the database 1.74 times its files on 4 KB pages (P1-16b).
  A vault made before P1-15c keeps that layout: the statements are the same for both, so
  it opens and works unchanged and is not migrated ([Changes made by
  P1-15c](#changes-made-by-p1-15c)).
- **Chunks** keep large attachments within SQLite's 1 GB BLOB limit and out of Wasm
  memory: `read_range` reads only the chunks it needs, and a staged writer appends chunks
  in transactions of a few MB under a staging row, then `commit` moves them onto the
  target in one transaction. Staging rows left over are deleted at open.
- **`version`** comes from a counter in `fs_meta` that only grows, so `Unchanged`
  compares exactly.
- **A write** is one transaction: check the condition, delete the old chunks, insert the
  new ones, update the row.
- **A recursive folder delete** is an explicit recursive CTE that collects the subtree,
  then deletes chunks and rows, in one transaction. It does not lean on cascades through
  the tree.
- **Lookups** walk the segments by `(parent, name)` with cached prepared statements on the
  `UNIQUE (parent, name)` index. P1-01b built no path-to-id cache, so nothing has to be
  undone on rollback; P1-16b adds one, updated after commit, only if the budgets need it.
  A recursive `list` is one recursive CTE.
- **Plans do not depend on bound values** (P5-09h). Every connection (in memory, OPFS, and
  natively the writer and the reader) is opened with SQLite's query planner stability
  guarantee, `SQLITE_DBCONFIG_ENABLE_QPSG`. Without it, a statement whose plan looked at a
  bound value was prepared again at every run, because rusqlite clears the bindings of each
  statement it returns to its cache: the read of a file's chunks (`fs_chunk WHERE entry = ?1
  ... ORDER BY seq`) was one of them. What the guarantee costs, and the numbers:
  [performance.md, Statements prepared once (P5-09h)](performance.md#statements-prepared-once-p5-09h).
- **`fs_meta`** holds `next_version`, `name_key_unicode` (the normalization and
  case-folding table versions) and `vault_id`. A new database has `PRAGMA user_version`
  1; the vault migrates it to 2 at open (see [`StateStore`](#statestore)).

`SqliteStorage` builds on every target. Natively it runs on an in-memory or temporary
database, which tests the schema and the colocated transaction without a browser.

### Opening a vault in a tab

`StorageSpec::Browser { vault_id }` resolves in the worker, with the names the core API
note fixes:

1. Ask for the Web Lock `robsidian-vault-<VaultId>`. It has no protocol version: the
   pool files are shared by every app version, so one lock must guard them. The holder is
   the leader; the others are followers and queue for it.
2. The leader checks that OPFS sync access handles exist. In a browser or mode without
   them (some private windows), opening fails with `unsupported`/`capability`, and the UI
   says that vaults cannot be stored in this browser. It does not fall back to a memory
   vault on its own (P1-15a): notes typed there would be lost at the next reload without
   warning. The in-memory sample vault stays an explicit choice, labelled "nothing is
   saved".
3. The leader installs a sahpool VFS named `rbs-<VaultId>` on the OPFS directory
   `robsidian/<VaultId>/` with an initial capacity of 8 (the database and its journal
   need two slots, the agent's run log three of its own, the rest is headroom), and opens
   `vault.sqlite3`. The pool holds two databases: `vault.sqlite3` and, once the agent
   runs, `agent.sqlite3` (`agent::log::open_browser`, [agent-loop.md](agent-loop.md#the-log)),
   a second connection on the same VFS; a pool made with 6 slots grows to 8 at its next
   open. One pool per vault
   lets two tabs lead two vaults. Steps 2 to 4 are `SqliteVault::open_browser`; steps 1
   and 5 are the worker's, so `open_browser` assumes its caller holds the lock. A pool
   paused by `close` is resumed by the next `open_browser` in the same worker. A worker
   that deleted a vault's directory keeps that vault's paused pool registered (removing
   it is `unsafe` in `sqlite-wasm-vfs`), so it cannot reopen that `VaultId`; ids are never
   reused.
4. It applies the pragmas, checks `PRAGMA user_version` (refusing a newer one), migrates
   if needed, recomputes `name_key` if the Unicode version changed, deletes staging rows,
   and returns the `SqliteVault`.
5. Followers talk to the leader on the BroadcastChannel
   `robsidian-v<PROTOCOL_VERSION>-vault-<VaultId>`, and every tab watches the
   version-free control channel `robsidian-control-<VaultId>`, as the core API note
   describes.

The relay is at the worker protocol, not at the storage trait: two tabs editing one note
are two document sessions on one core, so they converge through Yjs; there is one index
and one scan; storage has one writer, needs no watch, and its conditions are exact.

When the leader goes, a new epoch starts. What clients resend and what fails with
`interrupted`/`leaderChanged` is the Epochs rule of the core API note; storage adds nothing
to it. A write the old leader committed is in the database; one it had not committed is
not, and its client was told `leaderChanged`.

The UI thread calls `navigator.storage.persist()` when a vault is created (it is not
available in workers) and shows `navigator.storage.estimate()` in settings. A `PRAGMA
quick_check` runs in the background after `Ready`, not during open; a failure is a
`Warning` that offers an export.

Data in OPFS is not encrypted at rest, as files on a desktop disk are not. Locked vaults
(L-01) answer both.

### Crash safety in the browser

Built and measured by P1-15a. What a killed tab (a renderer crash, a closed tab, the whole
browser killed) loses, and why no more:

| Step | Where an edit is | Lost at a kill? |
|---|---|---|
| A keystroke changes the editor's `Y.Doc` | the page | Yes, until it is sent |
| The update is posted to the worker, in the same task (edits of one task merged) | in transit | Yes, until the worker commits it |
| `applyUpdate` waits its turn: one session's updates in a strict FIFO; the one that gets the turn applies every update waiting, merged, in one commit | the worker | Yes, until the commit |
| The commit: the update in the note's document state (`dm_tail`), one SQLite transaction, `synchronous = FULL` | OPFS | No: SQLite rolls back an unfinished transaction from its journal at the next open |
| The debounced write of the `.md` file (`write_debounce_ms`), colocated with the document's state | OPFS | No: a note whose document has updates its file lacks is loaded as dirty at open, and the scan arms the same flush |

So the loss window is the time from a keystroke to the end of the group commit that holds
it: one post, at most the commit before its own, and its own. The editor never waits for
an answer before sending the next edit, so a slow reply (Chromium runs the page's message
tasks after pending input) cannot hold edits in the page, and the group commit keeps the
worker from falling behind the keyboard. A `pagehide` flush would add nothing: nothing
waits in the page, and a worker is terminated with its document, so a message posted
during `pagehide` may never be read.

The index is not in OPFS: it is rebuilt from the documents at every open, after the scan
([index.md](index.md)), which is the "index rebuild on load" of P1-15a.

Measured with `apps/web/e2e/vault-kill.mjs` in Chromium on a profile directory, seed 4242,
106 kills while typing and 20 inside a commit:

| | Before P1-15a | After |
|---|---|---|
| Typing at about 25 ms a key, renderer killed (50 kills): oldest lost key, acknowledged by the page before the kill by | 107 ms | none: only keys acknowledged after the kill was sent were lost |
| Typing at machine speed, about 4 ms a key (50 kills) | 365 ms | 61 ms |
| Keys lost over the 106 kills | 992 | 74 |
| Whole browser killed (SIGKILL of its process tree), 0 to 25 ms a key | not measured | 58 ms at most in 8 kills |
| Killed inside a commit (the worker held between two OPFS writes of one transaction) | the vault opens, the text is a prefix of what was typed | the same |

On an idle disk every lost key was younger than 62 ms. The window is the commit in
progress plus the edit's own commit, so it follows the device's storage latency: on a
disk shared with other builds, one run of the check lost a key acknowledged 237 ms
before the kill, while one commit's OPFS writes stalled.

The check asserts 500 ms, the `write_debounce_ms` bound this note promised before P1-15a
measured it: a key the page acknowledged more than 500 ms before the kill is never lost.
"The last keystrokes" of the row are, measured, those of the last 60 ms on an idle disk,
one or two keys for a fast typist, and at most those of the last 500 ms when storage
stalls. `E2E_LOSS_WINDOW_MS` tightens the check on a quiet machine.

### Export and import

JS handles (`File`, `Blob`, `FileSystemHandle`) never cross the worker boundary in v1.
Data crosses as bytes, through requests this note asks P0-05a to add:

| Request | Reply | For |
|---|---|---|
| `ListFiles { dir: Option<VaultPath>, recursive: bool }` | `{ entries: { path, kind, size, modified }[] }` | Export: every file, tracked or not (`.obsidian/` has no `FileId`) |
| `ReadFileRange { path, offset, len }` | `Bytes` | Export of any file, in ranges of a few MB |
| `ReadFiles { reads: [{ path, offset, len }] }` (P5-09g) | `FileBatch { results: [{ len, error }], bytes }` | Export of small files, many to a request: served in order up to 2 MB of `len` and 512 reads, the rest asked again; an error is per entry |
| `WriteFile { path, bytes, overwrite, modified: Timestamp \| null }` | `FileEntry` | Import of small files, keeping their time |
| `WriteFileBegin { path, overwrite, modified }` | `{ upload: UploadId }` | Import of a large file onto `create_writer` |
| `WriteFileChunk { upload, bytes }`, `WriteFileCommit { upload }`, `WriteFileAbort { upload }` | `Unit`, `FileEntry`, `Unit` | The same |

An upload is per epoch: after a leader change it fails with `interrupted`/`leaderChanged`
and the UI starts it again.

- **Export** (P1-15b): the UI lists with `ListFiles`, reads each file with
  `ReadFileRange`, and writes a zip in the UI thread (or, on Chromium, into a folder the
  user picks with `showDirectoryPicker`). Bytes are as stored, empty folders become
  folder entries, and `modified` becomes each entry's time. A zip holds names that differ
  only in case. A folder export to a case-insensitive target warns first and gives the
  second and later colliding names a deterministic suffix (` (2)`, ` (3)`, in path order,
  before the extension).
- **Import**: the UI reads a zip, a folder chosen with `<input webkitdirectory>`, or
  dropped files, and sends `WriteFile` (or the chunked requests above a few MB) with
  each file's time. The core writes them through the colocated path, one state
  transaction per few hundred files, yielding between transactions.

### Later and optional: a real folder through the File System Access API

On Chromium, `showDirectoryPicker` gives a handle to a real local folder, which could be
a `files` backend so the web app edits a folder Obsidian also opens. It is not in v1:

- It needs one exception to the no-JS-handle rule: the directory handle is posted to the
  worker once at open and kept in IndexedDB, and permission is asked again each session.
  A revoked grant is `PermissionLost`.
- Its flags would be `atomic_write` yes (`createWritable` swaps on close),
  `atomic_rename` no, `atomic_batch` no, `external_writers` yes, `watch` no until
  `FileSystemObserver` ships widely (so the core rescans on focus), `version` none (only
  `lastModified`), `identity` none.
- State stays in OPFS, so it runs with `VaultConfig::new` and the op log.

A row after v1 can add it with no change to the trait.

## The vault registry

The list of vaults on a device, readable before any vault is open and by a tab that
leads no vault.

**Web.** An IndexedDB database `robsidian-registry`, object store `vaults`, keyed by
`VaultId`: `{ vaultId, name, createdAt, lastOpenedAt, status: "creating" | "ready" |
"deleting" }`. Any tab and any worker reads it without a lock. Changes are made under the
short Web Lock `robsidian-registry`. IndexedDB rather than an OPFS file, because it is
transactional, readable from the page and the worker alike, and needs no sync access
handle.

| Request | Steps |
|---|---|
| `ListVaults` | Read the store; leave out `creating` and `deleting` rows |
| `CreateVault { name }` | Mint the `VaultId`. Under the registry lock add a `creating` row. Take the vault lock, open the pool and create the database (schema, `VaultId` in `fs_meta`). Under the registry lock mark it `ready`. The creating tab is the leader |
| `DeleteVault { vaultId }` | Ask for the vault lock with `ifAvailable`. If another tab holds it, fail with `busy`/`vaultInUse`: the vault is open there. Otherwise mark the row `deleting`, remove the OPFS directory `robsidian/<VaultId>/` recursively (no pool is installed, so no handle is open), delete the row, release the locks. The UI clears its `localStorage` keys for the vault |

At start, a tab that finds a `creating` or `deleting` row whose vault lock is free
finishes the delete. A vault that crashed while being created was empty.

**Native.** `<app data>/registry.json`, written atomically (temp file and rename) under
an OS lock on `<app data>/registry.lock`: `{ vaultId, folder, name, lastOpenedAt }` per
vault, where `folder` is the canonical path. Opening a folder looks it up by `folder`;
a folder seen for the first time gets a new `VaultId`. `DeleteVault` natively removes
the vault from the list and deletes `<app data>/vaults/<VaultId>/` under its
`state.lock`. It never touches the user's folder.

Android keeps the same file in its app data, with the SAF tree URI in place of `folder`.

## The native backend (sketch for P2-04)

`FsStorage`, feature `fs`, native only. `FsStorage::open(root, env)`.

- **Blocking I/O** runs on `Env::spawn_blocking`. No crate with its own thread pool.
- **Paths**: `root` is canonicalized once. A `VaultPath` maps to `root` joined with its
  segments; on Windows with `\` and a `\\?\` prefix. `symlink_metadata` everywhere, so
  nothing is followed.
- **Atomic write**: a temp file `.rbs-<random>.tmp` in the same folder, written,
  `fsync`ed, renamed over the target, then the folder `fsync`ed (not on Windows). The
  name starts with a dot, so Obsidian and the core ignore it if it is ever seen.
  `O_TMPFILE` is not used: `linkat` cannot replace an existing file, so it would only
  help creates. `atomic-write-file` (0.3.1, which rencfs uses) is a candidate if P2-04
  finds it does exactly this on Windows too. Permission bits are copied to the new file;
  extended attributes and hard links are not kept, as with most editors.
- **No-replace rename** uses `renameat2(RENAME_NOREPLACE)` on Linux,
  `renamex_np(RENAME_EXCL)` on macOS and `MoveFileExW` without
  `MOVEFILE_REPLACE_EXISTING` on Windows, so `overwrite: false` has no race.
- **`Unchanged`** is checked by `stat` just before the rename. A program that writes in
  the microseconds between is overwritten; the watcher then reports a change whose
  version is ours, and nothing is diffed. Every desktop editor has this window.
- **`version`**: size, mtime and ctime in nanoseconds, and the inode (Unix); size,
  `LastWriteTime`, `ChangeTime` and the file index (Windows). The ctime catches a tool
  that restores an old mtime. Equal means unchanged; unequal means hash again.
- **`identity`**: device and inode (Unix); volume serial and file index (Windows). Our own
  atomic writes change it, so the core records the identity each write returns.
- **Moves made outside the app**: a path gone and a new path with the same `identity`,
  the same size and the same mtime is a candidate move, confirmed by the content hash.
  Where `identity` is missing, the same content hash alone pairs them (P1-02a decides how
  to break ties).
- **Case and normalization** are probed without writing into the vault: stat the root
  through its own name with the case of its letters swapped and compare identities;
  where the name has no letters, use the platform default (insensitive on macOS and
  Windows, sensitive on Linux). Normalization the same way with an NFD spelling.
- **Watching** through `notify` 9.0.0 with the matching `notify-debouncer-full` release
  (0.8.0 was the latest on 2 December 2026), which tracks renames by file id. Events for
  the backend's temp names are dropped. An overflow or a watcher error gives `Rescan`.
- **Durability** means surviving a process kill: `fsync` of the file and its folder.
  macOS `fsync` does not flush the drive cache; `F_FULLFSYNC` costs tens of
  milliseconds a write, so it is an optional setting, off by default.

## Conformance suite

### Shape

```rust
// robsidian_core::storage::conformance, feature `test-util`.
pub trait Fixture: MaybeSend + MaybeSync {
    fn storage(&self) -> Arc<dyn Storage>;
    /// Closes the handle and opens a fresh one on the same data, which becomes
    /// storage(); None if the backend cannot be reopened.
    fn reopen(&self) -> BoxFuture<'_, Option<Arc<dyn Storage>>>;
    /// A second writer the storage counts as outside, or None.
    fn outside(&self) -> Option<Arc<dyn Storage>>;
    /// Waits for watch events of changes already made. Default: nothing.
    fn settle(&self) -> BoxFuture<'_, ()> { /* ... */ }
    /// Releases a temporary folder or OPFS directory. Default: nothing.
    fn cleanup(&self) -> BoxFuture<'_, ()> { /* ... */ }
}

pub type Case = for<'a> fn(&'a dyn Fixture) -> BoxFuture<'a, Outcome>;
pub enum Outcome { Pass, Skip(&'static str) /* a capability is off */, Fail(String) }
pub const CASES: &[(&str, Case)] = &[ /* 44 cases */ ];

// One #[test] natively, one #[wasm_bindgen_test] in Wasm, per case; the second argument
// is a future of a fixture, evaluated once per case:
storage_conformance!(memory_like_browser, async { MemoryFixture::like(env(), caps) });
storage_conformance!(opfs, BrowserFixture::new(env()));   // Wasm
```

- Each case is a plain async function using only the trait and the fixture. It returns
  `Skip` only for a capability that is off; required behaviour never skips. The cases
  use no other Robsidian type, so E-07b can copy the file into rencfs.
- The macro makes one test per case, so a failure names the case.
- Natively on `futures-executor` (0.3.34, re-exported as `conformance::block_on` under
  `test-util`), with a test `Env` whose `spawn_blocking` uses a plain thread. No tokio.
  `cargo test -p robsidian-core` runs it (`tests/storage_conformance.rs`).
- In Wasm, `wasm-bindgen-test` (0.3.80) with `run_in_dedicated_worker`, because sahpool
  needs a dedicated worker. Each test opens a vault with a random `VaultId` and removes
  its OPFS directory at the end (`tests/storage_browser.rs`).
- The browser is driven by `scripts/test-wasm-browser.sh`: `wasm-bindgen-test-runner`
  (0.2.130) serves the test page in its no-headless mode and
  `scripts/wasm-test-runner.mjs` opens it in Playwright's headless Chromium, waits for
  the summary and exits with the result. Plain WebDriver works too where a chromedriver
  matching the installed Chrome exists; the harness avoids needing one, and
  `BROWSER=firefox` or `webkit` picks another Playwright browser.

### What it covers

| Group | Cases |
|---|---|
| Bytes | Empty file; 1 byte; 10 MB; every byte value; CRLF, a BOM and invalid UTF-8 unchanged; `read_range` inside, across chunk edges, at and past the end |
| Write conditions | `CreateNew` on an existing file; `Unchanged` with a stale stat; two same-size writes in one millisecond give different versions and the stale condition fails; `Unchanged` on a deleted file is `Conflict` |
| Atomicity | A reader polled during a 10 MB write sees old or new bytes only; a dropped `write` future leaves old or new; a dropped writer leaves nothing in `list` after `reopen` |
| Names | NFC and NFD names round-trip as stored; a case-only rename; on a sensitive backend `a.md` and `A.md` coexist; on an insensitive one key lookups work and a second key is refused; length limits from `caps()`; dot-files, spaces, emoji |
| Rename | File; file over file with and without `overwrite`; folder with a subtree, entries keep `identity`; onto an existing folder; into its own subtree; missing parent |
| Remove and folders | `remove_file` on a folder; `remove_dir` not empty; recursive; `create_dir_all` over a file and twice; `stat` under a file is `None` |
| List | One level and recursive agree; kinds; stored spellings; no backend temp files after many writes |
| Batch | Order kept; with `atomic_batch` a failing third op leaves nothing; without it `applied` and `index` are right; `modified` is kept |
| Watch | With `watch` and an `outside()` writer: `Changed`, `Removed` and a rename (as `Renamed` or a remove and a change) within the budget |
| Persistence | With `persistent`: data, versions and identities survive `reopen` |
| Errors | Each kind on its trigger; `Display` of every error holds no part of a path (the paths carry a marker string the test looks for) |
| Close | Calls after `close` fail with `Closed`; `close` twice is fine |

Plus a **differential test** (`conformance::differential`): seeded random sequences of
operations (single calls, batches, `stat`, `read`, one-level `list`) against the backend
and against `MemoryStorage::like(backend.caps())`; every result must agree, and after
each step so must `list` and `read` of everything, apart from `version`, `identity` and
`modified`. The seed drives a SplitMix64 generator in the suite, not `proptest`, so the
same code runs in the browser; a failing seed is printed with its step and replays, but
is not shrunk. Natively 500 seeds of 40 steps on `SqliteStorage` in memory and on
`MemoryStorage` like macOS, 50 on a SQLite file; in the browser 50 on OPFS.

The op-log recovery tables are tested in the core, not in this suite: `crash_after(n)`
on `MemoryStorage` for every `n` across each operation, with and without `identity`.

### Where it runs

| Backend | Natively | Browser | Row |
|---|---|---|---|
| `MemoryStorage` (each flavour) | yes | yes | P1-01b |
| `SqliteStorage` on an in-memory or temp database | yes | | P1-01b |
| `SqliteStorage` on sahpool | | Chromium (passing); Firefox and WebKit still to run, the P0-S1 gap (only Chromium is installed where P1-01b ran) | P1-01b |
| `FsStorage` on a temp folder | Linux, macOS, Windows in CI | | P2-04 |
| SAF | Android instrumented tests | | A-05 |
| `EncryptedStorage` over memory and over `SqliteStorage` | yes | yes | L-01 |

Crash tests that kill a process are separate: P1-15a kills the browser during writes as
P0-S1 did, and P2-04 kills a child process in a write loop and checks each file holds
old or new bytes.

## Budgets

On the reference laptop, p95, for a 5,000-note vault. P1-16b measures them; P5-09b
again across platforms. Web numbers are Chromium's until the P0-S1 gap is closed, and
the web write budget was set by the P1-17 gate from P1-16b's measurements.
P1-16b's measurements, the misses and their owners are in
[performance.md](performance.md).

| Measure | Web | Native | Basis |
|---|---|---|---|
| Open the stores: lock, pool install, database, schema check (Wasm fetch and compile not included) | 150 ms | 50 ms | P0-S1: 40 to 93 ms, flat in size |
| Recursive `list` of the vault | 30 ms | 150 ms warm | One query; a directory walk |
| `read` of one 20 KB note | 2 ms | 2 ms warm | One row; one file |
| Durable write of one 20 KB note with its state | 50 ms (set by the P1-17 gate from P1-16b's 18.5 to 45 ms; the editor does not wait on it) | 25 ms: the file plus one state commit | One commit (the in-memory index is updated outside it, [index.md](index.md)): 2.4 ms for small rows in P0-S1, more with a 20 KB chunk's overflow pages and the journal (P1-16b); `fsync` of file and folder, then the step-1 commit (step 3 is lazy) |
| Import 1,000 notes | 1.5 s | 3 s | A few hundred files per transaction |
| Rename a folder with 1,000 notes, storage part | 10 ms | 10 ms | One row; one `rename` |
| Outside edit to `StorageEvent` | | 500 ms | The debouncer window |
| Peak Wasm memory above a warm SQLite page cache while reading or writing an attachment of any size | 4 MB | | Bounded by the chunk, flush and range size, not the file size: a writer flushes every 2 MB (`FLUSH_BYTES`), export reads 2 MB ranges (P1-15c). The page cache fills once and is not counted (P1-17 gate); P1-15c caps it at 4 MB on the browser connection (`sqlite-wasm-rs` defaults to 16 MB) |
| Database size against the bytes of all files | at most 1.3 times | | Page and chunk overhead; checked by `perf_browser` on the 5,000-note vault: 16 KB pages and a rowid chunk table (P1-15c) |
| Export throughput, worker to zip | 30 MB/s | | `ReadFileRange` in 2 MB ranges (P1-15c); small files read ahead, deflate sized to each file (P5-09b); deflate in a pool of Web Workers (P5-09c), with no main-thread task over 50 ms; small files read many to a request, `ReadFiles` (P5-09g). Measured: see [performance.md](performance.md#batched-reads-for-export-p5-09g) |
| Leader takeover until requests flow again | 250 ms plus the open | | P0-S1: 60 to 94 ms for the lock. Measured by P1-01d: 23 to 35 ms plus the open (`e2e/two-tabs.mjs`) |

"Durable" in every row means the change survives a kill of the process. On the web an
edit is durable once its group commit is done, not after `write_debounce_ms`: the
debounce delays only the `.md` file, which a note left dirty by a kill gets after the
next open. Killing the tab loses what was typed in the last 60 ms on an idle disk, and
P1-15a's check holds it to 500 ms when storage stalls (see
[Crash safety in the browser](#crash-safety-in-the-browser)).

## Proposed shape for E-07a

### This note sets the shape

E-07a designs rencfs's storage abstraction (rencfs issue #111). It needs E-06, which
needs E-05 and E-01, while P1-01b needs this trait now. E-07a cannot merge first, so this
note sets the shape and E-07a adopts it. A difference either side finds later is changed
in both notes in the same week.

Two things for the plan, which this pull request does not change:

- P1-01a's "Done when" ("consistent with E-07a") and E-07a's ("consistent with P1-01a")
  point at each other. P1-01a can only be checked as "includes the proposed shape for
  E-07a"; E-07a's check stays as it is.
- E-07c ("Port `EncryptedFs` onto the trait") is two pieces of work: **E-07c1**,
  `EncryptedFs` stores its ciphertext through a `Storage` (rencfs's own tests pass on its
  `std::fs` and memory backends); and **E-07c2**, `EncryptedStorage` implements
  `Storage` as the plaintext view (this note's conformance suite passes through it).
  L-01 needs both; E-07c1 alone helps rencfs.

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

With one trait at both ends, a locked vault works on every platform Robsidian has a
backend for, the browser included, with no rencfs code per platform.

### What rencfs declares, in its own crate

rencfs cannot depend on Robsidian. It declares the trait in a module such as
`rencfs::storage`:

| Item | Robsidian | rencfs | Must match |
|---|---|---|---|
| Path | `VaultPath` | its own type, e.g. `StoragePath`: a validated relative `/`-separated UTF-8 string | The rules of [Path rules](#path-rules) that storage enforces |
| Async markers | `MaybeSend`, `MaybeSync`, `BoxFuture`, `BoxStream` | the same, with the same `cfg(target_family = "wasm")` (Rig's `WasmCompatSend` pattern) | Yes |
| Trait | `Storage` | `Storage` | Method set, signatures, defaults and the [Semantics](#semantics) table |
| Required methods | `caps`, `stat`, `read`, `write`, `rename`, `remove_file`, `remove_dir`, `create_dir_all`, `list`, `close` | the same | Yes |
| Defaulted methods | `read_range`, `create_writer`, `batch`, `watch`, `open_file` | the same, with the same defaults | Yes |
| Data | `StorageCaps`, `FileStat`, `EntryKind`, `Version`, `FileIdentity`, `DirEntry`, `WriteCondition`, `BatchOp`, `BatchResult`, `BatchError`, `OpenMode`, `StorageEvent` | same names and fields | Yes |
| Handles | `FileWriter`, `FileHandle` | same | Yes |
| Errors | `StorageError { kind, source }`, `StorageErrorKind` | same | The kind list. rencfs maps its `FsError` into it: a failed tag check to `Corrupt`, a wrong password to `PermissionDenied` |
| Robsidian only | `StateStore`, `SqliteVault`, `SqliteStorage::write_in` | none | Not part of the shape: they are types beside the trait, not methods on it |

Robsidian then has adapters, in the core behind a `rencfs` feature (L-01), that wrap a
rencfs `Storage` as a Robsidian `Storage` and the reverse. Each method converts the path
and forwards; the conformance suite runs through them.

Once both shapes have held through L-01, the trait should move into one small crate that
both depend on (no dependencies beyond `futures-core`), and the adapters go away. That
crate is published, so the owner does that step.

### What rencfs does today, and the trait method for each

From rencfs 0.14.11 (`src/encryptedfs.rs`, `src/fs_util.rs`):

| Today in rencfs | On the trait |
|---|---|
| `data_dir: PathBuf`, `std::fs` throughout | `Arc<dyn Storage>` given to `EncryptedFs::new` |
| `ensure_structure_created`: `fs::create_dir_all`, `tokio::fs::read_dir` | `create_dir_all`, `list` |
| Inode attribute files written whole (`bincode`) | `write(Any)` |
| Key and salt files under `security/`, then `sync_all` on the folder | `write` on a `durable` backend |
| `open_atomic_write` (the `atomic-write-file` crate) | `write`, or `create_writer` then `commit` |
| Content files opened `read + write + seek` under the crypto writer, `set_len`, `sync_all` | `open_file` and `FileHandle` where `random_access`; else read the file, change it, `write` it whole |
| `ls/` and `hash/` entry files per folder: create, remove, `read_dir` | `write(CreateNew)`, `remove_file`, `list(dir, false)` |
| `fs::remove_dir_all` | `remove_dir(path, true)` |
| `fs::rename`, and moving entry files | `rename`; several entry changes as one `batch` |
| `File::open(parent).sync_all()` | Part of every change on a `durable` backend |
| `exists`, `is_dir`, `is_file` (sync, by path) | `stat` (async): these become async in rencfs's API |

### What it means for rencfs

1. **Block functions for crypto.** rencfs's crypto readers and writers wrap
   `std::io::Read`, `Write` and `Seek`, which an async `FileHandle` cannot drive without
   a `block_on`, and E-06 removes the `block_in_place` helpers. This note asks E-07a for
   pure functions `encrypt_block(index, key, plaintext) -> ciphertext` and
   `decrypt_block(index, key, ciphertext) -> plaintext`. With `random_access`, a change is
   `read_at`, decrypt, change, encrypt, `write_at` per block. Without it,
   `EncryptedStorage` still works: it reads the whole file, changes it and writes it back
   with `write` or `create_writer`, which is slower for large files but just as safe.
2. **Atomic replace in `EncryptedStorage`.** Robsidian needs `atomic_write`. rencfs gives
   it by writing a new inode and swapping the directory entry in one `rename` or `batch`.
   E-07c2 proves it with the suite.
3. **Names.** rencfs compares encrypted names exactly, which is what the browser store now
   does too, so `case_sensitive` and `normalization_sensitive` are both true and the
   core's collision rule does the rest.
4. **The encrypted state store.** A locked vault's `StateStore` is SQLite and holds
   plaintext (documents, index), and SQLite's VFS interface is synchronous. L-01 needs a
   synchronous SQLite VFS shim that encrypts each page with rencfs's block functions,
   over the same backends. That is L-01's design, and the block functions make it
   possible.
5. **No path in an error's `Display`**, which the `FsError` mapping must keep.
6. **Wasm.** The shape needs nothing beyond what E-03 already makes rencfs do, with the
   `MaybeSend` markers relaxing `Send` on Wasm.

### The check for "consistent"

E-07a is consistent with this note when its trait has the methods (required and
defaulted) and data types of [The `Storage` trait](#the-storage-trait) under the same
names; its semantics are the [Semantics](#semantics) table; its error kinds are those of
[Error model](#error-model); its capability fields are those of `StorageCaps`; and the
conformance cases, copied into rencfs by E-07b, pass on its `std::fs` and memory
backends.

## Changes to the core API sketch

Every difference between this note and the storage sketch in the revised core API note,
for P0-03b and P0-05a:

| Core API sketch | This note | Why |
|---|---|---|
| `remove(path)` | `remove_file(path)` | Plain name next to `remove_dir` |
| `remove_dir(path)` | `remove_dir(path, recursive)` | `delete_folder` in one call |
| `rename` (files implied) | Files and whole folders | `rename_folder` in one call |
| `list(dir)` | `list(dir, recursive)` | One query for the scan |
| — | `read_range`, `create_writer`, `batch`, `open_file` (defaulted), `close` (required) | Large files, imports, rencfs, releasing locks |
| `watch` required | `watch` defaulted to `None` | A minimal backend writes ten methods |
| `StorageCaps { atomic_write, atomic_rename, watch, case_insensitive, persistent }` | Adds `atomic_batch`, `durable`, `external_writers`, `normalization_sensitive`, `random_access`, `max_name_bytes`, `max_path_bytes`; `case_insensitive` becomes `case_sensitive` | Reads the right way round; batch, durability, outside writers and limits were missing |
| TypeScript `StorageCaps` with `caseInsensitive` | The shape in [Capability flags](#capability-flags), with `caseSensitive` | Follows the struct |
| `FileStat { size, modified, version, identity }` | Adds `kind: EntryKind` | Symlinks are `Other` |
| `Version(Box<[u8]>)`, `FileIdentity(Box<[u8]>)` | Kept as they are | Backends choose the length |
| `WriteCondition::Unchanged(Version)` | `Unchanged(FileStat)` | Backends without a version compare size and time |
| `DirEntry { path, is_dir, stat }` | `DirEntry { path, stat }` | `stat.kind` |
| `StorageEvent` with tuple variants `Changed(VaultPath)`, `Removed(VaultPath)` | Struct variants `Changed { path }`, `Removed { path }` | One style for every variant |
| `StorageError` enum: `NotFound`, `AlreadyExists`, `Changed`, `PermissionDenied`, `PermissionLost`, `QuotaExceeded`, `NoSpace`, `Locked`, `Unsupported`, `Io(source)` | Struct `{ kind, source }`; `Changed` is `Conflict`; adds `NotADirectory`, `IsADirectory`, `NotEmpty`, `InvalidPath`, `NameTooLong`, `ReadOnly`, `Busy`, `Closed`, `Corrupt` | Every kind maps to one code; rencfs mirrors a struct more easily |
| `ErrorCode`: `invalid` has no storage codes | Add `notADirectory`, `isADirectory`, `notEmpty`, `pathRejected`, `nameTooLong`, `nameCollision` | The mapping table |
| `ErrorCode`: `denied` has `readOnlyVault`, `permissionLost` | Add `permissionDenied` | The OS refusing one file is not a revoked grant |
| `busy`/`vaultInUse` is native only | Also on the web, for `DeleteVault` of a vault open in another tab | The registry |
| `VaultConfig::new(files, state, env)` | Also `VaultConfig::from_sqlite(SqliteVault, env)` | The colocated transaction |
| `WriteFile { path, bytes, overwrite }` | Adds `modified: Option<Timestamp>` | File times survive import and export |
| — | `ListFiles`, `ReadFileRange`, `WriteFileBegin`, `WriteFileChunk`, `WriteFileCommit`, `WriteFileAbort`, and `UploadId` | Export of untracked and large files; large imports |
| Registry "P1-01a decides" | [The vault registry](#the-vault-registry) | |

The lock, channel and pool names are the core API's, unchanged.

## Open questions

1. **Exact names in the browser.** This note stores names exactly and refuses new
   collisions everywhere, as the advisor recommended. The owner confirms.
2. **The state schema.** Path map, op-log columns and documents are P1-02a's and
   P1-02b's (the index is not in state: P1-04a); this note fixes the `FileOp` operations, their recovery rules,
   and the `fs_` tables. Version 2 (P1-02b) is in
   [the implementation plan](document-model-impl-plan.md#persistence).
3. **Power loss in the browser.** P0-S1 killed processes but did not cut power. Nothing
   here relies on more than SQLite with `synchronous = FULL` promises.
4. **Firefox and Safari.** The P0-S1 gap must close (the suite runs there) before P1-01b
   is done; the web budgets are Chromium's until then.
5. **Private windows.** Which browsers lack OPFS sync access handles in private mode
   today; P1-01b lists them. There is no automatic fallback (P1-15a): the picker says that
   vaults cannot be stored in this browser, and the sample vault is an explicit choice.
6. **Tie-breaking for moves without `identity`.** Answered by P1-02a: two vanished files
   with one content and no identity are not paired; each is a delete, and the new files
   are new entries.

Answered by the review: export of untracked and large files (path-addressed requests and
chunked writes); sync crypto in rencfs (block functions); macOS `F_FULLFSYNC` (an
optional setting); the shared crate (yes, after L-01, published by the owner).

## Changes made by P1-01b

Building the trait and the backends changed the note where it did not work as written,
or was silent. Each change is applied above.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | `create_writer` returns `Box<dyn FileWriter>`; `commit` returns a `'static` future | `Box<dyn FileWriter + 'a>`; `commit<'s>(self: Box<Self>) -> BoxFuture<'s, _> where Self: 's` | A default that "calls `write` on commit" must borrow the storage. A backend's own writer still borrows nothing |
| 2 | Default `batch` and `create_writer` silent on `modified` | They cannot apply it (`write` takes no time); a backend that keeps file times overrides both, as memory and SQLite do, and the suite requires it | The trait's `write` has no `modified` |
| 3 | `SqliteStorage` keeps a path-to-id cache, updated by a post-commit hook | No cache: lookups walk `(parent, name)` with prepared statements | Correct without rollback bookkeeping and within budget at this size; P1-16b adds a cache only if a measured budget needs it |
| 4 | `StateStore::write`/`read`: `E: From<rusqlite::Error>` | `E: From<StorageError>`; `StorageError` and the core `Error` both convert from `rusqlite::Error` | A closed store and a failed commit are not SQLite errors |
| 5 | Semantics silent on `CreateNew` onto a folder, a folder onto a file, `NotADirectory` in `rename`'s target, and `version` across a rename | `AlreadyExists`, `AlreadyExists` whatever `overwrite`, `NotADirectory`, kept | Two backends must answer alike, and the differential test compares every error kind |
| 6 | Differential test on `proptest` with shrinking | A seeded SplitMix64 generator in the suite, the same natively and in the browser; replays, no shrinking | `proptest` would make the two runs different code |
| 7 | `Fixture` has `storage`, `reopen`, `outside` | Adds defaulted `settle` and `cleanup`; `reopen` closes the old handle; the macro takes a future of a fixture | Watch events arrive later on real backends; OPFS directories and temp folders must be removed; the browser fixture opens asynchronously |
| 8 | `open_browser` does the whole opening sequence | It does steps 2 to 4; the worker takes the Web Lock and runs the channels | The lock and channels belong to the worker protocol (P0-05b); the storage crate needs no Web Locks binding |
| 9 | No way to close or delete a browser vault | `StateStore::close`, `SqliteVault::close` (pause the pool) and `SqliteVault::delete_browser`; `SqliteVault::open_file` natively | Reopen tests, other tabs taking over, `DeleteVault` |
| 10 | The browser run needs WebDriver | A Playwright harness drives `wasm-bindgen-test-runner`'s served page | No chromedriver matching the installed Chromium; the harness also runs Firefox and WebKit where Playwright has them |
| 11 | OPFS mapping | Adds `InvalidStateError`, `SecurityError`, `NotFoundError` and sahpool's own errors | The VFS reports its own kinds |

Not done in P1-01b, and still open: Firefox and WebKit runs (open question 4), the list of
browsers without sync access handles in private windows (open question 5), the web
registry in IndexedDB, and the Web Lock and channels of the opening sequence (worker side).
P1-01c built the registry and the Web Lock; P1-01d built the channels, the followers and
leader takeover ([worker-protocol.md](worker-protocol.md#what-p1-01d-built)).

## Changes made by P1-02b

The document model (P1-02b) applied the changes [document-model.md](document-model.md)
asks of this note, and changed these points. Each is applied above.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | `Write` recovery, "Anything else": diff against the recorded base | The nearer of the old base and the candidate, a tie going to the candidate | document-model.md, change 1 (E25 c) |
| 2 | "P1-02a may add fields" to `op_log` | No field added; the candidate lives with the note's document. Step 3 takes effect in memory at once; only its commit may be lazy | Change 2 |
| 3 | Open question 6 | Answered: not paired | Change 3 |
| 4 | "P1-02a picks the function" | SHA-256 | Change 4 |
| 5 | `SCHEMA_VERSION` 1 | 2, with `StateStore::migrate` and the vault's migration list | The document model's tables |
| 6 | `crash_after(n)` on `MemoryStorage` only | A `CrashPoint` shared with the `StateStore`; `StateStore::fail_writes` and `clear_faults` | A crash stops both stores; the crash sweeps count calls of both |
| 7 | No temporary names but the backends' | `.robsidian-move-` is the core's; backends never touch it | A swap of two paths needs one; it must not collide with a backend's `.rbs-` files |
| 8 | `RemoveDir` in `FileOp` | Not written by P1-02b: `delete_folder` deletes each entry as a single delete (each its own `Rename` to the trash or `Remove`), then removes each folder that is empty, so a file the core does not know about stays with its folder. The `files` column is created for a later row | The same guarantee with the operations already tested |

## Changes made by P1-01c

P1-01c wired the web registry and the opening sequence through the worker
([worker-protocol.md](worker-protocol.md#what-p1-01c-wired)). Changes to this note:

| # | Was | Now | Why |
|---|---|---|---|
| 1 | `CreateVault`: add the `creating` row, then take the vault lock; the creating tab is the leader | Take the lock, add the row, make the database, release, mark `ready`; the client then sends `OpenVault` | A listing between the row and the lock would take the row for a crash's leftover and delete it; one open path for every vault |
| 2 | Step 1, ask for the Web Lock | `OpenVault` waits for it up to 2 s and then answers `busy`/`vaultInUse` | A reloaded tab's old worker may hold it for a moment; followers are not built yet. P1-01d replaced it: a tab that cannot have the lock follows, and queues for it ([worker-protocol.md](worker-protocol.md#what-p1-01d-built)) |
| 3 | The registry steps in the worker, unspecified between Rust and TypeScript | IndexedDB and the Web Locks in the worker glue (`apps/web/src/core/vaultHost.ts`); the steps in the core's dispatcher through `protocol::Host` | Browser APIs stay in the glue; the steps are tested natively |
| 4 | "At start, a tab ... finishes the delete" | Done by every `ListVaults` | The picker lists vaults at start |

Not done: the memory-vault fallback when sync access handles are missing (the UI shows the
error), `navigator.storage.estimate()` in settings, and the background `quick_check`.

## Changes made by P1-04a

| # | Was | Now | Why |
|---|---|---|---|
| 1 | The index lives in the `StateStore` and its rows commit with the note on the web (`index::update` in the colocated write) | An in-memory database of its own, rebuilt at open and kept current after every change; nothing of the index is in state | Derived data needs no durability; edits stay off the OPFS commit path ([index.md](index.md), "Where the index lives") |
| 2 | P1-04a appends state schema version 3 | No version 3: `SCHEMA_VERSION` stays 2 | The index is not in state |

## Changes made by P1-15a

| # | Was | Now | Why |
|---|---|---|---|
| 1 | Browser pragmas without a locking mode | `locking_mode = EXCLUSIVE` on the browser connection | Each statement outside a transaction cost about 1 ms on sahpool: the scan of an unchanged 5,000-note vault took 8.25 s here (4.8 to 9.6 s in P1-04a). Now 0.58 to 0.65 s; the first open of that vault went from 29.8 s to 15 to 17 s. `index_browser` asserts 2 s for the scan |
| 2 | Without sync access handles, "the UI offers a memory vault with a warning" | The picker says vaults cannot be stored in this browser; the sample vault is an explicit, labelled choice; no automatic fallback | A memory vault the user did not choose loses notes at the next reload without warning |
| 3 | "Killing the tab loses at most what was typed in `write_debounce_ms` plus the write budget" | Measured: what was typed in the last 60 ms on an idle disk; the check asserts 500 ms, for storage stalls | The document state commits at once; only the `.md` file is debounced. See [Crash safety in the browser](#crash-safety-in-the-browser) |
| 4 | Cancellation: a dropped write leaves the old state or the new | Also: on `SqliteStorage`, the outcome is decided when the drop returns: a write whose commit had not started rolls back, and a drop during the commit waits for it | Natively the transaction ran on a thread that outlived the future, so it could commit after the drop: a `read` then saw the old bytes and a `stat` the new size (the flaky conformance case `dropped_write_future`) |
| 5 | The web `Env` yields with `setTimeout(0)` | A message on a `MessageChannel` in the worker | Browsers clamp nested timers to 4 ms; with requests overlapping, every yield of the core paid it |

Kill tests in the browser are `apps/web/e2e/vault-kill.mjs` (in `pnpm e2e`). The
browser's own crash safety under power loss (open question 3) is still not measured.

## Changes made by P1-15b

Export of a vault as a zip (`apps/web/src/export/`). It uses what this note already
promised: path-addressed reads of byte-exact content, in ranges.

- `readFileRange` is served: `Vault::read_file_range(path, offset, len)` reads from the
  `Storage` (`read_range`), by path, for any file, a dot-folder's included. Notes with
  edits not yet written are flushed first, so an export taken a moment after typing
  carries the typing.
- The web lists the vault with `listFiles` (recursive), then reads each file in 4 MB
  ranges and feeds `fflate`'s streaming zip writer (deflate for text, stored for formats
  that are compressed already). Folders are entries of their own, so empty ones survive;
  file times are the vault's `modified`. Bytes are not touched: no newline, BOM or
  Unicode change.
- The zip holds the vault's files and nothing else: the core's state (path map, Yjs
  documents, op log) is a store of its own, not among the files. Only a core's
  `.robsidian-move-*` file in flight is skipped. `.trash/` is a vault folder and goes in.
- The page builds the zip as Blob parts and downloads it from the file explorer's toolbar
  or the command "Vault: Export as zip". Streaming to a file chosen with
  `showSaveFilePicker` is left for a later row; a vault bigger than the browser's Blob
  limit cannot be exported yet.

## Changes made by P1-15c

The browser storage layout, from P1-16b's misses and the P1-17 gate (B8, B10, B11).
Measurements and the layouts compared are in
[performance.md](performance.md#browser-storage-layout-p1-15c).

| # | Was | Now | Why |
|---|---|---|---|
| 1 | `fs_chunk` a `WITHOUT ROWID` table keyed by `(entry, seq)` | A rowid table with `UNIQUE (entry, seq)` | A `WITHOUT ROWID` row keeps about a quarter of a page in the B-tree; a 2.6 KB note took a 4 KB overflow page of its own. The database was 1.74 times its files |
| 2 | `page_size = 4096` | 16384 for a new database | With rowid rows on 4 KB pages a page holds one note: 1.373 times in the browser. 16 KB pages give 1.167, and fewer pages per write: a 32 MB attachment writes in 1.4 to 2.0 s instead of 7.9 to 9.1 s |
| 3 | The browser connection's page cache at `sqlite-wasm-rs`'s 16 MB | `PRAGMA cache_size = -4096` on every open: 4 MB | 12.6 MB less Wasm memory after `Ready` (60.5 MB, was 73.1 MB); a reopen's scan and index load read each page once, so they gained nothing from a larger cache |
| 4 | `FLUSH_BYTES` 16 chunks (4 MB) | 8 chunks (2 MB) | A writer held its buffer plus the incoming piece, about 5 MB; now +2.62 MB above a warm cache for a 32 MB attachment |
| 5 | Export reads ranges of 4 MB (`RANGE_BYTES`, `apps/web/src/export/zip.ts`) | 2 MB | A read held its range plus a chunk; now +2.36 MB |
| 6 | Export throughput not measured | Measured: 1.6 MB/s for the 5,000-note vault from the click to the zip, the worker's reads 16 to 23 MB/s | A miss of the 30 MB/s budget, from one request per file and deflate in the page; see performance.md |

**No migration.** The owner accepted the gate's decision O6 as written (gate-p1.md):
nothing is deployed (P0-06), so no browser vault needs keeping. None is needed anyway: a
database made before P1-15c keeps its 4 KB pages and its `WITHOUT ROWID` chunk table,
and every statement reads and writes both layouts alike. The conformance suite and the
differential test run natively on a database in the old layout
(`SqliteFileFixture::with_layout_before_p1_15c`). Such a vault only stays larger: its
files reach the new layout only in a new vault (an export, then an import, which is not
built yet). `user_version` does not change: the two layouts are one schema to the code.

## Changes made by P5-09c

Export deflates in Web Workers (`apps/web/src/export/`: `deflate.ts`, `deflate.worker.ts`,
`deflatePool.ts`, `zip.ts`). The zip is the same kind of zip: plain `.zip`, one deflate
(or stored) stream per file, a data descriptor after each, written by `fflate`'s `Zip` in the
order of the vault's listing, whichever worker finishes a file first.

- A pool of up to four workers (the page's cores less two, for the page and the core's worker) deflates; the page reads and
  writes the zip's structure and does no work per byte. A file stays on one worker, so a
  file in several ranges is still one deflate stream. A vault is mostly small notes, which go
  to a worker 32 at a time, in one message.
- A worker deflates a whole small file with the browser's `CompressionStream("deflate-raw")`
  (zlib, level 6), or with `fflate` where the browser has none, and computes the CRC. Bigger
  files, and the ranges of a file in several, go through `fflate`'s streaming deflate.
  Formats that are compressed already are stored, through a worker too, so that the page
  never touches a byte.
- **Export memory.** The core is unchanged: its worker serves one 2 MB range at a time, so
  the Wasm heap bound above holds. On the page, for a vault of any size: the reads sent
  ahead of small files hold at most one range (2 MB, as before), the range being read for a
  file in several ranges is one more (2 MB), and the bytes sent to the workers and not yet
  compressed are at most 8 MB (`INFLIGHT_BYTES`, four ranges): the page stops reading when
  that is reached. That is at most **12 MB of file bytes in flight**, plus the compressed
  bytes that wait behind a slower earlier file (a fraction of a second of output) and the
  zip itself, which is Blob parts as before. Each worker holds the batch or range it is
  working on and `fflate`'s tables for it.
- **Failure.** If the workers cannot be started (no `Worker`, a refused script), or one of
  them fails, reports an error, sends something unreadable or answers nothing for 30 s,
  the export is run again from the listing with the page deflating, as before P5-09c: the
  same zip, slower, with a warning in the console. Failures of the core's reads are not
  retried. `e2e/export-zip.mjs` runs both fallbacks.

## Changes made by P5-09g

Export reads small files in batches. A new request, `ReadFiles { reads: [{ path, offset, len }] }`
with reply `FileBatch { results: [{ len, error }], bytes }`, is `ReadFileRange` for many files
in one round trip, and `Storage` has a `read_ranges` for it.

- **The Wasm heap bound holds.** A batch is capped by the sum of its reads' `len` (2 MB, the
  size of one export range: `READ_FILES_MAX_BYTES`) and by their number (512,
  `READ_FILES_MAX_COUNT`). The reads are served in order; the first that does not fit stops the
  batch and the reply has fewer results than reads, so the caller asks for the rest. A read with
  a `len` over the byte cap fails alone (`invalid`/`badMessage`) and takes none of the
  allowance: a file over 2 MB goes by `ReadFileRange`, as before. The bytes of the batch are
  packed in one buffer as the storage reads them, so the core holds the batch's bytes once
  (at most 2 MB, as for a range) and the reply is serialized from them; no per-file `Vec`
  outlives its file.
- **Errors are per file.** A missing file, a folder, or a failed read is that entry's `error`
  (the `CoreError` `ReadFileRange` would have failed with); the other entries are served. A file
  that changed between the listing and the read is read as it is: longer or shorter than listed,
  which the export already handles (it asks one byte more than the listed size), or `notFound`
  for that entry if it is gone. The request fails as a whole only when the vault is closed or the
  flush of pending edits (the one `ReadFileRange` makes) fails.
- **SQLite reads a batch in one hop.** `SqliteStorage::read_ranges` runs all of a batch's reads
  in one call to the database, walks each folder once for the batch, and reads a file's row and
  chunks with one prepared statement of the batch's own. The connection's statement cache was
  not used for it because a cached statement was then prepared again at each run (5,251 of
  5,252 runs in the browser; 116 of 176 ms of the worker's time in a profile). P5-09h stopped
  that for every statement (the bullet on plans above); the batch keeps its own statement,
  which still saves a cache lookup and a clearing of the bindings for each file.
- **The page.** `FileBatcher` (`apps/web/src/export/vaultExport.ts`) turns the reads of one turn
  of the event loop into `readFiles` requests within the same caps, cuts each reply into one
  result per read (views of the reply's buffer, no copy), and asks again for what the core did
  not serve. The zip writer sends its reads ahead in waves of up to half a window (1,024 files,
  and still at most one range's bytes), so that a request carries hundreds of files. The page's
  bounds are those of P5-09c.

## Advisor review

The advisor reviewed the first draft. Each point and what was done:

| # | Point | Done |
|---|---|---|
| 1 | Lock without a protocol version; versioned channel; control channel; one OPFS directory as in the core API | Applied: `robsidian-vault-<VaultId>`, `robsidian-v<PROTOCOL_VERSION>-vault-<VaultId>`, `robsidian-control-<VaultId>`, `robsidian/<VaultId>/` |
| 2 | Drop "followers resend"; writes fail with `interrupted`/`leaderChanged` per Epochs | Applied: the paragraph is gone; [Opening a vault](#opening-a-vault-in-a-tab) defers to the core API's Epochs rule |
| 3 | Reconcile types and list every difference | Applied: kept `FileStat` in `Unchanged`; took `FileIdentity` and `Box<[u8]>` from the core API; kept struct variants for `StorageEvent`; added `PermissionLost`, `NoSpace`, `Locked`; mapped to the core's codes; listed all in [Changes](#changes-to-the-core-api-sketch), with the codes the core must add |
| 4 | Vault registry | Applied: [The vault registry](#the-vault-registry), IndexedDB on the web under a short lock, a file in app data natively, `DeleteVault` under the vault lock |
| 5 | Op log with a recovery rule per operation | Applied: [The op log](#the-op-log-ordered-writes-and-recovery), five operations, a table each |
| 6 | Full recovery table for a write; the outbox invariant | Applied, with the four cases and the invariant |
| 7 | Step 3 not its own durable commit | Applied; native write budget is the file plus one state commit |
| 8 | Moves by identity, size and mtime, confirmed by hash; version only a re-hash signal | Applied in the native sketch and in `FileStat`'s docs |
| 9 | Pin the browser SQLite settings | Applied: `page_size` 4096, `auto_vacuum = INCREMENTAL`, `foreign_keys`, `temp_store`, capacity 6 (8 since P3-07b, for the agent's log), `AUTOINCREMENT`, caches after commit, recursive delete by CTE |
| 10 | Closure generic over `E`; `MaybeSend`; no second lock on `state.sqlite3` | Applied: `E: From<rusqlite::Error>`, `MaybeSend` bounds, sibling `state.lock`, a reader connection, `locking_mode = EXCLUSIVE` rejected because it shuts out the reader |
| 11 | `modified` on import writes; `Unsupported` without sync access handles | Applied: `BatchOp::Write`, `write_in`, `create_writer`, `WriteFile`; memory vault fallback |
| 12 | Exact names in the browser; refuse new collisions on every backend; keep existing ones; import never drops a file | Applied; owner to confirm (open question 1) |
| 13 | Unicode version for `name_key` | Applied: recorded in `fs_meta`, keys rebuilt at open on a change |
| 14 | Keep `batch` with a default; import through `write_in`; justify `create_writer` and `watch`; `open_file` defaulted, only `MemoryStorage` in P1-01b | Applied, with a table of why each optional method exists; `read_range` and `create_writer` defaulted too |
| 15 | `as_sqlite` off the shared trait | Applied: `SqliteVault`, `VaultConfig::from_sqlite`, `StateStore::colocated_files` |
| 16 | Block functions for rencfs; the SQLite VFS shim for L-01 | Applied in [What it means for rencfs](#what-it-means-for-rencfs) |
| 17 | Say this note sets the shape; suggest splitting E-07c; required methods; `EncryptedStorage` without random access | Applied. The plan rows are flagged, not edited |
| 18 | Budgets: open without Wasm fetch; provisional web write; Wasm memory, database size, export throughput; define durable | Applied |
| 19 | Path-addressed requests and chunked writes | Applied: `ListFiles`, `ReadFileRange`, `WriteFileBegin`/`Chunk`/`Commit`/`Abort` |
| 20 | `O_TMPFILE` cannot replace; temp name; reader connection; `stat` under a file; size check before `read`; shared crate | Applied: `O_TMPFILE` dropped, `.rbs-<random>.tmp`, reader connection, `stat` returns `None`, the core checks `stat.size`, shared crate after L-01 |

Not applied: nothing was rejected. One choice went beyond a point: `read_range` and
`create_writer` also got default implementations (point 14 asked only for `batch` and
`open_file`), so the required set for rencfs is ten methods.
