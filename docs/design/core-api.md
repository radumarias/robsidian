# Core API: the public surface of `robsidian-core`

Row: P0-03a ([#3](https://github.com/radumarias/robsidian/issues/3)). Status: draft for
review.

This note fixes the shape of `robsidian-core` before code depends on it: the vault
handle, note ids, paths, the storage trait (as a sketch), errors, events, the async
model, feature flags, and every type that crosses the Wasm and UniFFI boundaries.
P0-03b builds the skeleton from it. Later rows fill in what is marked as theirs.

## Decisions in one list

1. The core is plain Rust. It has no `wasm-bindgen` exports and no UniFFI exports of
   its own. `core-wasm` and `core-ffi` are thin facades over one Rust API.
2. One `Vault` handle per open vault. It is cheap to clone, `Send + Sync` natively, and
   its methods are `async fn` taking `&self`.
3. `NoteId` is 128 random bits in UUID version 4 layout, written as a lowercase
   hyphenated string. It is never stored in the `.md` file and never derived from a path
   or title.
4. `VaultPath` is a validated, vault-relative, `/`-separated UTF-8 path. Case and
   Unicode normalization are kept as the storage reports them.
5. Code the host implements (storage, environment, later model backends) is an
   object-safe trait returning `BoxFuture`, with a `MaybeSend` bound that is `Send`
   natively and nothing on Wasm. This is the pattern Rig uses (`WasmCompatSend`), with
   the same `cfg`.
6. The core never names tokio and never spawns on its own. A host-provided `Env` spawns,
   sleeps, yields, tells the time and gives random bytes for ids.
7. One error enum, `Error`. At a boundary it becomes `CoreError`, one variant per
   `ErrorKind`, with the same five fields everywhere. `Display` never contains a path,
   a title or note text.
8. Events are a pull stream per subscription natively and a pushed message on the
   worker. Vault events may be dropped under load and are replaced by `Lagged`. Yjs
   document updates are never dropped; pending ones are merged.
9. Every type that crosses a boundary lives in `robsidian_core::api`, derives `serde`,
   and derives UniFFI and `ts-rs` behind features. The table in
   [What crosses a boundary](#what-crosses-a-boundary) is the full list. A type that is
   not in it does not cross.
10. Text offsets at a boundary are UTF-16 code units. Yjs updates at a boundary are
    update format v1.

## Rows this note serves

| Row | What it takes from here |
|---|---|
| P0-03b | Everything below, as stubs that build for native and `wasm32-unknown-unknown` |
| P0-04 | `NoteMetadata` and its parts, `TextRange` in UTF-16, `parse_markdown` |
| P0-05a | The request and reply set, `ClientMessage` and `ServerMessage`, the ordering rules, the serializer settings |
| P0-05b | `CoreWorker` in `core-wasm` |
| P1-01a/b | The storage sketch: the method set, `StorageCaps`, `WriteCondition`, `StorageError` |
| P1-02a/b | `NoteId` rules, the path map keyed by `NoteId`, `DocSession`, `Origin`, `NoteIdReplaced` |
| P1-04a | Index queries are `async fn` on `Vault` and wait for `VaultState::Ready` |
| P1-05a | `open_doc`, `apply_update`, `DocUpdate` on the session stream, echo suppression by `SessionId` |
| P2-01, P2-03 | The editor bridge reuses the P0-05a messages as JSON |
| P3-01, P3-07 | `MaybeSend` and `BoxFuture` match Rig's markers; the agent calls `Vault` like any client |
| P4-04, P4-08 | Keys and ciphertext stay inside the core; the sync engine adds events, not new boundary types for secrets |
| A-01, I-01 | The UniFFI facade: `FfiVault`, `FfiDocSession`, `FfiSubscription`, `CoreError` |

## Crate layout

```
robsidian-core        all logic; no FFI exports. Optional derives for UniFFI and ts-rs.
  ├─ robsidian-core-wasm   wasm-bindgen facade, runs inside a Web Worker. WebEnv.
  ├─ robsidian-core-ffi    UniFFI facade for Android, iOS (and anything else native).
  └─ robsidian-desktop     calls robsidian-core directly in process. GpuiEnv.
robsidian-sync-worker  does not depend on the core API (see "What never crosses").
```

Modules of `robsidian-core` that P0-03b creates:

| Module | Holds |
|---|---|
| `api` | Every boundary type: ids, paths, records, `Event`, `CoreError`, `Request`, `Reply` |
| `vault` | `Vault`, `VaultConfig`, `DocSession`, `Subscription` |
| `storage` | The `Storage` trait, `StorageCaps`, `StorageError`, `MemoryStorage` |
| `env` | `Env`, `MaybeSend`, `MaybeSync`, `BoxFuture`, `BoxStream`, `TokioEnv` (feature) |
| `error` | `Error`, `Result`, the mapping to `CoreError` |
| `markdown` | `parse_markdown` (P0-04) |
| `index`, `agent`, `sync` | Later rows, behind features |

`api` types are the domain types too where that is possible (`NoteId`, `VaultPath`).
There is no parallel set of "DTO" types to keep in step.

## Async model

### The rule

Natively, every public future of the core is `Send`, and `Vault` is `Send + Sync`. UniFFI
requires this: its `RustFuture` needs `Future + Send` (checked in `uniffi_core` 0.33.0,
`ffi/rustfuture/mod.rs`), and its objects need `Send + Sync`.

On `wasm32-unknown-unknown`, nothing has to be `Send`. A browser storage backend may
hold `JsValue`s, `Rc`s and `web_sys` handles. The core runs on one thread, inside one
Web Worker, on the worker's event loop.

Both hold at once because the core's own state is always thread-safe (`Arc`,
`async_lock`, atomics, never `Rc` or `RefCell`), and the only non-`Send` values come
from host traits whose bounds relax on Wasm.

### The markers

```rust
// robsidian_core::env. The cfg matches rig-http's wasm_compat module, so a future
// that is MaybeSend here is also WasmCompatSend for Rig.

#[cfg(not(target_family = "wasm"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_family = "wasm"))]
impl<T: Send + ?Sized> MaybeSend for T {}
#[cfg(target_family = "wasm")]
pub trait MaybeSend {}
#[cfg(target_family = "wasm")]
impl<T: ?Sized> MaybeSend for T {}

// MaybeSync: the same with Sync.

#[cfg(not(target_family = "wasm"))]
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
#[cfg(target_family = "wasm")]
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

// BoxStream<'a, T>: the same with futures_core::Stream<Item = T>.

#[cfg(all(target_family = "wasm", target_feature = "atomics"))]
compile_error!("robsidian-core assumes single-threaded wasm; +atomics is not supported");
```

`dyn Error + MaybeSend` is not allowed (only auto traits can be added to a trait
object), so boxed sources in errors are always `Box<dyn std::error::Error + Send +
Sync>`. A JS error is turned into a string where it is caught, inside the Wasm backend.

### Host traits are object-safe and return `BoxFuture`

The core holds every host implementation as `Arc<dyn Trait>`, so the trait must be
object-safe. `async fn` in traits is not object-safe, and a caller cannot require its
future to be `Send` on stable Rust without naming each method. The traits therefore
return `BoxFuture` directly, as Rig does for its own stores:

```rust
pub trait Storage: MaybeSend + MaybeSync + 'static {
    fn read<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<Vec<u8>, StorageError>>;
    // ...
}

impl Storage for MemoryStorage {
    fn read<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<Vec<u8>, StorageError>> {
        Box::pin(async move { /* ... */ })
    }
}
```

There are few implementations of each trait and each call does I/O, so the box costs
nothing that matters. `dynosaur` 0.3.1 could generate the boxed twin of an `async fn`
trait; it is not used because one hand-written trait is simpler than two kept in step.

Inherent methods of the core's own types (`Vault`, `DocSession`) are plain `async fn`.
Their futures are `Send` natively because everything they hold across an `.await` is.

This was checked on the pinned toolchain (rustc 1.100.1) before writing: a `Vault`
holding `Arc<dyn Storage>` built for native with a `#[uniffi::export] async fn` and a
compile-time `Send` assertion on `Vault::read`'s future, and for `wasm32-unknown-unknown`
with a storage holding an `Rc` and a `#[wasm_bindgen] async fn` on top.

### `Env`: what the core asks of the host

```rust
pub trait Env: MaybeSend + MaybeSync + 'static {
    /// Runs a background task to completion. Natively it may run on any thread.
    fn spawn(&self, task: BoxFuture<'static, ()>);
    /// Wall-clock time in milliseconds since the Unix epoch.
    fn now(&self) -> Timestamp;
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()>;
    /// Gives way to the host's event loop, so that queued requests are handled.
    fn yield_now(&self) -> BoxFuture<'static, ()>;
    /// Random bytes for ids. Never used for keys: crypto code takes its randomness
    /// from the OS through rencfs and getrandom (P4-04).
    fn fill_random(&self, buf: &mut [u8]);
}
```

| Implementation | Where | `spawn` | `yield_now` | `fill_random` |
|---|---|---|---|---|
| `TokioEnv` | core, feature `rt-tokio`, native only | `tokio::spawn` on a runtime the host owns | `tokio::task::yield_now` | `getrandom` |
| `GpuiEnv` | `robsidian-desktop` | GPUI's background executor | executor yield | `getrandom` |
| `WebEnv` | `robsidian-core-wasm` | `wasm_bindgen_futures::spawn_local` | a macrotask (a `MessageChannel` post, or `scheduler.yield()` where present) | `crypto.getRandomValues` |
| `ManualEnv` | core, feature `test-util` | a local queue the test drives | returns `Pending` once | seeded generator |

`yield_now` is a host method on purpose. On the web, `wasm-bindgen-futures` runs tasks
in microtasks, and a future that wakes itself is polled again before the worker reads
its next `message` event. Only a macrotask lets a request in during a long scan or
index build. Long loops in the core call `env.yield_now().await` every few milliseconds
of work.

`ManualEnv` makes time, task order and ids deterministic. The P1-02c property tests and
the P4-12 simulation tests need that.

### Rules for code in the core

1. Never hold a `yrs` transaction, a `std::sync` lock guard or a `RefCell` borrow across
   an `.await`. State that lives across an `.await` sits behind `async_lock::Mutex` or
   `RwLock`. Clippy's `await_holding_lock` and `await_holding_refcell_ref` are set to
   deny in `crates/core`.
2. No `Rc`, `RefCell` or `thread_local!` in core state. They belong only in Wasm
   backends and facades.
3. Dropping a future cancels it. A write that has started is finished in a spawned task,
   so a cancelled caller never leaves a half-applied change. The caller then gets
   `Error::Cancelled`.
4. Channels and locks are executor-independent: `async-channel` and `async-lock`. No
   tokio type appears in a signature.
5. `yrs` observers capture only `Send + Sync` values (an `Arc`, a channel sender), so the
   core compiles whether or not another crate turns on `yrs/sync`.
6. P0-03b adds a native test that asserts `Send` on the future of every public `async
   fn`, and CI builds the core for both targets (P0-02).

### The three hosts

| Host | Thread model | How core futures are driven |
|---|---|---|
| Web | One dedicated Web Worker per tab, single thread. The UI thread never loads the Wasm module | `CoreWorker` spawns each request with `spawn_local` and posts the reply |
| Desktop | GPUI process, many threads | GPUI tasks `.await` `Vault` methods directly; the editor webview goes through the bridge |
| Android, iOS | Kotlin coroutines, Swift concurrency | UniFFI polls the `RustFuture`; background tasks run on a tokio runtime `core-ffi` starts once |

The core never needs a tokio reactor, so UniFFI exports need no `async_runtime`
attribute.

## Vault

### Handle and lifecycle

```rust
#[derive(Clone)]
pub struct Vault { inner: Arc<VaultInner> }   // Send + Sync natively

pub struct VaultConfig {
    /// The vault's files: the folder the user sees and Obsidian opens.
    pub files: Arc<dyn Storage>,
    /// Private state for this vault: path map, Yjs documents, ids, later the index and
    /// the agent log. Never inside `files` unless P1-02a decides otherwise.
    pub state: Arc<dyn Storage>,
    pub env: Arc<dyn Env>,
    pub options: VaultOptions,
}

impl Vault {
    /// Loads the path map and starts the scan. Returns once reads by id work.
    /// Fails with `Busy` when another tab or process has the vault open.
    pub async fn open(config: VaultConfig) -> Result<Vault>;
    pub fn info(&self) -> VaultInfo;
    pub fn state(&self) -> VaultState;
    /// Resolves when the first scan and index build are done.
    pub async fn ready(&self) -> Result<()>;
    /// Flushes pending writes, closes doc sessions, ends every subscription.
    /// Idempotent. After it, every method returns `Error::Closed`.
    pub async fn close(&self) -> Result<()>;
}
```

```
Opening ──► Scanning ──► Ready ──► Closing ──► Closed
   │            │                      ▲
   └────────────┴──► Failed ───────────┘ (close)
```

| State | What works |
|---|---|
| `Opening` | Nothing yet. `open` has not returned |
| `Scanning` | Reads, writes and doc sessions. Index queries wait for `Ready`. `ScanProgress` events report the scan |
| `Ready` | Everything |
| `Closing`, `Closed` | Nothing. Calls return `Error::Closed` |
| `Failed` | Only `info` and `close`. A `Warning` event carried the cause |
| `Locked` | Reserved for locked vaults (L-01). Not built in v1 |

During the scan the core lists every file, matches each against the path map, gives new
files a `NoteId`, diffs files that changed outside the app into their Yjs documents
(P1-02a's rules), and builds the index. It yields to the host while doing so.

A vault left without `close` stops its background tasks when the last handle drops, but
pending debounced writes are lost. Hosts call `close` (on the web, on `pagehide`). Crash
safety of writes is P1-15a's.

One worker hosts at most one vault. Natively a process may hold several `Vault`s, one
per root; a second `open` of the same root returns `Busy`.

### Methods

Reads and writes go by `NoteId`. Paths are used to create, to rename and to look up.

```rust
impl Vault {
    // Tree
    pub async fn list(&self, dir: Option<&VaultPath>) -> Result<DirListing>;
    pub async fn entry(&self, id: NoteId) -> Result<FileEntry>;
    pub async fn id_for_path(&self, path: &VaultPath) -> Result<Option<NoteId>>;

    // Content
    pub async fn read_text(&self, id: NoteId) -> Result<String>;
    pub async fn read_bytes(&self, id: NoteId) -> Result<Vec<u8>>;
    pub async fn create_note(&self, path: VaultPath, text: String) -> Result<FileEntry>;
    pub async fn write_file(&self, path: VaultPath, bytes: Vec<u8>, overwrite: bool)
        -> Result<FileEntry>;
    pub async fn rename(&self, id: NoteId, to: VaultPath, options: RenameOptions)
        -> Result<FileEntry>;
    pub async fn delete(&self, id: NoteId, mode: DeleteMode) -> Result<()>;
    pub async fn create_folder(&self, path: VaultPath) -> Result<()>;

    // Metadata (P0-04)
    pub async fn metadata(&self, id: NoteId) -> Result<NoteMetadata>;

    // Documents (P1-02b, P1-05a)
    pub async fn open_doc(&self, id: NoteId) -> Result<(DocSession, DocSnapshot)>;

    // Events
    pub fn subscribe(&self, filter: EventFilter) -> Subscription;

    // Index queries are added by P1-04a/b and P5-01 in the same style:
    // pub async fn search(&self, query: SearchQuery) -> Result<Vec<SearchHit>>;
    // pub async fn backlinks(&self, id: NoteId) -> Result<Vec<LinkRef>>;
}

/// Needs no vault. Used by the P0-05b shell to parse a pasted note.
pub fn parse_markdown(text: &str) -> NoteMetadata;
```

A note's text has one owner at a time: its Yjs document when one is loaded, the file
otherwise. `read_text` returns the document's text when it is loaded. Edits made through
a `DocSession` reach the file after `VaultOptions::write_debounce_ms` without further
edits, and on `close`.

`rename` with `update_links: true` rewrites links in other notes (P1-08a). Rename of a
folder is a rename of each entry under it, done by P1-08a as one operation with one
event per entry.

`DeleteMode::Trash` moves the file into the vault's `.trash/` folder, as Obsidian's
"move to Obsidian trash" setting does. `Permanent` removes it.

### Document sessions

The editor keeps its own `yjs` document. The core keeps the `yrs` document. They
exchange Yjs updates, format v1 (the `yjs` default, used by `y-codemirror.next`).

```rust
pub struct DocSession { /* vault, note id, session id */ }

impl DocSession {
    pub fn id(&self) -> SessionId;
    pub fn note_id(&self) -> NoteId;
    /// A Yjs v1 update made by this session's editor.
    pub async fn apply_update(&self, update: Vec<u8>) -> Result<()>;
    /// Updates from every other origin: other sessions, the disk, sync, an accepted
    /// agent edit. Never dropped. Updates waiting in the queue are merged
    /// (`yrs::merge_updates_v1`) before they are delivered.
    pub fn updates(&self) -> UpdateStream;   // Stream<Item = DocUpdate>
    pub async fn close(self) -> Result<()>;
}
```

`DocSnapshot.update` is the whole document state as one v1 update, applied by the editor
to an empty `Y.Doc`. An update a session sends is not sent back to it. If the editor and
the core lose step (the worker restarted), the editor closes and reopens the session.

The name of the shared text inside the document, the document's client id rules and the
garbage collection settings are P1-02a's. The core creates `yrs` documents with
`OffsetKind::Utf16`, so offsets the core computes match the editor's.

## NoteId

```rust
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NoteId(uuid::Uuid);

impl NoteId {
    pub fn generate(env: &dyn Env) -> NoteId;       // 16 bytes from env.fill_random
    pub fn parse(s: &str) -> Result<NoteId, Error>; // canonical form only
}
impl Display for NoteId { /* lowercase hyphenated */ }
// serde: #[serde(try_from = "String", into = "String")]
```

| Question | Answer |
|---|---|
| What it identifies | Every file the core tracks: notes and attachments. Folders have no id |
| Format | 128 bits in UUID version 4 layout (122 random bits) |
| Text form | Lowercase hyphenated, 36 characters: `0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44` |
| Parsing | Only the canonical form parses. Upper case, braces, URNs and the 32-character form are rejected, so the string is a stable key in Yjs maps, SQLite and JS `Map`s |
| Generation | `uuid::Builder::from_random_bytes(bytes).into_uuid()` with bytes from `Env::fill_random`. `uuid` is built with no RNG feature, which also keeps it building on Wasm without `js` |
| Why random and not v7 | A v7 id carries its creation time. Ids may be visible to the sync server (P4-02 decides), and a creation time is metadata the server does not need. Index locality does not matter at a few thousand rows |
| Why not from the path or title | Paths change, and a title is secret |
| Where it is stored | In the path map in the vault's private state (P1-02a). Never in the `.md` file: a vault must open unchanged in Obsidian |
| Stability | Assigned the first time the core sees a file that has no entry in the path map. Kept through edits, renames, moves and restarts. Never reused after a delete |
| The one exception | Before a note's first upload, the genesis rule (P1-02a, P4-02) may find that another device already uploaded the same note under another id. The local id is then replaced, a `NoteIdReplaced { old, new }` event is sent, and `old` resolves to `new` for the rest of the session. After a note's first upload its id never changes |

`VaultId` and `SessionId`:

| Type | Format | Scope |
|---|---|---|
| `VaultId` | Same as `NoteId` | Made when a vault is first opened on a device, or taken from the account for a synced vault (P4-01). Names the vault's private state |
| `SessionId(u32)` | Counter from 1 | One open document session in one running core. Never stored |
| `SubscriptionId(u32)` | Counter from 1 | One subscription on the worker protocol. Never stored |
| `RequestId(u32)` | Chosen by the client | One request on the worker protocol |

## Paths

```rust
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VaultPath(String);   // serde: try_from = "String", into = "String"

impl VaultPath {
    pub fn new(s: impl Into<String>) -> Result<VaultPath, Error>;
    pub fn as_str(&self) -> &str;
    pub fn parent(&self) -> Option<VaultPath>;
    pub fn file_name(&self) -> &str;
    pub fn extension(&self) -> Option<&str>;
    pub fn join(&self, segment: &str) -> Result<VaultPath, Error>;
    /// NFC plus case folding. Used to find collisions on case-insensitive storage and
    /// by link resolution (P1-03). Never used as a stored name.
    pub fn key(&self) -> PathKey;
    /// Problems that would stop the file working on another OS or in Obsidian.
    pub fn portability(&self) -> Vec<PathWarning>;
}
```

Rules checked by `VaultPath::new`:

- Relative to the vault root. `/` separates segments. No leading or trailing `/`.
- Not empty. No empty, `.` or `..` segment. No `\0`. No `\` (a backend on Windows turns
  `\` into `/` before building a `VaultPath`).
- Valid UTF-8. A file whose name is not UTF-8 is skipped during the scan and reported in
  a `Warning`.

Names are kept exactly as storage reports them, including case and Unicode
normalization (macOS may report NFD). The core never renames a file to normalize it:
importing a vault must change no bytes and no names.

`portability()` warns, and the UI asks, when the app is about to create a name that
contains `* " \ < > : | ?`, a Windows reserved name, a trailing dot or space, or `# ^ [
] |`, which break wikilinks. Existing names are accepted as they are.

A path with any segment starting with `.` (`.obsidian/`, `.trash/`, `.git/`) is not a
note. The core does not index it and never writes into it, except `.trash/` for
`DeleteMode::Trash`. `.obsidian/` is left byte for byte as it is.

A note is a file whose extension is `md`, compared without case. Other files are
attachments. Canvas files get their own kind in phase 7.

## Storage (sketch)

P1-01a owns this trait and keeps it in the same shape as rencfs issue #111 (E-07a). This
is the level of detail P0-03b needs for a stub and a memory backend.

```rust
pub trait Storage: MaybeSend + MaybeSync + 'static {
    fn caps(&self) -> StorageCaps;

    fn stat<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<Option<FileStat>, StorageError>>;
    fn read<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<Vec<u8>, StorageError>>;
    /// Atomic: a reader sees the old content or the new, never a part.
    fn write<'a>(&'a self, path: &'a VaultPath, data: Vec<u8>, when: WriteCondition)
        -> BoxFuture<'a, Result<FileStat, StorageError>>;
    fn rename<'a>(&'a self, from: &'a VaultPath, to: &'a VaultPath, overwrite: bool)
        -> BoxFuture<'a, Result<(), StorageError>>;
    fn remove<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<(), StorageError>>;
    fn create_dir_all<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<(), StorageError>>;
    /// One level. `None` lists the root.
    fn list<'a>(&'a self, dir: Option<&'a VaultPath>)
        -> BoxFuture<'a, Result<Vec<DirEntry>, StorageError>>;
    /// Changes made by others. `None` when `caps().watch` is false; the core rescans.
    fn watch(&self) -> Option<BoxStream<'static, StorageEvent>>;
}

pub struct StorageCaps {
    pub atomic_write: bool,       // write is atomic without help from the core
    pub atomic_rename: bool,
    pub watch: bool,
    pub case_insensitive: bool,
    pub persistent: bool,         // false for memory
    pub encrypted_at_rest: bool,  // true for a locked vault (L-01)
}

pub enum WriteCondition { Any, CreateNew, Unchanged(FileStat) }
pub struct FileStat { pub size: u64, pub modified: Timestamp }
pub struct DirEntry { pub path: VaultPath, pub is_dir: bool, pub stat: FileStat }
pub enum StorageEvent { Changed(VaultPath), Removed(VaultPath),
                        Renamed { from: VaultPath, to: VaultPath }, Rescan }

#[non_exhaustive]
pub enum StorageError {
    NotFound, AlreadyExists, Changed /* WriteCondition failed */, PermissionDenied,
    QuotaExceeded, Locked /* held by another tab or process */, Unsupported,
    Io(Box<dyn std::error::Error + Send + Sync>),
}
```

`StorageError` is its own small type, not `Error`, so that rencfs can implement the
same trait without depending on Robsidian. The core maps it into `Error`.

Left to P1-01a: streaming and ranged reads for large attachments (P4-09 syncs 1 GB
files), `Vec<u8>` or `bytes::Bytes`, how `write` is made atomic where the backend is not,
watch event coalescing, path length limits, and whether `state` is a `Storage` at all or
a SQLite database (P0-S1).

Backends planned: `MemoryStorage` (core, always built), OPFS (web, P1-01b), real folder
with `notify` (native, feature `fs`, P2-04), Android Storage Access Framework (A-05),
rencfs `EncryptedFs` (L-01).

## Errors

### Inside Rust

```rust
pub type Result<T, E = Error> = core::result::Result<T, E>;
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("not found")]
    NotFound { target: Target },
    #[error("already exists")]
    AlreadyExists { target: Target },
    #[error("invalid input: {0}")]
    Invalid(Invalid),                       // a closed set of reasons, each a code
    #[error("changed since it was read")]
    Conflict { target: Target },
    #[error("not supported here: {0}")]
    Unsupported(Unsupported),               // a missing capability or feature
    #[error("the vault is not open")]
    Closed,
    #[error("the vault is in use elsewhere")]
    Busy,
    #[error("cancelled")]
    Cancelled,
    #[error("storage failed: {kind}")]
    Storage { kind: StorageFailure, target: Target, #[source] source: Option<BoxError> },
    #[error("data is damaged: {what}")]
    Corrupt { what: &'static str, target: Target, #[source] source: Option<BoxError> },
    #[error("internal error in {context}")]
    Internal { context: &'static str, #[source] source: Option<BoxError> },
}

pub enum Target { None, Note(NoteId), Path(VaultPath), Session(SessionId) }

impl Error {
    pub fn kind(&self) -> ErrorKind;
    pub fn is_retryable(&self) -> bool;     // Busy, Conflict, Storage(Io | Locked)
}
```

Later rows add variants (`Locked`, `Crypto`, `Sync`, `Model`, `Agent`). The enum is
`#[non_exhaustive]`, and so is `ErrorKind`.

Privacy rule: `Display` of an `Error` never contains a path, a title, note text or a
key. The `#[error]` strings above hold only fixed text and codes. Paths and ids live in
`target`, and a `source` may hold anything, so both are marked as sensitive at the
boundary and left out of error reports (P5-09a).

Panics are bugs. Natively UniFFI turns a panic into its internal-error exception. On the
web a panic traps the Wasm instance: `console_error_panic_hook` logs it, `CoreWorker`
posts `Fatal`, and the UI starts a new worker and reopens the vault.

### At a boundary

```rust
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum ErrorKind {
    NotFound, AlreadyExists, Invalid, Conflict, Unsupported,
    Closed, Busy, Cancelled, Storage, Corrupt, Internal,
}

/// One variant per ErrorKind, each with the same fields.
#[derive(Debug, thiserror::Error, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Error))]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[non_exhaustive]
pub enum CoreError {
    #[error("{message}")]
    NotFound { code: String, message: String, note_id: Option<NoteId>,
               path: Option<VaultPath>, detail: Option<String> },
    // ... AlreadyExists, Invalid, Conflict, Unsupported, Closed, Busy, Cancelled,
    //     Storage, Corrupt, Internal: same fields.
}
```

| Field | Holds | Safe in an error report |
|---|---|---|
| `kind` (tag) | The `ErrorKind` | yes |
| `code` | A stable machine code within the kind, such as `pathEmpty`, `quotaExceeded`, `watch`; empty when there is none. The UI translates on `kind` and `code` | yes |
| `message` | `Display` of the `Error`, in English | yes |
| `noteId` | From `target` | yes |
| `path` | From `target` | no |
| `detail` | The `source` chain as text, for a developer looking at a local log | no |

In Kotlin this is a sealed `CoreException` with `CoreException.NotFound` and so on; in
Swift an `enum CoreError: Error`; in TypeScript a union discriminated on `kind`. A client
treats an unknown `kind` as `internal`.

## Events and subscriptions

```rust
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[non_exhaustive]
pub enum Event {
    VaultState { state: VaultState },
    ScanProgress { done: u32, total: u32 },
    EntryCreated { entry: FileEntry, origin: Origin },
    EntryRenamed { note_id: NoteId, from: VaultPath, to: VaultPath, origin: Origin },
    EntryDeleted { note_id: NoteId, path: VaultPath, origin: Origin },
    /// Content changed. Metadata and index rows for the note may now differ. Coalesced.
    NoteChanged { note_id: NoteId, origin: Origin },
    NoteIdReplaced { old: NoteId, new: NoteId },
    IndexUpdated { note_ids: Vec<NoteId> },
    /// A background failure that no request is waiting for.
    Warning { error: CoreError },
    /// This many events were dropped. Refetch what is on screen.
    Lagged { missed: u32 },
}

#[serde(tag = "type", rename_all = "camelCase")]
pub enum Origin { Local, Disk, Sync, Agent }

pub struct EventFilter {
    pub kinds: Vec<EventKind>,          // empty means all vault events
    pub note_ids: Option<Vec<NoteId>>,  // only events about these notes
}

pub struct Subscription { /* receiver */ }
impl Subscription {
    pub async fn next(&self) -> Option<Event>;   // None after close or vault close
    pub fn close(&self);
}
impl Stream for Subscription { type Item = Event; /* ... */ }
```

Delivery rules:

1. Events are sent after the change they describe is committed, in commit order, per
   subscription.
2. Each subscription has a bounded queue (1,024 events to start with). When it is full,
   later events are counted and dropped, and `Lagged { missed }` is delivered once there
   is room. `Lagged` is always delivered and cannot be filtered out.
3. Yjs updates are not events. They go only to their document session
   (`DocSession::updates`, `ServerMessage::DocUpdate`, `FfiDocSession::next_update`),
   are never dropped, and queued updates for one session are merged into one.
4. On the worker protocol, the reply to a request is posted after the events that the
   request caused. A UI that updates its state from events sees them before the reply.
5. Events are fire-and-forget. A UI that missed events (`Lagged`, a restarted worker)
   refetches.

`EventKind` is the `type` tag of each vault event: `vaultState`, `scanProgress`,
`entryCreated`, `entryRenamed`, `entryDeleted`, `noteChanged`, `noteIdReplaced`,
`indexUpdated`, `warning`.

The sync engine (P4-08) adds `SyncStatus`, and the agent (P3-07, P3-10) adds run events.
Each new variant is added to the table below in the pull request that adds it.

## The facades

### `core-wasm`: the worker

The Wasm module is loaded only inside a dedicated Web Worker. Its whole `wasm-bindgen`
surface is one class:

```rust
#[wasm_bindgen]
pub struct CoreWorker { /* WebEnv, Option<Vault>, sessions, subscriptions */ }

#[wasm_bindgen]
impl CoreWorker {
    /// `post(message, transfer)` is the worker's `postMessage`. Posts `Ready` at once.
    #[wasm_bindgen(constructor)]
    pub fn new(post: js_sys::Function) -> CoreWorker;
    /// Takes one `ClientMessage` (a structured-clone object). Never throws: problems
    /// are posted as replies or as `Fatal`.
    pub fn receive(&self, message: JsValue);
}
```

The worker glue is three lines of JS: create `CoreWorker` with a function that calls
`self.postMessage`, and pass `event.data` of each `message` event to `receive`.

Conversion uses `serde-wasm-bindgen` with these settings, which P0-05a keeps:

```rust
const SERIALIZER: serde_wasm_bindgen::Serializer = serde_wasm_bindgen::Serializer::new()
    .serialize_missing_as_null(true)   // Option::None is `null`, as ts-rs declares it
    .serialize_maps_as_objects(true);  // no map crosses today; this keeps it plain if one does
// Bytes stay Uint8Array (the default). u64/i64 stay numbers and fail above 2^53.
```

The `ArrayBuffer` of every `Uint8Array` in an outgoing message is put in the transfer
list, so Yjs updates and file bytes are moved, not copied.

### Messages on the worker protocol (sketch for P0-05a)

```rust
pub const PROTOCOL_VERSION: u32 = 1;

#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ClientMessage {
    Request { id: RequestId, request: Request },
    Cancel { id: RequestId },
}

#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ServerMessage {
    Ready { protocol_version: u32, core_version: String },
    Reply { id: RequestId, outcome: Outcome },
    Event { sub: SubscriptionId, event: Event },   // sub 0 is never used
    DocUpdate { session: SessionId, update: DocUpdate },
    Fatal { message: String },
}

#[serde(tag = "status", rename_all = "camelCase")]
pub enum Outcome { Ok { value: Reply }, Err { error: CoreError } }

#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Request {
    OpenVault { spec: StorageSpec, options: VaultOptions },   // -> VaultInfo
    CloseVault,                                               // -> Unit
    VaultInfo,                                                // -> VaultInfo
    List { dir: Option<VaultPath> },                          // -> DirListing
    Entry { note_id: NoteId },                                // -> FileEntry
    IdForPath { path: VaultPath },                            // -> MaybeNoteId
    ReadText { note_id: NoteId },                             // -> Text
    ReadBytes { note_id: NoteId },                            // -> Bytes
    CreateNote { path: VaultPath, text: String },             // -> FileEntry
    WriteFile { path: VaultPath, bytes: Bytes, overwrite: bool }, // -> FileEntry
    Rename { note_id: NoteId, to: VaultPath, options: RenameOptions }, // -> FileEntry
    Delete { note_id: NoteId, mode: DeleteMode },             // -> Unit
    CreateFolder { path: VaultPath },                         // -> Unit
    Metadata { note_id: NoteId },                             // -> NoteMetadata
    ParseMarkdown { text: String },                           // -> NoteMetadata
    OpenDoc { note_id: NoteId },                              // -> DocSnapshot
    ApplyUpdate { session: SessionId, update: Bytes },        // -> Unit
    CloseDoc { session: SessionId },                          // -> Unit
    Subscribe { filter: EventFilter },                        // -> Subscribed
    Unsubscribe { sub: SubscriptionId },                      // -> Unit
}

#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Reply {
    Unit, VaultInfo(VaultInfo), DirListing(DirListing), FileEntry(FileEntry),
    MaybeNoteId { note_id: Option<NoteId> }, Text { text: String },
    Bytes { bytes: Bytes }, NoteMetadata(NoteMetadata), DocSnapshot(DocSnapshot),
    Subscribed { sub: SubscriptionId },
}
```

Each `Request` maps to one `Vault` method. P0-05a may rename variants, add a typed
response map on the TypeScript side and finalize the encoding. It may not add a type
that is missing from the table below without adding it to the table.

The same messages, as JSON, are the editor bridge on desktop (P2-01) and in the mobile
web views (A-04, I-03). Those bridges carry only the document requests (`OpenDoc`,
`ApplyUpdate`, `CloseDoc`) and `DocUpdate`.

### `core-ffi`: UniFFI

UniFFI derives are on the `api` types in `robsidian-core` behind the `uniffi` feature,
with `uniffi::setup_scaffolding!()` in both crates. `core-ffi` adds the objects:

```rust
#[uniffi::export]
pub async fn open_vault(spec: StorageSpec, options: VaultOptions)
    -> Result<Arc<FfiVault>, CoreError>;

#[uniffi::export]
pub fn parse_markdown(text: String) -> NoteMetadata;

#[derive(uniffi::Object)]
pub struct FfiVault(Vault);

#[uniffi::export]
impl FfiVault {
    pub fn info(&self) -> VaultInfo;
    pub async fn ready(&self) -> Result<(), CoreError>;
    pub async fn close(&self) -> Result<(), CoreError>;
    pub async fn list(&self, dir: Option<VaultPath>) -> Result<DirListing, CoreError>;
    pub async fn read_text(&self, note_id: NoteId) -> Result<String, CoreError>;
    // ... one method per Request variant, same arguments and results
    pub async fn open_doc(&self, note_id: NoteId)
        -> Result<Arc<FfiDocSession>, CoreError>;   // snapshot() on the session
    pub fn subscribe(&self, filter: EventFilter) -> Arc<FfiSubscription>;
}

#[derive(uniffi::Object)] pub struct FfiDocSession(/* DocSession + snapshot */);
#[derive(uniffi::Object)] pub struct FfiSubscription(Subscription);

#[uniffi::export]
impl FfiSubscription {
    pub async fn next(&self) -> Option<Event>;   // a Kotlin Flow or Swift AsyncStream wraps it
    pub fn close(&self);
}
```

Events are pulled, not pushed through a callback interface, so no foreign object has to
be `Send + Sync` and no Rust thread calls into Kotlin or Swift. A-01 confirms this.

A custom type maps `NoteId`, `VaultId` and `VaultPath` to `String`, checked on the way
in:

```rust
uniffi::custom_type!(NoteId, String, {
    lower: |id| id.to_string(),
    try_lift: |s| NoteId::parse(&s).map_err(|e| uniffi::deps::anyhow::anyhow!(e.to_string())),
});
```

The probe built this exact shape on uniffi 0.33.0 (custom type, error enum with named
fields, records, an enum with a newtype variant, an `async` export).

## What crosses a boundary

Boundaries:

- **W**: the Web Worker. `wasm-bindgen` inside the worker (`JsValue` through
  `serde-wasm-bindgen`), then `postMessage` structured clone to the UI thread.
- **B**: the editor bridge in the desktop and mobile web views. The W messages as JSON.
  Only the document subset.
- **U**: UniFFI to Kotlin and Swift.

Shapes are given in TypeScript for W and B and as the UniFFI type for U. `ts-rs`
generates the TypeScript from the Rust types (feature `ts`). Integers are `u32` unless
the table says otherwise. Every enum is `#[non_exhaustive]`; a client handles a tag it
does not know.

### On the `wasm-bindgen` ABI itself

| Rust type | Direction | JS type |
|---|---|---|
| `CoreWorker` | exported class | `class CoreWorker { constructor(post: (m: ServerMessage, transfer: Transferable[]) => void); receive(m: ClientMessage): void; free(): void }` |
| `js_sys::Function` | JS to Rust | the `post` callback |
| `JsValue` holding `ClientMessage` | JS to Rust | `ClientMessage` below |
| `JsValue` holding `ServerMessage` | Rust to JS | `ServerMessage` below |

### Identifiers and scalars

| Rust type | W, B (TypeScript) | U (Kotlin / Swift) | Crosses | Notes |
|---|---|---|---|---|
| `NoteId` | `string`, 36 characters, lowercase hyphenated UUID v4 | custom type over `String` | W B U | Rejected unless canonical |
| `VaultId` | `string`, same form | custom type over `String` | W U | |
| `VaultPath` | `string`, vault-relative, `/`-separated | custom type over `String` | W U | Checked on the way in. Sensitive |
| `SessionId` | `number` (u32) | `UInt` / `UInt32` | W B U | |
| `SubscriptionId` | `number` (u32) | not used (the object is the subscription) | W | |
| `RequestId` | `number` (u32) | not used | W B | |
| `Timestamp` | `number`, integer ms since the Unix epoch (i64, within ±2^53) | `Long` / `Int64` | W U | `#[ts(type = "number")]`, since ts-rs would say `bigint` |
| `Bytes` (`Vec<u8>`, `serde_bytes`) | `Uint8Array` (W), `number[]` (B, see open question 7) | `ByteArray` / `Data` | W B U | Transferred, not copied, on W |
| `u64` sizes in `FileEntry` | `number` (≤ 2^53) | `ULong` / `UInt64` | W U | `#[ts(type = "number")]` |

### Vault and files

| Rust type | Serialized shape (TypeScript) | U | Crosses | Row |
|---|---|---|---|---|
| `StorageSpec` | `{ type: "memory" } \| { type: "opfs", root: string } \| { type: "folder", path: string }` | enum | W U | P0-03b; P1-01a adds OPFS details, A-05 adds `androidTree` |
| `VaultOptions` | `{ readOnly: boolean, writeDebounceMs: number }` | record | W U | P0-03b |
| `VaultInfo` | `{ vaultId: VaultId, name: string, state: VaultState, caps: StorageCaps, readOnly: boolean }` | record | W U | P0-03b |
| `VaultState` | `"opening" \| "scanning" \| "ready" \| "closing" \| "closed" \| "failed"` (`"locked"` reserved) | enum | W U | P0-03b |
| `StorageCaps` | `{ atomicWrite, atomicRename, watch, caseInsensitive, persistent, encryptedAtRest: boolean }` | record | W U | P1-01a may add flags |
| `FileKind` | `"note" \| "attachment"` (`"canvas"` in phase 7) | enum | W U | P0-03b |
| `FileEntry` | `{ noteId: NoteId, path: VaultPath, kind: FileKind, size: number, modified: Timestamp }` | record | W U | P0-03b |
| `DirListing` | `{ folders: VaultPath[], files: FileEntry[] }` | record | W U | P0-03b |
| `RenameOptions` | `{ updateLinks: boolean }` | record | W U | P1-08a |
| `DeleteMode` | `"trash" \| "permanent"` | enum | W U | P1-08b |

### Markdown metadata (P0-04 fills in the fields)

All ranges are UTF-16 code units from the start of the note text, the unit CodeMirror
and Kotlin use. The core keeps UTF-8 byte offsets inside and converts in `api`.

| Rust type | Serialized shape (TypeScript) | U | Crosses |
|---|---|---|---|
| `TextRange` | `{ start: number, end: number }` (u32, UTF-16, end exclusive) | record | W U |
| `NoteMetadata` | `{ properties: Property[], frontmatter: TextRange \| null, headings: Heading[], links: Link[], tags: Tag[], tasks: TaskItem[], callouts: Callout[], blockIds: BlockId[] }` | record | W U |
| `Property` | `{ key: string, value: PropertyValue, range: TextRange }` | record | W U |
| `PropertyValue` | `{ type: "text", value: string } \| { type: "list", value: string[] } \| { type: "number", value: number } \| { type: "checkbox", value: boolean } \| { type: "date", value: string } \| { type: "dateTime", value: string } \| { type: "raw", value: string } \| { type: "null" }` | enum | W U |
| `Heading` | `{ level: number (1–6), text: string, range: TextRange }` | record | W U |
| `Link` | `{ target: string, subpath: string \| null, display: string \| null, embed: boolean, kind: LinkKind, range: TextRange }` | record | W U |
| `LinkKind` | `"wiki" \| "markdown"` | enum | W U |
| `Tag` | `{ name: string, range: TextRange, inFrontmatter: boolean }` | record | W U |
| `TaskItem` | `{ status: string (the one character in [ ]), text: string, range: TextRange }` | record | W U |
| `Callout` | `{ kind: string, title: string \| null, folded: boolean \| null, range: TextRange }` | record | W U |
| `BlockId` | `{ id: string, range: TextRange }` | record | W U |

`PropertyValue` is flat because Obsidian properties are flat (text, list, number,
checkbox, date, date and time). Nested YAML is passed as `raw` text. Dates are ISO 8601
strings as written in the file.

### Documents

| Rust type | Serialized shape (TypeScript) | U | Crosses | Row |
|---|---|---|---|---|
| `DocSnapshot` | `{ session: SessionId, noteId: NoteId, update: Uint8Array }` (whole state, Yjs update v1) | record | W B U | P1-05a |
| `DocUpdate` | `{ noteId: NoteId, update: Uint8Array, origin: Origin }` (Yjs update v1) | record | W B U | P1-05a |
| `Origin` | `{ type: "local" } \| { type: "disk" } \| { type: "sync" } \| { type: "agent" }` | enum | W B U | P1-02b |

### Events

| Rust type | Serialized shape (TypeScript) | U | Crosses |
|---|---|---|---|
| `Event` | `{ type: "vaultState", state } \| { type: "scanProgress", done, total } \| { type: "entryCreated", entry, origin } \| { type: "entryRenamed", noteId, from, to, origin } \| { type: "entryDeleted", noteId, path, origin } \| { type: "noteChanged", noteId, origin } \| { type: "noteIdReplaced", old, new } \| { type: "indexUpdated", noteIds } \| { type: "warning", error: CoreError } \| { type: "lagged", missed }` | enum | W U |
| `EventKind` | `"vaultState" \| "scanProgress" \| "entryCreated" \| "entryRenamed" \| "entryDeleted" \| "noteChanged" \| "noteIdReplaced" \| "indexUpdated" \| "warning"` | enum | W U |
| `EventFilter` | `{ kinds: EventKind[], noteIds: NoteId[] \| null }` | record | W U |

### Errors

| Rust type | Serialized shape (TypeScript) | U | Crosses |
|---|---|---|---|
| `ErrorKind` | `"notFound" \| "alreadyExists" \| "invalid" \| "conflict" \| "unsupported" \| "closed" \| "busy" \| "cancelled" \| "storage" \| "corrupt" \| "internal"` | enum | W B U |
| `CoreError` | `{ kind: ErrorKind, code: string, message: string, noteId: NoteId \| null, path: VaultPath \| null, detail: string \| null }` | error enum, one variant per kind | W B U |

### Protocol envelopes (W and B only)

| Rust type | Serialized shape (TypeScript) | Crosses |
|---|---|---|
| `ClientMessage` | `{ type: "request", id: RequestId, request: Request } \| { type: "cancel", id: RequestId }` | W B |
| `Request` | `{ type: "openVault", spec, options } \| { type: "closeVault" } \| { type: "vaultInfo" } \| { type: "list", dir } \| { type: "entry", noteId } \| { type: "idForPath", path } \| { type: "readText", noteId } \| { type: "readBytes", noteId } \| { type: "createNote", path, text } \| { type: "writeFile", path, bytes, overwrite } \| { type: "rename", noteId, to, options } \| { type: "delete", noteId, mode } \| { type: "createFolder", path } \| { type: "metadata", noteId } \| { type: "parseMarkdown", text } \| { type: "openDoc", noteId } \| { type: "applyUpdate", session, update } \| { type: "closeDoc", session } \| { type: "subscribe", filter } \| { type: "unsubscribe", sub }` | W (B: the doc subset) |
| `ServerMessage` | `{ type: "ready", protocolVersion: number, coreVersion: string } \| { type: "reply", id, outcome: Outcome } \| { type: "event", sub, event: Event } \| { type: "docUpdate", session, update: DocUpdate } \| { type: "fatal", message: string }` | W (B: no `event`) |
| `Outcome` | `{ status: "ok", value: Reply } \| { status: "err", error: CoreError }` | W B |
| `Reply` | `{ type: "unit" } \| ({ type: "vaultInfo" } & VaultInfo) \| ({ type: "dirListing" } & DirListing) \| ({ type: "fileEntry" } & FileEntry) \| { type: "maybeNoteId", noteId: NoteId \| null } \| { type: "text", text: string } \| { type: "bytes", bytes: Uint8Array } \| ({ type: "noteMetadata" } & NoteMetadata) \| ({ type: "docSnapshot" } & DocSnapshot) \| { type: "subscribed", sub: SubscriptionId }` | W B |

### UniFFI objects (U only)

| Rust type | Kotlin / Swift | Methods |
|---|---|---|
| `FfiVault` | class `FfiVault` | one per `Request` variant, plus `info`, `ready`, `close`, `subscribe` |
| `FfiDocSession` | class `FfiDocSession` | `snapshot`, `applyUpdate`, `nextUpdate` (async, returns `DocUpdate?`), `close` |
| `FfiSubscription` | class `FfiSubscription` | `next` (async, returns `Event?`), `close` |
| free functions | top-level | `openVault(spec, options)` (async), `parseMarkdown(text)` |

### Reserved: types later rows add

These are not designed here. Each row adds its rows to the tables above in its own pull
request.

| Type | Row | Boundary | Note |
|---|---|---|---|
| `SearchQuery`, `SearchHit`, `LinkRef`, outline and tag records | P1-04b, P5-01 | W U | Index queries |
| `ProposedEdit`, `AgentEvent`, `ToolCall` | P3-06a, P3-07, P3-10 | W U | The agent's diffs and run events |
| `ModelRequest`, `ModelChunk`, `ModelInfo` | P3-01, P3-02 | W, into JS | WebLLM runs in JS, so the web model backend calls out of Wasm. The only W types that flow Rust to JS to Rust inside the worker |
| `SyncStatus` event | P4-08 | W U | |
| `UnlockRequest` (passphrase, passkey PRF output, recovery phrase) | P4-05a/b | W U | The only key-related input that crosses. Zeroized after use, never logged, never in an error. P4-01 defines it |
| `DeviceInfo`, enrolment records | P4-10a | W U | Public keys and labels only |

### What never crosses

- A `yrs::Doc`, a transaction, a `Storage`, an `Env` or any Rust handle other than the
  three UniFFI objects and `CoreWorker`.
- Any key, wrapped key, nonce, plaintext of another device's update, or the index. Keys
  are made and used inside the core (P4-04).
- An `Error`'s `source` as an object. It crosses only as `detail` text.
- Maps. Lists of records are used instead, so that `serde-wasm-bindgen`, JSON and UniFFI
  agree.

`robsidian-sync-worker` is not a core API boundary. It sees only the ciphertext envelopes
P4-02 defines, and does not depend on these types.

### Keeping the list true

P0-03b puts every type in the tables in `robsidian_core::api` and adds a test, run with
`--features ts`, that exports their TypeScript into the web app (path chosen by P0-05a)
and fails if the exported set differs from a list kept next to this note. CI fails when
the generated TypeScript is out of date. The P0-05a round-trip test sends each message
type through `serde-wasm-bindgen` and back in a browser.

## Feature flags of `robsidian-core`

Features add code and never change behaviour. A target difference is a `cfg`, not a
feature.

| Feature | Default | Adds | Targets |
|---|---|---|---|
| `markdown` | yes | `comrak`, `parse_markdown` (P0-04) | all |
| `index` | yes | `rusqlite` with FTS5, the index (P1-04). On Wasm also `sqlite-wasm-rs` with its `wasm-bindgen` feature as a direct dependency | all |
| `uniffi` | no | UniFFI derives on `api` types; enabled by `core-ffi` | native; `compile_error!` on Wasm |
| `ts` | no | `ts-rs` derives and the export test | all (a dev and CI feature) |
| `rt-tokio` | no | `TokioEnv` | native; `compile_error!` on Wasm |
| `fs` | no | real-folder `Storage` with `notify` (P2-04) | native; `compile_error!` on Wasm |
| `test-util` | no | `ManualEnv`, storage fault injection | all |
| `agent` | no | `rig-core`, `rig-durable`, the agent tools (P3) | all |
| `sync` | no | sync engine and crypto through `rencfs` (P4) | all |

`core-wasm` enables `markdown`, `index` (when P1-04 lands) and later `agent` and `sync`.
`core-ffi` adds `uniffi` and `rt-tokio`. `robsidian-desktop` adds `fs`.

## Crate versions

Checked with `cargo search` and `cargo info` on 2 December 2026. Re-check before
pinning, as CLAUDE.md says.

| Crate | Version | Used for | First row |
|---|---|---|---|
| `wasm-bindgen` | 0.2.130 (pinned `=` in the workspace) | `core-wasm` | P0-05b |
| `wasm-bindgen-futures` | 0.4.80 | `WebEnv::spawn` | P0-05b |
| `js-sys`, `web-sys` | 0.3.107 | `WebEnv`, OPFS | P0-05b |
| `serde` | 1.0.229 | every `api` type | P0-03b |
| `serde_bytes` | 0.11.19 | `Bytes` | P0-03b |
| `serde_json` | 1.0.154 | the bridge, tests | P0-05a |
| `serde-wasm-bindgen` | 0.6.5 | `JsValue` conversion | P0-05a |
| `ts-rs` | 12.0.1 | TypeScript from Rust types | P0-03b |
| `uniffi` | 0.33.0 | `core-ffi`; A-02 checks it matches `gobley` | A-02 |
| `thiserror` | 2.0.21 | `Error`, `CoreError` | P0-03b |
| `uuid` | 1.29.3, features `std`, `serde`, no RNG feature | `NoteId`, `VaultId` | P0-03b |
| `async-lock` | 3.5.0 | core state | P0-03b |
| `async-channel` | 2.5.0 | subscriptions, doc update queues | P0-03b |
| `futures-core`, `futures-util` | 0.3.34 | `Stream`, combinators | P0-03b |
| `getrandom` | 0.4.3 (`wasm_js` feature in `core-wasm`; on 0.4 the feature alone is enough) | `Env::fill_random` | P0-03b |
| `unicode-normalization` | 0.1.26 | `VaultPath::key` | P0-03b |
| `yrs` | 0.28.2, default features | documents | P1-02b |
| `comrak` | 1.2.0 | Markdown | P0-04 |
| `rusqlite` | 0.43.0 | index | P1-04a |
| `sqlite-wasm-rs` | 0.6.3, feature `wasm-bindgen` | index on Wasm | P1-04a |
| `tokio` | 1.54.1 | `TokioEnv` only | A-02 |
| `notify` | 9.0.0 | `fs` backend | P2-04 |
| `blocking` | 1.7.0 | executor-independent file I/O in the `fs` backend, a candidate | P2-04 |
| `rig-core` | 0.47.1 | agent | P3-07 |
| `tracing` | 0.1.44 | logs, with no note content | P0-03b |

## Open questions

1. **Where the path map, ids and Yjs documents live natively.** In app data, keyed by
   `VaultId`, keeps the vault folder byte for byte as Obsidian left it, but moving the
   folder loses local ids until sync restores them. In a `.robsidian/` folder inside the
   vault survives a move but adds a folder. This note assumes app data. P1-02a and P2-04
   decide.
2. **Random ids and the genesis rule.** Two devices that import the same vault before
   syncing mint different ids, and one is replaced (`NoteIdReplaced`). A keyed hash of
   the path would make them agree, but breaks when a path is reused after a rename. P1-02a
   decides; this note assumes random ids.
3. **Whether the sync server sees note ids in clear.** P4-01 and P4-02 decide. If not,
   ids are blinded before they leave, and nothing here changes.
4. **`NoteId` names attachments too.** Rename it `FileId`? Kept as `NoteId` to match the
   plan's wording.
5. **The vault's private state:** a second `Storage`, or a SQLite database in OPFS and on
   disk. P0-S1 and P1-01a decide; `VaultConfig.state` changes type if so.
6. **Several tabs on the web.** OPFS sync access handles are exclusive. One owning tab
   with `Busy` for the others, a `SharedWorker`, or a leader tab that serves the others.
   P0-S1 decides.
7. **Bytes on the JSON bridge.** `serde_bytes` writes `number[]` to JSON, three to four
   times larger than the data. Base64, or a binary channel in the webview. P2-01 decides.
   A `Bytes` type cannot switch on `is_human_readable`, because `serde-wasm-bindgen` also
   reports human-readable and would then send base64 to the worker.
8. **Pull or callback events on UniFFI.** This note picks pull. A-01 confirms.
9. **UniFFI derives in the core or mirror types in `core-ffi`.** This note picks derives
   in the core behind a feature, so there is one list of types. If UniFFI's rules start
   to bend the Rust API, mirror types in `core-ffi` are the fallback.
10. **Internally tagged enums and bytes.** `serde`'s internally tagged enums buffer their
    content before deserializing it. The P0-05a round-trip test must show that a
    `Uint8Array` inside a tagged message still arrives as bytes through
    `serde-wasm-bindgen` (it did through `serde_json` in the probe). If not, P0-05a moves
    to adjacently tagged enums (`{ type, data }`).
11. **Cancelled writes.** A write that has started finishes after its caller is
    cancelled. Should the caller learn that it went through? Today it gets `Cancelled`
    and an `EntryCreated` or `NoteChanged` event.
12. **Swift offsets.** UTF-16 offsets suit CodeMirror and Kotlin. Swift converts through
    `String.UTF16View`. I-01 checks the cost.
