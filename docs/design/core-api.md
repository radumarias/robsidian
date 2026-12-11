# Core API: the public surface of `robsidian-core`

Row: P0-03a ([#3](https://github.com/radumarias/robsidian/issues/3)). Status: revised
after the advisor's review (see [Advisor review](#advisor-review)), then corrected by
P0-03b where the skeleton showed a better shape (see
[Changes made by P0-03b](#changes-made-by-p0-03b)) and by P0-05a, which specified the
worker protocol in [worker-protocol.md](worker-protocol.md) (see
[Changes made by P0-05a](#changes-made-by-p0-05a)).

This note fixes the shape of `robsidian-core` before code depends on it: the vault
handle, file ids, paths, the storage trait (as a sketch), errors, events, the async
model, the web's multi-tab model, feature flags, and every type that crosses a
boundary. P0-03b builds the skeleton from it.

Two notes are written next to this one and own details it only references:

- `docs/design/storage.md` (P1-01a): the `Storage` trait in full, `StateStore`, the
  browser backend, the vault registry.
- `docs/design/document-model.md` (P1-02a): the path map, lineage, the genesis rule, id
  replacement, how outside changes are diffed in.

## Decisions in one list

1. The core is plain Rust with no FFI exports of its own. `core-wasm` and `core-ffi` are
   thin facades over one Rust API.
2. One `Vault` handle per open vault: cheap to clone, `Send + Sync` natively, every
   method an `async fn` taking `&self`.
3. `FileId` is 128 random bits in UUID version 4 layout, written as a lowercase
   hyphenated string. It names notes and attachments. It is never stored in a file,
   never derived from a path, and never leaves the device outside the encrypted
   envelope.
4. `VaultPath` is a validated, vault-relative, `/`-separated UTF-8 path. Names are kept
   exactly as storage reports them. Its `Debug` output is redacted.
5. Host-implemented traits (`Storage`, `Env`, later model backends and `Transport`) are
   object-safe and return `BoxFuture`, with a `MaybeSend` bound that is `Send` natively
   and nothing on Wasm, using the same `cfg` as Rig's `WasmCompatSend`.
6. The core never names tokio and never creates threads. A host `Env` spawns tasks, runs
   blocking work, sleeps, yields, tells the time and gives random bytes for ids.
7. One error enum, `Error`. At a boundary it becomes `CoreError`: one variant per
   `ErrorKind`, each with a closed `ErrorCode`, `retryable`, and fields marked safe or
   not safe for an error report.
8. Vault events are a stream per subscription; they may be dropped under load and are
   then replaced by `Lagged`. A document session has its own stream of `Update` and
   `Reset`, never dropped.
9. On the web, every tab runs the same worker. The leader, chosen with a Web Lock per
   vault, runs the core; the other tabs forward over a `BroadcastChannel`, except
   requests that need no vault, which each tab's worker answers itself. Each core
   instance has a random `epoch`; a new epoch tells clients to reopen what they had open.
10. Every boundary type lives in `robsidian_core::api`. The tables in
    [What crosses a boundary](#what-crosses-a-boundary) are the full list; a type not in
    them does not cross. Text offsets are UTF-16 code units; Yjs updates are format v1.

## Rows this note serves

| Row | What it takes from here |
|---|---|
| P0-03b | Everything below, as stubs that build for native and `wasm32-unknown-unknown` |
| P0-04 | `NoteMetadata` and its parts, `TextRange` in UTF-16, `parse_markdown` |
| P0-05a | The requests and replies, `ClientMessage`, `ServerMessage`, `TabMessage`, ordering, two-stage parsing, serializer settings; specified in [worker-protocol.md](worker-protocol.md) |
| P0-05b | `CoreWorker` and the worker glue |
| P1-01a/b | The storage sketch, `StateStore` as an opaque type, `StorageSpec::Browser`, lock and pool names per `VaultId` |
| P1-02a/b | `FileId` rules, `LineageId`, `DocSnapshot` with a state vector, `DocEvent::Reset`, `FileIdReplaced` and the alias table |
| P1-04a | Index queries are `async fn` on `Vault`, wait for `Ready`, and run through `Env::spawn_blocking` natively |
| P1-05a | `open_doc`, `apply_update` with a lineage, `DocEvent`, echo suppression by `SessionId` |
| P1-07, P1-09 | Where UI state lives; the reserved vault-data requests |
| P1-08a/b | `rename`, `rename_folder`, `delete_folder`, the folder events |
| P1-15a/b | Import and export as batches of `WriteFile` and `ReadBytes` |
| P2-01, A-04, I-03 | Boundary B: the editor-host subset, the base64 bridge codec, the attachment URL scheme |
| P3-01, P3-07 | `MaybeSend`, `BoxFuture` and `spawn_blocking` for model backends and the agent |
| P4-01, P4-02, P4-08 | `FileId` and `VaultId` are vault secrets; the reserved `Transport` trait |
| A-01, A-02, I-01 | The UniFFI facade; A-02 adds the UniFFI derives |

## Crate layout

```
robsidian-core        all logic; no FFI exports
  ├─ robsidian-core-wasm   wasm-bindgen facade (CoreWorker) and WebEnv; runs in a Web Worker
  ├─ robsidian-core-ffi    UniFFI facade for Android and iOS (A-02)
  └─ robsidian-desktop     calls robsidian-core in process; GpuiEnv
robsidian-sync-worker  does not depend on these types (see "What never crosses")
```

| Module of `robsidian-core` | Holds |
|---|---|
| `api` | Every boundary type: ids, paths, records, `Event`, `DocEvent`, `CoreError`, `Request`, `Reply`, the message envelopes |
| `vault` | `Vault`, `VaultConfig`, `DocSession`, `Subscription` |
| `storage` | The `Storage` trait, `StorageCaps`, `StorageError`, `StateStore` (P1-01a); `MemoryStorage` (P1-01b) |
| `env` | `Env`, `MaybeSend`, `MaybeSync`, `BoxFuture`, `BoxStream`, `TokioEnv` (feature) |
| `error` | `Error`, `Result`, the mapping to `CoreError` |
| `markdown` | `parse_note`, the metadata types (P0-04) |
| `index` | The in-memory index: schema, `Index::apply`, link resolution (P1-04a, [index.md](index.md)); the queries are `index::query` and `Vault`'s query methods (P1-04b) |
| `agent` | The agent's tools and `ToolScope`, feature `agent` (P3-06a, [agent-tools.md](agent-tools.md)); the loop `AgentLoop` and its run log, with the kill hook and the scripted model under `test-util` (P3-07, [agent-loop.md](agent-loop.md)) |
| `sync` | A later row |

`api` types are also the domain types where possible (`FileId`, `VaultPath`). There is
no second set of transfer types to keep in step.

## Async model

### The rule

Natively, every public future of the core is `Send` and `Vault` is `Send + Sync`. UniFFI
needs this: its `RustFuture` requires `Future + Send` (`uniffi_core` 0.33.0,
`ffi/rustfuture/mod.rs`) and its objects `Send + Sync`.

On `wasm32-unknown-unknown` nothing has to be `Send`. A browser backend may hold
`JsValue`s, `Rc`s and `web_sys` handles. The core runs on one thread, in one worker.

Both hold because the core's own state is always thread-safe (`Arc`, `async_lock`,
atomics; never `Rc` or `RefCell`), and the only non-`Send` values come from host traits
whose bounds relax on Wasm.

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
// BlockingTask: Box<dyn FnOnce() + Send + 'static> natively, Box<dyn FnOnce() + 'static> on Wasm.

#[cfg(all(target_family = "wasm", target_feature = "atomics"))]
compile_error!("robsidian-core assumes single-threaded wasm; +atomics is not supported");
```

The guard fires only where `cfg` reports `atomics`, which is nightly. On stable rustc
1.100.1, `-C target-feature=+atomics` is an unstable feature that `cfg` does not see, so
the build goes on; a threaded Wasm build needs nightly and `-Zbuild-std` anyway.

`dyn Error + MaybeSend` is not allowed (only auto traits can be added to a trait
object), so boxed error sources are always `Box<dyn std::error::Error + Send + Sync>`. A
JS error becomes a string where the Wasm backend catches it.

### Host traits are object-safe and return `BoxFuture`

The core holds every host implementation as `Arc<dyn Trait>`. `async fn` in a trait is
not object-safe, and a caller cannot require its future to be `Send` on stable Rust
without naming each method. So host traits return `BoxFuture`, as Rig does for its own
stores:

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

Each trait has few implementations and each call does I/O, so the box costs nothing
that matters. `dynosaur` 0.3.1 could generate a boxed twin of an `async fn` trait; one
hand-written trait is simpler than two kept in step.

Methods of the core's own types (`Vault`, `DocSession`) are plain `async fn`. Their
futures are `Send` natively because everything they hold across an `.await` is.

Checked on the pinned toolchain (rustc 1.100.1) before writing: a `Vault` holding
`Arc<dyn Storage>` built natively with a `#[uniffi::export] async fn` and a compile-time
`Send` assertion on a `Vault` future, and for `wasm32-unknown-unknown` with a storage
holding an `Rc` under a `#[wasm_bindgen] async fn`.

### `Env`: what the core asks of the host

```rust
pub trait Env: MaybeSend + MaybeSync + 'static {
    /// Runs a background task to completion. Natively it may run on any thread.
    fn spawn(&self, task: BoxFuture<'static, ()>);
    /// Runs blocking work (SQLite calls, parsing a large batch of files) off the async
    /// threads. On Wasm it runs inline and then yields.
    fn spawn_blocking(&self, work: BlockingTask) -> BoxFuture<'static, ()>;
    /// Wall-clock time in milliseconds since the Unix epoch.
    fn now(&self) -> Timestamp;
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()>;
    /// Gives way to the host's event loop, so that queued requests are handled.
    fn yield_now(&self) -> BoxFuture<'static, ()>;
    /// Random bytes for ids and epochs. Never used for keys: crypto code takes its
    /// randomness from the OS through rencfs and getrandom (P4-04).
    fn fill_random(&self, buf: &mut [u8]);
}

/// Helper on top of `spawn_blocking` that returns a value through a oneshot channel.
/// `Err(Error::Cancelled)` when the host dropped the work without finishing it.
pub async fn blocking<T: MaybeSend + 'static>(
    env: &dyn Env,
    work: impl FnOnce() -> T + MaybeSend + 'static,
) -> Result<T>;
```

| Implementation | Where | `spawn` | `spawn_blocking` | `yield_now` | `fill_random` |
|---|---|---|---|---|---|
| `TokioEnv` | core, feature `rt-tokio`, native | `tokio::spawn` on a runtime the host owns | `tokio::task::spawn_blocking` | `tokio::task::yield_now` | `getrandom` |
| `GpuiEnv` | `robsidian-desktop` | GPUI background executor | GPUI background executor | executor yield | `getrandom` |
| `WebEnv` | `robsidian-core-wasm` | `wasm_bindgen_futures::spawn_local` | inline, then `yield_now` | a macrotask (`MessageChannel` post, or `scheduler.yield()` where present) | `crypto.getRandomValues` |
| `ManualEnv` | core, feature `test-util` | a local queue the test drives | inline | `Pending` once | seeded generator |

`yield_now` is a host method because `wasm-bindgen-futures` runs tasks in microtasks: a
self-waking future is polled again before the worker reads its next `message` event.
Only a macrotask lets a request in during a long scan or index build. Long loops in the
core call `env.yield_now().await` every few milliseconds of work.

`ManualEnv` makes time, task order and ids deterministic for the P1-02c property tests
and the P4-12 simulation tests.

P4-08 adds a second host trait in the same style, `Transport`, which carries only
ciphertext envelopes to the sync service. It is reserved here and not designed.

### Rules for code in the core

1. Never hold a `yrs` transaction, a `std::sync` lock guard or a `RefCell` borrow across
   an `.await`. State held across an `.await` sits behind `async_lock`. Clippy's
   `await_holding_lock` and `await_holding_refcell_ref` are denied in `crates/core`.
2. No `Rc`, `RefCell` or `thread_local!` in core state. They belong only in Wasm
   backends and facades.
3. Blocking calls (every `rusqlite` call, CPU work over many files) go through
   `Env::spawn_blocking` or `blocking`.
4. Dropping a future cancels it. A read just stops. A write that has started is finished
   in a spawned task, so a cancelled caller never leaves a half-applied change (see
   [Cancellation](#cancellation)).
5. Channels and locks are executor-independent: `async-channel`, `async-lock`. No tokio
   type appears in a signature.
6. `yrs` observers capture only `Send + Sync` values (an `Arc`, a channel sender), so the
   core compiles whether or not another crate turns on `yrs/sync`.
7. `tracing` fields never hold a path, a title, note text, a key, a `FileId` or a
   `VaultId`. Logs may be attached to an error report.
8. P0-03b adds a native test that asserts `Send` on the future of every public `async
   fn`, and CI builds the core for both targets (P0-02).

### The hosts

| Host | Thread model | How core futures are driven |
|---|---|---|
| Web | One dedicated worker per tab. The leader tab's worker runs the core; the others forward to it (see [Several tabs](#several-tabs-on-the-web)). The UI thread never loads Wasm | `CoreWorker` spawns each request with `spawn_local` and posts the reply |
| Desktop | GPUI process, many threads | GPUI tasks `.await` `Vault` methods; the editor webview goes through boundary B |
| Android, iOS | Kotlin coroutines, Swift concurrency | UniFFI polls the `RustFuture`; background tasks run on a tokio runtime `core-ffi` starts once |

The core needs no tokio reactor, so UniFFI exports need no `async_runtime` attribute.

## Vault

### Handle and lifecycle

```rust
#[derive(Clone)]
pub struct Vault { inner: Arc<VaultInner> }   // Send + Sync natively

#[non_exhaustive]
pub struct VaultConfig {
    /// The vault's files: what the user sees and Obsidian opens.
    pub files: Arc<dyn Storage>,
    /// Private state: path map, alias table, Yjs documents, index. The agent's run log is
    /// rig-durable's own database beside it: a file of its own, `agent.sqlite3`, next to the
    /// state natively and in the vault's own OPFS pool on the web (P3-07, P3-07b,
    /// agent-loop.md).
    /// Opaque here; P1-01a defines it. On the web it shares one SQLite database with
    /// `files`; natively it lives in app data, keyed by `VaultId`, outside the vault.
    pub state: StateStore,
    pub env: Arc<dyn Env>,
    pub options: VaultOptions,
}

impl VaultConfig {
    pub fn new(files: Arc<dyn Storage>, state: StateStore, env: Arc<dyn Env>) -> Self;
    /// Files and state in one SQLite database (the web): a note's write and its record
    /// commit in one transaction, with no op-log row (P1-02b).
    pub fn from_sqlite(vault: SqliteVault, env: Arc<dyn Env>) -> Self;
    pub fn with_options(self, options: VaultOptions) -> Self;
}

impl Vault {
    /// Loads the path map and starts the scan. Returns once reads by id work.
    /// Natively, fails with `Busy` when another process has the vault open.
    pub async fn open(config: VaultConfig) -> Result<Vault>;
    pub fn info(&self) -> VaultInfo;
    pub fn state(&self) -> VaultState;
    /// Resolves when the first scan and index build are done.
    pub async fn ready(&self) -> Result<()>;
    /// Flushes pending writes, ends sessions and subscriptions. Idempotent.
    /// After it, every method returns `Error::Closed`.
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
| `Opening` | Nothing yet; `open` has not returned |
| `Scanning` | Reads, writes and doc sessions. Index queries wait for `Ready`. `ScanProgress` reports the scan |
| `Ready` | Everything |
| `Closing`, `Closed` | Nothing; calls return `Error::Closed` |
| `Failed` | Only `info` and `close`. A `Warning` event carried the cause |

During the scan the core lists every file, matches it against the path map, gives new
files a `FileId`, diffs files changed outside the app into their Yjs documents
(P1-02a), and builds the index, yielding to the host as it goes.

A vault dropped without `close` stops its background tasks, but pending debounced writes
are lost. Hosts call `close` (on the web, the last client leaving or `pagehide` of the
leader tab). Crash safety of writes is P1-15a's.

### Vaults: creating, listing, deleting

`VaultId` is minted by the core, from `Env::fill_random`, when a vault is created (web)
or when a folder is first opened on this device (native). It is stored in the vault
registry and in the vault's `StateStore`. It is local and permanent: it names the
vault's state, its Web Lock and its OPFS pool directory, and it never leaves the device.
The id a synced vault has on the account side is a different type that P4-01 defines.

Listing, creating and deleting vaults happen before any vault is open, against the
vault registry that P1-01a places. The requests are `ListVaults`, `CreateVault` and
`DeleteVault` (shapes in [worker-protocol.md](worker-protocol.md); P1-01b implements
them). `DeleteVault` destroys user data: the UI asks the user to
confirm, and no agent tool may call it.

### Methods

Reads and writes go by `FileId`. Paths are used to create, rename and look up.

```rust
impl Vault {
    // Tree
    pub async fn list(&self, dir: Option<&VaultPath>) -> Result<DirListing>;
    pub async fn entry(&self, id: FileId) -> Result<FileEntry>;
    pub async fn id_for_path(&self, path: &VaultPath) -> Result<Option<FileId>>;

    // Content
    pub async fn read_text(&self, id: FileId) -> Result<String>;
    pub async fn read_bytes(&self, id: FileId) -> Result<Vec<u8>>;
    pub async fn create_note(&self, path: VaultPath, text: String) -> Result<FileEntry>;
    pub async fn write_file(&self, path: VaultPath, bytes: Vec<u8>, overwrite: bool,
        modified: Option<Timestamp>) -> Result<FileEntry>;
    pub async fn rename(&self, id: FileId, to: VaultPath, options: RenameOptions)
        -> Result<FileEntry>;
    pub async fn delete(&self, id: FileId, mode: DeleteMode) -> Result<()>;

    // Folders
    pub async fn create_folder(&self, path: VaultPath) -> Result<()>;
    pub async fn rename_folder(&self, from: VaultPath, to: VaultPath, options: RenameOptions)
        -> Result<()>;
    pub async fn delete_folder(&self, path: VaultPath, mode: DeleteMode) -> Result<()>;

    // Metadata (P0-04)
    pub async fn metadata(&self, id: FileId) -> Result<NoteMetadata>;

    // Documents (P1-02b, P1-05a)
    pub async fn open_doc(&self, id: FileId) -> Result<(DocSession, DocSnapshot)>;

    // Events
    pub fn subscribe(&self) -> Subscription;

    // Proposed edits of agent tools (P3-06a, agent-tools.md). Not behind `agent`.
    pub async fn propose_edit(&self, id: FileId, request: EditRequest, key: Option<String>)
        -> Result<ProposedEdit>;
    pub async fn proposal(&self, id: ProposalId) -> Result<ProposedEdit>;
    pub async fn proposals(&self, file: Option<FileId>) -> Result<Vec<ProposedEdit>>;
    pub async fn accept_edit(&self, id: ProposalId) -> Result<ProposedEdit>;
    /// Accepts only these hunks (P3-09): the same flow, all or nothing.
    pub async fn accept_edit_hunks(&self, id: ProposalId, hunks: Vec<u32>) -> Result<ProposedEdit>;
    pub async fn reject_edit(&self, id: ProposalId) -> Result<ProposedEdit>;
    // Proposals of other kinds (P3-06b): decided whole, with `accept_edit` and `reject_edit`.
    pub async fn propose_create(&self, path: VaultPath, text: String, summary: Option<String>,
        key: Option<String>) -> Result<ProposedEdit>;
    pub async fn propose_move(&self, id: FileId, to: VaultPath, summary: Option<String>,
        key: Option<String>) -> Result<ProposedEdit>;

    // Added by later rows in the same style:
    // P1-03:         resolve_link, resolve_target, resolve_all_links (link-resolution.md)
    // P1-04b: backlinks, outgoing_links, unresolved_links, unlinked_mentions, tags,
    //   files_with_tag, aliases, outline, tasks, search (index.md, "Queries")
    // P1-06c: resolve_targets, suggest_links (link-resolution.md, "For the editor")
    // P5-06: graph (index.md, "The graph")
    // P5-01c: query (query-language.md); search is the same executor, case ignored, best first
    // P5-04b: kanban_board, kanban_edit (kanban-format.md, "The board view")
    // P1-07, P1-09:   get_vault_data, set_vault_data
}

/// Needs no vault. The P0-05b shell parses a pasted note with it (`ParseMarkdown`).
/// P0-04 named it `robsidian_core::markdown::parse_note`.
pub fn parse_note(text: &str) -> NoteMetadata;
```

Every method that takes a `FileId` first resolves it through the alias table, so an id
that was replaced (see [FileId](#fileid)) keeps working.

A note's text is its Yjs document (document-model.md): the file follows it, behind by at
most the write debounce, and a change made to the file outside the app is merged into the
document before a read returns. `read_text` returns the document's text. Edits reach
storage after `VaultOptions::write_debounce_ms` without further edits, and on `close`.
A note whose file is not UTF-8 is held as bytes: `read_text` and writes to its text fail
with `denied`/`notEditable` until a text file replaces it.

`write_file` onto the path of a note is treated like a change made outside the app: the
new text is diffed into the document by document-model.md's rules, so open editors see an
edit, not a replacement. It reports `Local`. Agent tools never call it: they only read or
propose (agent-tools.md). A
file at the path that the core does not track yet is imported first, so the path counts
as taken: `alreadyExists` without `overwrite`. `modified` is accepted and not applied
yet: the file gets the time of the write.

`create_note`'s text is the note's genesis (document-model.md, "Genesis"): two devices
that create a note with the same text at the same path end with one note.

`rename` and `rename_folder` with `update_links: true` rewrite links so that every link
that named a file still names it, in the same commit as the move (P1-08a; the rules are in
link-resolution.md, "Rewriting links"). The edits reach open editors as updates they did
not make. While a note's document has not arrived (an attached vault before its first
download) such a rename fails with `busy`, retryable; a note whose file is no longer UTF-8
is skipped with a `notEditable` warning. A folder rename is one write on the folder's entry
in the path map, so what is under it moves with it; the link rewrite still looks at each
note that may link into it. Folders have an internal id that never crosses a
boundary: folders cross as `VaultPath`. `rename_folder` and `delete_folder` act on
everything under the folder as one operation; the events are one `Folder*` event for the
folder, and no `Entry*` event for what the folder's event already covers. `delete` and
`delete_folder` first merge a change made outside to the file of an attachment they delete
(P1-02h), so a file that cannot be read fails the delete with its storage error before
anything is deleted; for a folder, the merges of the files before it stay.

A local create, rename or restore onto a name a sibling holds is refused on every backend,
as storage.md's collision rule says: the same name is `alreadyExists`, the same key only
(case or Unicode normalization) is `invalid`/`nameCollision`. The entry itself does not
count, so a case-only rename works.

A delete of a note whose document this device does not hold yet (an attached vault
before its first download) fails with `busy`, retryable, because the tombstone records
the document's state vector. P4-12 gives it its own code, `syncPending`.

`DeleteMode::Trash` moves into the vault's `.trash/` folder, as Obsidian's "move to
Obsidian trash" setting does. `Permanent` removes.

Import and export (P1-15) are batches of `write_file` and `read_bytes` driven by the UI,
which reads dropped files or builds the zip itself. No JS file handle enters the core.

### Where UI state lives

| State | Where | Synced |
|---|---|---|
| Window layout, open tabs, pane sizes, theme | The UI: `localStorage` keyed by `VaultId` on the web, GPUI app state on desktop, platform preferences on mobile | no |
| App settings that are not about a vault | The UI, the same way | no |
| Bookmarks, favourites, projects, template settings: data about a vault that should follow it | The vault's `StateStore` through reserved requests `GetVaultData { key }` and `SetVaultData { key, value }`, with JSON text values. P1-07 and P1-09 add them | later, encrypted with the vault |
| `.obsidian/` | Left as it is. Read-only import of Obsidian's bookmarks is a P1-09 choice | n/a |

### Document sessions

The editor keeps a `yjs` document and the core a `yrs` document. They exchange Yjs
updates, format v1 (the `yjs` default, used by `y-codemirror.next`).

```rust
pub struct DocSession { /* vault, file id, session id */ }

impl DocSession {
    pub fn id(&self) -> SessionId;
    pub fn file_id(&self) -> FileId;
    /// A Yjs v1 update made by this session's editor against `lineage`.
    /// A stale lineage fails with `Conflict`/`lineageChanged`; a `Reset` follows.
    pub async fn apply_update(&self, lineage: LineageId, update: Vec<u8>) -> Result<()>;
    /// Changes from every other origin. Never dropped.
    pub fn events(&self) -> DocEventStream;   // Stream<Item = DocEvent>
    pub async fn close(self) -> Result<()>;
}

pub struct DocSnapshot {
    pub session: SessionId,
    pub file_id: FileId,
    pub lineage: LineageId,      // the Yjs history this state belongs to (P1-02a)
    pub update: Vec<u8>,         // whole state as one v1 update
    pub state_vector: Vec<u8>,   // the core's v1 state vector
}

pub enum DocEvent {
    Update { file_id: FileId, update: Vec<u8>, origin: Origin },
    Reset { snapshot: DocSnapshot },
}
```

How the editor uses a snapshot, on open and on `Reset`:

- **Same lineage as the editor's document:** keep the `Y.Doc` (and its undo stack),
  apply `snapshot.update`, then send
  `Y.encodeStateAsUpdate(doc, snapshot.stateVector)` with `apply_update` so the core
  gets whatever it lacks.
- **Different lineage, or no document yet:** replace the `Y.Doc` with a new one built
  from `snapshot.update`.

`Reset` is sent when the file's id is replaced, when P1-02a's rules give the file a new
lineage, and when the core cannot otherwise bring the session up to date. After a new
[epoch](#several-tabs-on-the-web) the client reopens its sessions itself and treats the
new snapshot the same way.

Queued updates of one session are merged (`yrs::merge_updates_v1`) only within a run of
the same origin, so an `Origin` still describes every byte it is attached to. An update
a session sends is not echoed back to it. The core creates `yrs` documents with
`OffsetKind::Utf16`, so offsets it computes match the editor's. The name of the shared
text, client ids and garbage collection are P1-02a's.

### Cancellation

Cancel is best effort:

| When the cancel arrives | Reply |
|---|---|
| Before the request started | `cancelled` |
| During a read | `cancelled` |
| During a write that has not committed | The write is abandoned; `cancelled` |
| After a write committed | The normal `Ok` reply. `cancelled` is never sent for a change that happened |

Only writes are finished in a spawned task after their caller is gone; reads just stop.

## FileId

```rust
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(uuid::Uuid);

impl FileId {
    pub fn generate(env: &dyn Env) -> FileId;       // 16 bytes from env.fill_random
    pub fn parse(s: &str) -> Result<FileId, Error>; // canonical form only
}
impl Display for FileId { /* lowercase hyphenated */ }
// serde: #[serde(try_from = "String", into = "String")]
```

| Question | Answer |
|---|---|
| What it identifies | Every file the core tracks: notes and attachments. Folders have no id |
| Format | 128 bits in UUID version 4 layout (122 random bits) |
| Text form | Lowercase hyphenated, 36 characters: `0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44` |
| Parsing | Only the canonical form parses, so the string is a stable key in Yjs maps, SQLite and JS `Map`s |
| Generation | `uuid::Builder::from_random_bytes(bytes).into_uuid()` with bytes from `Env::fill_random`. `uuid` is built with no RNG feature, which keeps it building on Wasm |
| Why random | Nothing in it says when or where it was made. A v7 id would carry its creation time |
| Why not from the path or title | Paths change, and a title is secret |
| Secrecy | A `FileId` is vault-secret metadata, like a path. It never leaves the device outside the encrypted envelope. The sync service addresses objects by separate random object ids or by an HMAC under a vault-derived key; P4-01 and P4-02 choose. It is not safe in an error report or a log |
| Where it is stored | In the path map in the vault's `StateStore` (P1-02a). Never in the file: a vault opens unchanged in Obsidian |
| Stability | Assigned the first time the core sees a file with no entry in the path map. Kept through edits, renames, moves and restarts. Never reused after a delete |
| Replacement | Two cases, and never otherwise (document-model.md, "When a `FileId` is replaced"). In bulk when a device attaches to a synced vault: each local file matched by the genesis rule takes the shared id; those ids were never uploaded, and a local alias `old → new` is kept. At any later time, when two files created at one path are merged (the same daily note made offline on two devices): the loser's id may already be uploaded, and its tombstone in the path map is the synced alias. Every API entry resolves an id through both, the alias first and then the entry's twin group, and `FileIdReplaced { old, new }` is sent. Open sessions on `old` get a `Reset` with the new document, except after a join's R0, which keeps the joiner's document and its lineage under the new id: those sessions go on with no `Reset` (P1-02d). The match is made by clients on the decrypted path map, never by the server |

| Other id | Format | Scope |
|---|---|---|
| `VaultId` | Same as `FileId` | Local and permanent (see [Vaults](#vaults-creating-listing-deleting)). Vault-secret |
| `LineageId` | Same as `FileId` | One local Yjs history of one note: random, stored with the document, never synced, new only when the core replaces its document instead of merging into it (document-model.md, "Lineage"). The same after a leader change; the keeper's after a merge |
| Yjs client id | 53 random bits from `Env::fill_random` | One writer of one loaded document. Drawn again each time a document is loaded and never stored; `Doc::new`, `ClientID::random` and `yrs::UndoManager::new` are not used in the core |
| `ClientId` | 32 lowercase hex characters (16 random bytes) | One tab's connection to the core. Made by the tab's worker. Never stored |
| `Epoch` | 16 lowercase hex characters (8 random bytes) | One running core instance. Never stored |
| `SessionId(u32)` | Counter from 1 | One document session in one epoch |
| `SubscriptionId(u32)` | Counter from 1 | One subscription in one epoch |
| `RequestId(u32)` | Chosen by the client | Unique per `ClientId`; the core keys requests by `(ClientId, RequestId)` |
| `UploadId(u32)` | Counter from 1 | One chunked upload in one epoch |

## Paths

```rust
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VaultPath(String);   // serde: try_from = "String", into = "String"

impl VaultPath {
    pub fn new(s: impl Into<String>) -> Result<VaultPath, Error>;
    pub fn as_str(&self) -> &str;          // the only way to the text; no Display
    pub fn parent(&self) -> Option<VaultPath>;
    pub fn file_name(&self) -> &str;
    pub fn extension(&self) -> Option<&str>;
    pub fn join(&self, segment: &str) -> Result<VaultPath, Error>;
    /// NFC plus case folding. Finds collisions on case-insensitive storage and is used
    /// by link resolution (P1-03). Never a stored name.
    pub fn key(&self) -> PathKey;
    /// Problems that would stop the file working on another OS or in Obsidian.
    pub fn portability(&self) -> Vec<PathWarning>;
}

impl fmt::Debug for VaultPath {
    // Prints `VaultPath(<23 bytes>)`, never the text, so `{:?}` of an Error or a struct
    // holding a path is safe to log.
}
```

Rules checked by `VaultPath::new`:

- Relative to the vault root; `/` separates segments; no leading or trailing `/`.
- Not empty. No empty, `.` or `..` segment. No `\0`. No `\` (a Windows backend turns `\`
  into `/` before building a `VaultPath`).
- Valid UTF-8. A file whose name is not UTF-8 is skipped by the scan and reported in a
  `Warning`.

Names are kept exactly as storage reports them, including case and Unicode
normalization (macOS may report NFD). The core never renames a file to normalize it.

`portability()` warns, and the UI asks, when the app is about to create a name with
`* " \ < > : | ?`, a Windows reserved name, a trailing dot or space, or `# ^ [ ] |`,
which break wikilinks. Existing names are accepted.

A path with a segment starting with `.` (`.obsidian/`, `.trash/`, `.git/`) is not a
note. The core does not index it and never writes into it, except `.trash/` for
`DeleteMode::Trash`.

A note is a file whose extension is `md`, compared without case. Other files are
attachments. Canvas files get their own kind in phase 7.

## Storage (sketch)

P1-01a owns `Storage` and `StateStore` ([storage.md](storage.md)) and keeps `Storage` in
the same shape as rencfs issue #111 (E-07a). P0-03b built the stub in that note's shape,
so this section only summarizes it:

```rust
pub trait Storage: MaybeSend + MaybeSync + 'static {
    fn caps(&self) -> StorageCaps;
    fn stat<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<Option<FileStat>, StorageError>>;
    fn read<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<Vec<u8>, StorageError>>;
    fn write<'a>(&'a self, path: &'a VaultPath, data: Vec<u8>, when: WriteCondition)
        -> BoxFuture<'a, Result<FileStat, StorageError>>;
    fn rename<'a>(&'a self, from: &'a VaultPath, to: &'a VaultPath, overwrite: bool)
        -> BoxFuture<'a, Result<(), StorageError>>;
    fn remove_file<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<(), StorageError>>;
    fn remove_dir<'a>(&'a self, path: &'a VaultPath, recursive: bool)
        -> BoxFuture<'a, Result<(), StorageError>>;
    fn create_dir_all<'a>(&'a self, path: &'a VaultPath)
        -> BoxFuture<'a, Result<(), StorageError>>;
    fn list<'a>(&'a self, dir: Option<&'a VaultPath>, recursive: bool)
        -> BoxFuture<'a, Result<Vec<DirEntry>, StorageError>>;
    fn close(&self) -> BoxFuture<'_, Result<(), StorageError>>;
    // Defaulted: read_range (read, then slice), watch (None).
    // P1-01b adds create_writer, batch and open_file with their types.
}

pub struct FileStat { pub kind: EntryKind, pub size: u64, pub modified: Timestamp,
                      pub version: Option<Version>, pub identity: Option<FileIdentity> }
pub enum EntryKind { File, Dir, Other }
pub struct Version(pub Box<[u8]>);        // compared for equality only
pub struct FileIdentity(pub Box<[u8]>);   // compared for equality only
pub enum WriteCondition { Any, CreateNew, Unchanged(FileStat) }
pub struct DirEntry { pub path: VaultPath, pub stat: FileStat }
pub enum StorageEvent { Changed { path }, Removed { path }, Renamed { from, to }, Rescan }
pub struct StorageError { pub kind: StorageErrorKind, pub source: Option<BoxError> }
```

`StorageError` is its own type so that rencfs can implement the trait without depending
on Robsidian. The core maps it into `Error` with storage.md's table; the caller fills in
the `target` with `Error::with_target`.

`StateStore` is a placeholder until P1-01b: `StateStore::memory(&dyn Env)` mints a
`VaultId` and holds it, nothing else. `MemoryStorage` and the browser backend are
P1-01b's.

## Errors

### Inside Rust

```rust
pub type Result<T, E = Error> = core::result::Result<T, E>;
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("not found ({code})")]          NotFound { code: ErrorCode, target: Target },
    #[error("already exists ({code})")]     AlreadyExists { code: ErrorCode, target: Target },
    #[error("invalid input ({code})")]      Invalid { code: ErrorCode, target: Target },
    #[error("changed meanwhile ({code})")]  Conflict { code: ErrorCode, target: Target },
    #[error("not supported ({code})")]      Unsupported { code: ErrorCode },
    #[error("not allowed ({code})")]        Denied { code: ErrorCode, target: Target },
    #[error("the vault is not open")]       Closed,
    #[error("the vault is open elsewhere")] Busy,         // web: only DeleteVault
    #[error("interrupted ({code})")]        Interrupted { code: ErrorCode },  // web only
    #[error("cancelled")]                   Cancelled,
    #[error("storage failed ({code})")]
    Storage { code: ErrorCode, target: Target, #[source] source: Option<BoxError> },
    #[error("data is damaged ({code})")]
    Corrupt { code: ErrorCode, target: Target, #[source] source: Option<BoxError> },
    #[error("internal error ({code})")]
    Internal { code: ErrorCode, #[source] source: Option<BoxError> },
}

pub enum Target { None, File(FileId), Path(VaultPath), Session(SessionId) }

impl Error {
    pub fn kind(&self) -> ErrorKind;
    pub fn code(&self) -> ErrorCode;
    pub fn is_retryable(&self) -> bool;
}
```

`Display` holds only fixed text and the code, never a path, a title, note text, an id or
a key. `Debug` is safe only as far as its parts are: `VaultPath` redacts itself, but a
`source` may hold anything, so neither `Debug` of an `Error` nor `detail` goes into an
error report (P5-09a).

Panics are bugs. Natively UniFFI turns one into its internal-error exception. On the web
a panic traps the Wasm instance: `console_error_panic_hook` logs it, `CoreWorker` posts
`Fatal`, and the tab starts a new worker, which leads to a new epoch.

### Kinds and codes

`ErrorCode` is a closed, `#[non_exhaustive]` enum, always present. A client treats an
unknown code as `other` and an unknown kind as `internal`.

| Kind | Codes | Retryable |
|---|---|---|
| `notFound` | `file`, `folder`, `session`, `subscription`, `vault`, `upload`, `proposal` | no |
| `alreadyExists` | `file`, `folder`, `vault` | no |
| `invalid` | `pathEmpty`, `pathSegment`, `pathNotUtf8`, `idMalformed`, `notANote`, `updateMalformed`, `badMessage`, `vaultMismatch`, `notABoard`, `badBoardEdit`, the proposal codes `editNotFound`, `editAmbiguous`, `editOverlap`, `editNoChange`, `editTooLarge`, `keyReused` (their `detail` holds the 0-based edit indexes, P3-06a), and from storage `notADirectory`, `isADirectory`, `notEmpty`, `pathRejected`, `nameTooLong`, `nameCollision` | no |
| `conflict` | `changedInStorage`, `lineageChanged`, `boardChanged`, `proposalStale` (its `detail` holds the stale hunk indexes, P3-06a; for a create or move proposal, P3-06b, the one change is index `0`); in `Warning`s only: `conflictCopy`, `collisionRenamed`, `resurrected`, `massDeleteHeld` | no: the caller must refetch first |
| `unsupported` | `unknownRequest`, `capability`, `protocolVersion` | no |
| `denied` | `readOnlyVault` (a write on a vault opened read-only), `permissionLost` (the OS or browser revoked access; the UI asks the user to grant it again, then reopens), `permissionDenied` (the OS refused one file), `notEditable` (a note held as bytes, its file not UTF-8; also sent in a `Warning` when a note turns into one), `outOfReach` (an agent tool named a hidden path), `tooManyProposals` (the bound on open proposals, P3-06a) | no |
| `closed` | `vaultClosed` | no |
| `busy` | `vaultInUse` (natively another process has the vault open; on the web only `DeleteVault` of a vault open in another tab, since a second tab becomes a follower; until P4-12 adds `syncPending`, also a delete of a note whose document is not here yet) | yes |
| `interrupted` | `leaderChanged` (web only: the request may or may not have happened) | yes, after refetching |
| `cancelled` | `cancelled` | no |
| `storage` | `io`, `quotaExceeded`, `noSpace`, `locked` | `io` and `locked` yes |
| `corrupt` | `yjsUpdate`, `pathMap`, `stateStore` | no |
| `internal` | `bug`, `panic`, `other` | no |

### At a boundary

```rust
#[derive(Debug, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[non_exhaustive]
pub enum CoreError {
    #[error("{message}")]
    NotFound { code: ErrorCode, message: String, retryable: bool,
               file_id: Option<FileId>, path: Option<VaultPath>, detail: Option<String> },
    // ... one variant per ErrorKind, each with the same six fields.
}
```

| Field | Holds | Safe in an error report |
|---|---|---|
| `kind` (tag) | The `ErrorKind` | yes |
| `code` | The `ErrorCode`; the UI translates on `kind` and `code` | yes |
| `message` | `Display` of the `Error`, in English | yes |
| `retryable` | `Error::is_retryable` | yes |
| `fileId` | From `target` | no |
| `path` | From `target` | no |
| `detail` | The `source` chain as text, for a local developer log | no |

Kotlin sees a sealed `CoreException` (`CoreException.NotFound`, ...), Swift an `enum
CoreError: Error`, TypeScript a union discriminated on `kind`.

## Events

```rust
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[non_exhaustive]
pub enum Event {
    VaultState { state: VaultState },
    ScanProgress { done: u32, total: u32 },
    EntryCreated { entry: FileEntry, origin: Origin },
    EntryRenamed { entry: FileEntry, from: VaultPath, origin: Origin },
    EntryDeleted { id: FileId, path: VaultPath, origin: Origin },
    FolderCreated { path: VaultPath, origin: Origin },
    FolderRenamed { from: VaultPath, to: VaultPath, origin: Origin },
    FolderDeleted { path: VaultPath, origin: Origin },
    /// Content changed. Metadata and index rows may now differ. Coalesced.
    FileChanged { id: FileId, origin: Origin },
    FileIdReplaced { old: FileId, new: FileId },
    /// The files whose index rows changed and those whose backlinks changed (P1-04a).
    /// At most 256 ids. Above that, `ids` is empty and `all` is true: refetch everything.
    IndexUpdated { ids: Vec<FileId>, all: bool },
    /// A proposed edit was made, accepted (in whole or part) or rejected (P3-09). The review
    /// refetches it. One per call that changed the proposal, after the commit.
    ProposalChanged { id: ProposalId, file_id: FileId },
    /// A background failure no request is waiting for.
    Warning { error: CoreError },
    /// This many events were dropped. Refetch what is on screen.
    Lagged { missed: u32 },
}

#[serde(tag = "type", rename_all = "camelCase")]
#[non_exhaustive]
pub enum Origin { Local, Disk, Sync, Agent }

pub struct Subscription { /* receiver */ }
impl Subscription {
    pub async fn next(&self) -> Option<Event>;   // None after close or vault close
    pub fn close(&self);
}
impl Stream for Subscription { type Item = Event; /* ... */ }
```

`Origin` is a tagged object (`{ "type": "agent" }`), not a bare string, so a later row
can add fields (an agent run id, the device a sync change came from) without breaking
clients.

Origins of the document model's changes (P1-02b): a change made through the API reports
`Local`; an accepted proposal of an agent tool reports `Agent` (P3-06a); a change found
in the files (the scan,
an outside edit, a file found where a note was to be written, the op-log recovery at
open) reports `Disk`; a received update, a repair (a clash or cycle resolved, twin notes
merged) and attaching to sync report `Sync`.

A folder event covers what is under the folder: an entry that moves only because its
folder was renamed gets no `EntryRenamed`, and an entry deleted with its folder gets no
`EntryDeleted`. The client applies the folder's event to everything under it. An entry
created inside a new folder still gets its `EntryCreated`. A merged note's loser gets
`FileIdReplaced` when it leaves the view, before the entry events of the same change.

The `Warning`s the document model sends, each a `CoreError` with the target below:

| Code | Kind | Target | Sent when |
|---|---|---|---|
| `collisionRenamed` | `conflict` | `path`: the entry's new path | A clash repair renamed an entry, on the device that wrote the repair and on each device that receives it; once per repair |
| `conflictCopy` | `conflict` | `path`: the copy's path | An outside change could not be merged safely and was kept as a new note next to the original (one warning per copy); or an attachment's bytes lost a concurrent change and were kept as a new attachment, on the device that wrote them (one per copy, E34). A join sends one, with its first copy's path in path order; the join's result lists every copy, and the warning is sent again at each open until the copies are acknowledged (P1-02d) |
| `resurrected` | `conflict` | `fileId` | An edit past a delete brought the note back, or a change of an attachment's bytes made at the same time as its delete brought it back; once per delete, on each device whose view brings it back. An attachment shown back while its delete is not taken away (the change that delete saw has not arrived, or the delete can never settle: the document model's Known limit 25) warns again at each open while it stays so, and has warned even when that change then takes the return back |
| `massDeleteHeld` | `conflict` | none | A scan would have trashed more files than the guard allows (more than 50 and more than 20 percent of the tracked files, every tracked file of more than 3, or anything when the whole listing came back empty); the entries stay, with no file, until a later scan decides again |
| `notEditable` | `denied` | `fileId` | A note's file turned into bytes that are not UTF-8; the note's flush is suspended until a text file replaces it |

Delivery rules:

1. Events are sent after the change they describe is committed, in commit order, per
   subscription.
2. Each subscription has a bounded queue (1,024 events to start with). When it is full,
   later events are counted and dropped, and `Lagged { missed }` is delivered once there
   is room.
3. Document changes are not events. They go only to their session as `DocEvent`s, are
   never dropped, and are merged only within runs of one origin.
4. On the worker protocol, the `Entry*` and `Folder*` events that a request causes
   synchronously are posted before its reply. `FileChanged`, `IndexUpdated` and anything
   else that follows in the background may come after it.
5. Events are fire-and-forget. A client that missed events (`Lagged`, a new epoch)
   refetches.
6. Events apply in order. A `Folder*` event covers everything under the folder, and the
   entries under it get no events of their own; a path in an event after a
   `FolderRenamed` is given as that rename leaves it. A client that tracks ids or paths
   (an index, open sessions, a tree) drops or re-paths what it holds by prefix on
   `FolderRenamed` and `FolderDeleted`.

The sync engine (P4-08) adds a sync status event and the agent (P3-10) adds run events,
each in the pull request that adds it, with its row in the tables below. P3-07 built the
loop's Rust API only ([agent-loop.md](agent-loop.md)).

## Several tabs on the web

This follows the P0-S1 finding: SQLite in OPFS through the sahpool VFS holds an
exclusive handle on every pool file, so only one worker per vault can open it.

```
 Tab A (leader for vault V)                           Tab B (follower for vault V)
 UI ──W── worker A: holds Web Lock, runs CoreWorker   UI ──W── worker B: forwards only
                 ▲                                                  │
                 └────────────── T: BroadcastChannel ───────────────┘
```

- Every tab runs the same worker script. For vault `V` it asks for the Web Lock
  `robsidian-vault-<VaultId>`. The holder loads the Wasm module, opens the sahpool
  directory `robsidian/<VaultId>/` and runs `CoreWorker`. The others are followers and
  wait in the lock's queue. Two tabs on two vaults are both leaders.
- Followers talk to the leader on the `BroadcastChannel`
  `robsidian-v<PROTOCOL_VERSION>-vault-<VaultId>`. Each tab's worker makes a random
  `ClientId` when it starts. The core keys requests by `(ClientId, RequestId)` and routes
  every reply, event and `DocEvent` to one client.
- `BroadcastChannel` has no transfer list, so bytes are copied once on T. They are
  moved, not copied, only between a tab's UI and its own worker (W).
- A follower that closes sends `Bye`. A follower that crashes is found by its per-tab
  lock `robsidian-client-<ClientId>`, which the tab holds for its lifetime: the leader
  waits on that lock and, when it is granted, drops that client's sessions and
  subscriptions.
- `Busy` never reaches a web UI. A second tab is a follower, not a refusal.
- Requests that need no vault (`ParseMarkdown`, the registry requests) are answered by
  each tab's own worker and never forwarded; a follower loads the Wasm core without a
  vault for them.
- Every client sends `OpenVault` for the vault its tab shows. On the leader it opens the
  vault the first time and returns `VaultInfo` after that; a different vault fails with
  `invalid`/`vaultMismatch`. `CloseVault` detaches one client. The vault closes when the
  last client leaves or the leader tab closes.

### Epochs

Each `CoreWorker` makes a random `Epoch` when it starts and sends it in `Ready`. When the
leader tab goes away, the next tab in the lock queue becomes leader, starts a core with a
new epoch and announces it (`Leader` on T, then `Epoch` to each tab's UI).

On a new epoch (the full flow is in
[worker-protocol.md](worker-protocol.md#leader-change)):

1. The tab's worker resends pending reads as they are; they have no effect to repeat. It
   sends them once the client has opened the vault on the new core (step 3), since the new
   core has no vault open before that (P1-01d).
2. It fails every other pending request that went to the leader (writes, and the
   per-epoch `OpenVault`, `Subscribe`, document and upload requests) with
   `interrupted`/`leaderChanged` (retryable): the old leader may or may not have applied
   it, so the UI refetches before it retries.
3. The client says `Hello` again, sends `OpenVault`, subscribes again and reopens its
   document sessions. Session, subscription and upload ids are per epoch. Reopening
   sends the editor's missing updates (see [Document sessions](#document-sessions)),
   which covers any `ApplyUpdate` that was in flight.

### Version skew

After a deploy, an old tab and a new tab may be open on the same vault.

- `PROTOCOL_VERSION` is in the follower's `Hello`, in the channel name, and in every
  leader announcement, so a tab never forwards to a leader of another version.
- The lock name has no version. The sahpool files are shared by every version, so one
  lock must guard them; a versioned lock would let an old and a new leader both try to
  open them.
- A version-free control channel `robsidian-control-<VaultId>` carries only
  `{ type: "leader", protocolVersion, epoch }` and `{ type: "newer", protocolVersion }`.
  A tab that sees a newer version there posts `ReloadRequired` to its UI and stops
  forwarding; when it is the leader, it closes the vault and releases the lock after its
  UI reloads, so the newer tab becomes leader. A newer tab that finds an older leader
  says `newer` and waits.
- The `StateStore` carries a schema version (P1-01a), so a core never opens state
  written by a newer one.

## The facades

### `core-wasm`: the worker

The Wasm module is loaded by the leader's worker, and by a follower's only for requests
that need no vault. Its whole `wasm-bindgen` surface:

```rust
#[wasm_bindgen]
pub struct CoreWorker { /* WebEnv, Option<Vault>, clients, sessions, subscriptions */ }

#[wasm_bindgen]
impl CoreWorker {
    /// `post(to, message, transfer)` delivers one ServerMessage to one client. The glue
    /// posts it to its own UI (with the transfer list) or on T (without).
    #[wasm_bindgen(constructor)]
    pub fn new(post: js_sys::Function) -> CoreWorker;
    /// One ClientMessage from one client. Never throws: problems are replied to.
    pub fn receive(&self, client: String, message: JsValue);
    /// The client's tab is gone: drop its sessions and subscriptions.
    pub fn client_gone(&self, client: String);
    pub fn epoch(&self) -> String;
}
```

The worker glue (P0-05b, in `apps/web`) handles the locks, the channels, a follower's
`Hello`, `Bye` and epochs, and calls these four methods. `CoreWorker` decodes with
`robsidian_core::protocol::Dispatcher` and converts with `core-wasm`'s `codec` module
(P0-05a).

Each message is parsed in two stages: first `{ type, id }`, then the body. A body that
does not parse is answered with that id and `invalid`/`badMessage`; an unknown request
type with `unsupported`/`unknownRequest`. A message whose id cannot be read is dropped
and counted.

Conversion uses `serde-wasm-bindgen` with these settings, which P0-05a keeps:

```rust
const SERIALIZER: serde_wasm_bindgen::Serializer = serde_wasm_bindgen::Serializer::new()
    .serialize_missing_as_null(true)   // Option::None is `null`, as ts-rs declares it
    .serialize_maps_as_objects(true);  // frontmatter properties: the one map that crosses
// Bytes stay Uint8Array (the default). u64/i64 stay numbers and fail above 2^53.
```

### Messages

[worker-protocol.md](worker-protocol.md) specifies them: the catalogue, the envelope,
versioning, the request, reply and event flows, the relay on T, ordering, cancellation
and the error mapping. The types are in `robsidian_core::api` (`api/protocol.rs`).

No enum that crosses a boundary has a newtype variant. Serde's internally tagged enums
buffer a newtype variant's content and merge the tag into it, which is fragile for bytes
and for nested tags; every variant is a struct variant, and a reply carries its value in
a `value` field.

```rust
pub const PROTOCOL_VERSION: u32 = 1;

// W and B: UI to worker. Every enum here is
// #[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")].
pub enum ClientMessage {
    Hello { protocol_version: u32 },              // answered by Ready or ReloadRequired
    Request { id: RequestId, request: Request },  // answered by exactly one Reply
    Cancel { id: RequestId },                     // never answered itself
}

// W and B: worker to UI.
pub enum ServerMessage {
    Ready { protocol_version: u32, core_version: String, epoch: Epoch, role: Role },
    Epoch { epoch: Epoch },                       // a new leader; reopen everything
    ReloadRequired { protocol_version: u32 },     // another side runs another version
    Reply { id: RequestId, outcome: Outcome },
    Event { sub: SubscriptionId, event: Event },
    Doc { session: SessionId, event: DocEvent },
    Fatal { message: String },                    // not safe in an error report
}

pub enum Role { Leader, Follower }                // "leader" | "follower"
#[serde(tag = "status")]
pub enum Outcome { Ok { value: Reply }, Err { error: CoreError } }

// Request: 31 variants, Reply: 14, listed with their classes in worker-protocol.md and
// in Request::CATALOGUE.

// T: between tabs' workers, on the BroadcastChannel.
pub enum TabMessage {
    Hello { client: ClientId, protocol_version: u32 },        // follower to leader
    Forward { client: ClientId, message: ClientMessage },     // follower to leader
    Bye { client: ClientId },                                 // follower to leader
    Leader { epoch: Epoch, protocol_version: u32, core_version: String }, // leader to all
    Deliver { to: ClientId, message: ServerMessage },         // leader to one follower
}

// The version-free control channel.
pub enum ControlMessage {
    Leader { protocol_version: u32, epoch: Epoch },
    Newer { protocol_version: u32 },
}
```

Each `Request` maps to one `Vault` method, or for the requests that need no vault to a
function of the core or the registry. A type that is not in the tables below does not
cross; a row that adds one adds it there.

### Boundary B: the editor host

On desktop and mobile the editor runs in a web view and talks to the native core over a
bridge (P2-01, A-04, I-03). B is the editor-host subset of W, encoded as JSON:

- Document requests: `OpenDoc`, `ApplyUpdate`, `CloseDoc`, and `ServerMessage::Doc`.
- Read-only queries the editor needs while rendering: `Entry`, `IdForPath`, `ReadText`
  and `Metadata` (embedded notes, hover previews), and `ResolveLinks` and `SuggestLinks`
  (P1-06c).
- `Hello` and `Cancel` from the editor; `Ready`, `Epoch`, `Reply`, `Fatal` from the
  host. No vault events, no writes other than `ApplyUpdate`, no requests that need no
  vault. `Request::on_editor_host` is the list.

Bytes on B are base64 strings. That is done by the bridge codec (a wrapper around
`serde_json` that writes and reads `bytes` as base64), not by a `serde` impl on `Bytes`:
`serde-wasm-bindgen` also reports itself human-readable, so a `Bytes` impl that switched
on it would send base64 to the worker too. The codec's round-trip test must cover bytes
inside tagged messages, since internally tagged enums buffer their content before the
codec sees it. P2-01 builds it. (P0-05a showed the same buffering keeps a `Uint8Array`
intact through `serde-wasm-bindgen` on W and T.)

Attachment bytes (images, PDFs) do not travel on B. The host serves them to the web view
through a custom URL scheme that resolves a `FileId` (P2-01 names it), so the web view
loads them as it would any URL.

### `core-ffi`: UniFFI

A-02 adds UniFFI: a `uniffi` feature on `robsidian-core` that derives `uniffi::Record`,
`Enum` and `Error` on the `api` types, custom types for the ids and `VaultPath`, and the
objects below in `core-ffi`. P0-03b adds none of this; it keeps the `Send` test, which is
what UniFFI needs from the core.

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
    // ... one method per Request variant, same arguments and results
    pub async fn open_doc(&self, id: FileId) -> Result<Arc<FfiDocSession>, CoreError>;
    pub fn subscribe(&self) -> Arc<FfiSubscription>;
}

#[derive(uniffi::Object)] pub struct FfiDocSession(/* DocSession + first snapshot */);
#[derive(uniffi::Object)] pub struct FfiSubscription(Subscription);

#[uniffi::export]
impl FfiSubscription {
    pub async fn next(&self) -> Option<Event>;   // a Kotlin Flow or Swift AsyncStream wraps it
    pub fn close(&self);
}

uniffi::custom_type!(FileId, String, {
    lower: |id| id.to_string(),
    try_lift: |s| FileId::parse(&s).map_err(|e| uniffi::deps::anyhow::anyhow!(e.to_string())),
});
```

Events are pulled, not pushed through a callback interface, so no foreign object has to
be `Send + Sync` and no Rust thread calls into Kotlin or Swift. A-01 confirms this. The
probe built this shape on uniffi 0.33.0: a custom type, an error enum with named fields,
records, an `async` export.

## What crosses a boundary

| Code | Boundary | Transport |
|---|---|---|
| **W** | A tab's UI and its own worker | `wasm-bindgen` (`JsValue` through `serde-wasm-bindgen`) in the worker, `postMessage` with a transfer list to the UI |
| **T** | A follower tab's worker and the leader's worker | `BroadcastChannel`, structured clone, no transfer list. Carries W's messages inside `TabMessage` |
| **B** | The editor web view and the native host (desktop, Android, iOS) | JSON through the bridge codec; bytes as base64. The editor-host subset |
| **U** | The core and Kotlin or Swift | UniFFI (A-02) |

Shapes are TypeScript for W, T and B, and the UniFFI type for U. `ts-rs` generates the
TypeScript (feature `ts`). Integers are `u32` unless noted. Every enum is
`#[non_exhaustive]`; a client handles a tag it does not know.

### On the `wasm-bindgen` ABI itself

| Rust type | Direction | JS type |
|---|---|---|
| `CoreWorker` | exported class | `class CoreWorker { constructor(post: (to: ClientId, m: ServerMessage, transfer: Transferable[]) => void); receive(client: ClientId, m: ClientMessage): void; clientGone(client: ClientId): void; epoch(): Epoch; free(): void }` |
| `js_sys::Function` | JS to Rust | the `post` callback |
| `String` | JS to Rust | `ClientId` |
| `JsValue` holding `ClientMessage` | JS to Rust | `ClientMessage` below |
| `JsValue` holding `ServerMessage` | Rust to JS | `ServerMessage` below |

No JS handle (`FileSystemHandle`, `File`, `Blob`, a stream) crosses W.

### Identifiers and scalars

| Rust type | W, T, B (TypeScript) | U (Kotlin / Swift) | Crosses | Notes |
|---|---|---|---|---|
| `FileId` | `string`, 36 characters, lowercase hyphenated UUID v4 | custom type over `String` | W T B U | Rejected unless canonical. Not safe in a report |
| `VaultId` | `string`, same form | custom type over `String` | W T U | Local only. Not safe in a report |
| `LineageId` | `string`, same form | custom type over `String` | W T B U | P1-02a |
| `ProposalId` | `string`, same form | custom type over `String` | W T U | P3-06a. Local, random |
| `VaultPath` | `string`, vault-relative, `/`-separated | custom type over `String` | W T B U | Checked on the way in. Not safe in a report |
| `ClientId` | `string`, 32 lowercase hex characters | not used | W T | Made by the tab's worker |
| `Epoch` | `string`, 16 lowercase hex characters | not used | W T B | |
| `SessionId` | `number` (u32) | `UInt` / `UInt32` | W T B U | Per epoch |
| `SubscriptionId` | `number` (u32) | not used (the object is the subscription) | W T | Per epoch |
| `RequestId` | `number` (u32) | not used | W T B | Unique per client |
| `UploadId` | `number` (u32) | not used | W T | Per epoch; P0-05a |
| `Timestamp` | `number`, integer ms since the Unix epoch (i64, within ±2^53) | `Long` / `Int64` | W T U | `#[ts(type = "number")]`, since ts-rs would say `bigint` |
| `Bytes` (`Vec<u8>`, `serde_bytes`) | `Uint8Array` on W and T; base64 `string` on B | `ByteArray` / `Data` | W T B U | Moved on W, copied on T |
| `u64` sizes | `number` (≤ 2^53) | `ULong` / `UInt64` | W T U | `#[ts(type = "number")]` |

### Vault and files

| Rust type | Serialized shape (TypeScript) | U | Crosses | Row |
|---|---|---|---|---|
| `StorageSpec` | `{ type: "memory" } \| { type: "browser", vaultId: VaultId } \| { type: "folder", path: string }` | enum | W T U | P0-03b; P1-01a details `browser`; A-05 adds `androidTree` |
| `VaultOptions` | `{ readOnly: boolean, writeDebounceMs: number }` | record | W T U | P0-03b |
| `VaultInfo` | `{ vaultId: VaultId, name: string, state: VaultState, caps: StorageCaps, readOnly: boolean }`. `name` is not safe in a report | record | W T U | P0-03b |
| `VaultState` | `"opening" \| "scanning" \| "ready" \| "closing" \| "closed" \| "failed"` | enum | W T U | P0-03b |
| `StorageCaps` | `{ atomicWrite, atomicRename, atomicBatch, durable, watch, externalWriters, caseSensitive, normalizationSensitive, randomAccess, persistent: boolean, maxNameBytes, maxPathBytes: number }` | record | W T U | P1-01a |
| `FileKind` | `"note" \| "attachment"` (`"canvas"` in phase 7) | enum | W T B U | P0-03b |
| `FileEntry` | `{ id: FileId, path: VaultPath, kind: FileKind, size: number, modified: Timestamp }` | record | W T B U | P0-03b |
| `DirListing` | `{ folders: VaultPath[], files: FileEntry[] }` | record | W T U | P0-03b |
| `RenameOptions` | `{ updateLinks: boolean }` | record | W T U | P1-08a |
| `DeleteMode` | `"trash" \| "permanent"` | enum | W T U | P1-08b |
| `VaultSummary` | `{ vaultId: VaultId, name: string, createdAt: Timestamp, lastOpenedAt: Timestamp \| null }`. `name` is not safe in a report | record | W T U | P0-05a; P1-01b fills it |
| `EntryKind` | `"file" \| "dir" \| "other"` | enum | W T U | P0-05a (from storage.md) |
| `ListedFile` | `{ path: VaultPath, kind: EntryKind, size: number, modified: Timestamp }` | record | W T U | P0-05a; P1-15b fills it |
| `FileList` | `{ entries: ListedFile[] }` | record | W T U | P0-05a |
| `FileRead` | `{ path, offset, len }` | record | W T U | P5-09g |
| `FileBatch` | `{ results: FileReadResult[], bytes: Bytes }` | record | W T U | P5-09g |
| `FileReadResult` | `{ len, error: CoreError \| null }` | record | W T U | P5-09g |

### Markdown metadata (P0-04)

These are the types P0-04 built (`robsidian_core::markdown`, re-exported from `api`), as
P0-05a exports them. The parser (`parse_note`) counts **UTF-8 byte offsets**, which is what
a Rust slice needs. The ranges that cross are **UTF-16 code units** into the same text, as
decision 10 says: the `parseMarkdown` and `metadata` replies are built with
`NoteMetadata::to_utf16(source)`, which converts every `Span` in place once (P0-05b). The
1-based `line` is the same in both.

| Rust type | Serialized shape (TypeScript) | U | Crosses |
|---|---|---|---|
| `Span` | `{ start: number, end: number, line: number }` (UTF-16 code units on the wire, UTF-8 bytes from `parse_note`; end exclusive; 1-based line) | record | W T B U |
| `NoteMetadata` | `{ frontmatter: Frontmatter \| null, title: string \| null, aliases: string[], frontmatterTags: string[], tags: Tag[], links: Link[], embeds: Link[], propertyLinks: PropertyLink[], headings: Heading[], blockIds: BlockId[], callouts: Callout[], tasks: Task[] }` | record | W T B U |
| `Frontmatter` | `{ span: Span, properties: { [key: string]: PropertyValue }, error: string \| null }`; `properties` in source order | record | W T B U |
| `PropertyValue` | `null \| boolean \| number \| string \| PropertyValue[] \| { [key: string]: PropertyValue }` (untagged; dates stay strings) | enum | W T B U |
| `LinkTarget` | `{ path: string, heading: string \| null, block: string \| null }` | record | W T B U |
| `Link` | `{ kind: LinkKind, target: LinkTarget, alias: string \| null, span: Span }` | record | W T B U |
| `LinkKind` | `"wiki" \| "markdown"` | enum | W T B U |
| `PropertyLink` | `{ key: string, target: LinkTarget, alias: string \| null }` | record | W T B U |
| `Tag` | `{ name: string, span: Span }` (inline tags; frontmatter tags are `NoteMetadata.frontmatterTags`) | record | W T B U |
| `Heading` | `{ level: number (1–6), text: string, span: Span }` | record | W T B U |
| `BlockId` | `{ id: string, span: Span }` | record | W T B U |
| `Fold` | `"expanded" \| "collapsed"` | enum | W T B U |
| `Callout` | `{ kind: string, fold: Fold \| null, title: string \| null, metadata: string \| null, span: Span }` | record | W T B U |
| `Task` | `{ status: string (one character), checked: boolean, text: string, depth: number, span: Span }` | record | W T B U |

`properties` and the map form of `PropertyValue` are the only maps that cross; they are
plain objects on W, T and B (open question 8 covers U).

### Index queries

Row P1-04b ([index.md](index.md#queries)). Positions are UTF-16 code units, `line` is 1-based.

| Rust type | Serialized shape (TypeScript) | U | Crosses |
|---|---|---|---|
| `FileRef` | `{ id: FileId, path: VaultPath }` | record | W T U |
| `LinkOrigin` | `"link" \| "embed" \| "property"` | enum | W T U |
| `LinkRef` | `{ from: FileId, fromPath: VaultPath, origin: LinkOrigin, syntax: LinkKind, target: LinkTarget, alias: string \| null, property: string \| null, to: FileId \| null, toPath: VaultPath \| null, span: Span \| null }` | record | W T U |
| `TagCount` | `{ name: string, count: number, notes: number }` | record | W T U |
| `AliasRef` | `{ alias: string, id: FileId, path: VaultPath }` | record | W T U |
| `TaskRef` | `{ id: FileId, path: VaultPath, task: Task }` | record | W T U |
| `TaskRow` | `{ id: FileId, path: VaultPath, task: Task, statusType: StatusType, fields: TaskFields }` | record | W T U |
| `SnippetMark` | `{ start: number, end: number }` (in the snippet's text) | record | W T U |
| `Snippet` | `{ text: string, marks: SnippetMark[] }` | record | W T U |
| `Mention` | `{ id: FileId, path: VaultPath, name: string, span: Span, context: Snippet }` | record | W T U |
| `SearchHit` | `{ id: FileId, path: VaultPath, title: string, snippet: Snippet }` | record | W T U |
| `GraphOptions` | `{ showOrphans: boolean, showUnresolved: boolean, showAttachments: boolean, tag: string \| null }` | record | W T U |
| `GraphNodeKind` | `"note" \| "attachment" \| "unresolved"` | enum | W T U |
| `GraphNode` | `{ kind: GraphNodeKind, id: FileId \| null, path: VaultPath \| null, label: string }` | record | W T U |
| `GraphEdge` | `{ source: number, target: number, links: number, embeds: number }` (indexes into `nodes`) | record | W T U |
| `VaultGraph` | `{ nodes: GraphNode[], edges: GraphEdge[] }` | record | W T U |
| `QueryRequest` | `{ query: string, matchCase: boolean, order: QueryOrder, limit: number }` (P5-01c) | record | W T U |
| `QueryOrder` | `"best" \| "path"` | enum | W T U |
| `QueryReply` | `{ type: "hits", hits: SearchHit[], truncated: boolean } \| { type: "invalid", errors: QueryError[] }` | tagged | W T U |
| `QueryError` | `{ kind: QueryErrorKind, span: Span, message: string }` (`span` in UTF-16 units of the query text) | record | W T U |
| `QueryErrorKind` | `"unclosedQuote" \| "unclosedRegex" \| ... \| "tooManyTerms"` (query-language.md, "Errors and their positions") | enum | W T U |

The outline is `Heading[]`.

### Documents

| Rust type | Serialized shape (TypeScript) | U | Crosses | Row |
|---|---|---|---|---|
| `DocSnapshot` | `{ session: SessionId, fileId: FileId, lineage: LineageId, update: Bytes, stateVector: Bytes }` (Yjs v1) | record | W T B U | P1-05a |
| `DocEvent` | `{ type: "update", fileId: FileId, update: Bytes, origin: Origin } \| { type: "reset", snapshot: DocSnapshot }` | enum | W T B U | P1-05a |
| `Origin` | `{ type: "local" } \| { type: "disk" } \| { type: "sync" } \| { type: "agent" }` | enum | W T B U | P1-02b |

### Proposed edits (P3-06a)

[agent-tools.md](agent-tools.md), "The diff format". Offsets are UTF-16 code units in the
proposal's base text.

| Rust type | Serialized shape (TypeScript) | U | Crosses | Row |
|---|---|---|---|---|
| `ProposedEdit` | `{ id: ProposalId, fileId: FileId, path: VaultPath, created: Timestamp, summary: string \| null, hunks: EditHunk[], closed: boolean, change: ProposedChange }` | record | W T U | P3-06a, P3-06b |
| `ProposedChange` | `{ type: "edit" } \| { type: "create", text: string, state: HunkState } \| { type: "move", from: VaultPath, to: VaultPath, state: HunkState }` | enum | W T U | P3-06b |
| `EditHunk` | `{ index, line, start, end: number, removed, inserted, lead, trail: string, state: HunkState }` | record | W T U | P3-06a |
| `HunkState` | `"open" \| "stale" \| "accepted" \| "rejected"` | enum | W T U | P3-06a |

The protocol requests that carry them are P3-09's, and `proposeCreate` and `proposeMove` of P3-06b.
A create and a move have no hunks: `change` carries their state, `open`, `stale` (the path is taken
now, or the note is no longer where the move was proposed from), `accepted` or `rejected`.

### Events

| Rust type | Serialized shape (TypeScript) | U | Crosses |
|---|---|---|---|
| `Event` | `{ type: "vaultState", state } \| { type: "scanProgress", done, total } \| { type: "entryCreated", entry, origin } \| { type: "entryRenamed", entry, from, origin } \| { type: "entryDeleted", id, path, origin } \| { type: "folderCreated", path, origin } \| { type: "folderRenamed", from, to, origin } \| { type: "folderDeleted", path, origin } \| { type: "fileChanged", id, origin } \| { type: "fileIdReplaced", old, new } \| { type: "proposalChanged", id, fileId } \| { type: "indexUpdated", ids: FileId[], all: boolean } \| { type: "warning", error: CoreError } \| { type: "lagged", missed }` | enum | W T U |

### Errors

| Rust type | Serialized shape (TypeScript) | U | Crosses |
|---|---|---|---|
| `ErrorKind` | `"notFound" \| "alreadyExists" \| "invalid" \| "conflict" \| "unsupported" \| "denied" \| "closed" \| "busy" \| "interrupted" \| "cancelled" \| "storage" \| "corrupt" \| "internal"` | enum | W T B U |
| `ErrorCode` | a string from the [codes table](#kinds-and-codes), such as `"pathEmpty"` | enum | W T B U |
| `CoreError` | `{ kind: ErrorKind, code: ErrorCode, message: string, retryable: boolean, fileId: FileId \| null, path: VaultPath \| null, detail: string \| null }` | error enum, one variant per kind | W T B U |

### Protocol envelopes

| Rust type | Serialized shape (TypeScript) | Crosses |
|---|---|---|
| `ClientMessage` | `{ type: "hello", protocolVersion: number } \| { type: "request", id: RequestId, request: Request } \| { type: "cancel", id: RequestId }` | W T B |
| `Request` | `{ type: "listVaults" } \| { type: "createVault", name } \| { type: "deleteVault", vaultId } \| { type: "openVault", spec, options } \| { type: "closeVault" } \| { type: "vaultInfo" } \| { type: "list", dir } \| { type: "entry", id } \| { type: "idForPath", path } \| { type: "listFiles", dir, recursive } \| { type: "readText", id } \| { type: "readBytes", id } \| { type: "readFileRange", path, offset, len } \| { type: "readFiles", reads } \| { type: "createNote", path, text } \| { type: "writeFile", path, bytes, overwrite, modified } \| { type: "writeFileBegin", path, overwrite, modified } \| { type: "writeFileChunk", upload, bytes } \| { type: "writeFileCommit", upload } \| { type: "writeFileAbort", upload } \| { type: "rename", id, to, options } \| { type: "delete", id, mode } \| { type: "createFolder", path } \| { type: "renameFolder", from, to, options } \| { type: "deleteFolder", path, mode } \| { type: "metadata", id } \| { type: "parseMarkdown", text } \| { type: "openDoc", id } \| { type: "applyUpdate", session, lineage, update } \| { type: "closeDoc", session } \| { type: "subscribe" } \| { type: "unsubscribe", sub }` | W T (B: the editor-host subset) |
| `ServerMessage` | `{ type: "ready", protocolVersion: number, coreVersion: string, epoch: Epoch, role: "leader" \| "follower" } \| { type: "epoch", epoch } \| { type: "reloadRequired", protocolVersion } \| { type: "reply", id, outcome: Outcome } \| { type: "event", sub, event: Event } \| { type: "doc", session, event: DocEvent } \| { type: "fatal", message: string }` | W T (B: no `event`, no `reloadRequired`) |
| `Role` | `"leader" \| "follower"` | W T B |
| `Outcome` | `{ status: "ok", value: Reply } \| { status: "err", error: CoreError }` | W T B |
| `Reply` | `{ type: "unit" } \| { type: "vaultList", value: VaultSummary[] } \| { type: "vaultSummary", value: VaultSummary } \| { type: "vaultInfo", value: VaultInfo } \| { type: "dirListing", value: DirListing } \| { type: "fileEntry", value: FileEntry } \| { type: "maybeFileId", value: FileId \| null } \| { type: "fileList", value: FileList } \| { type: "text", value: string } \| { type: "bytes", value: Bytes } \| { type: "fileBatch", value: FileBatch } \| { type: "upload", value: UploadId } \| { type: "noteMetadata", value: NoteMetadata } \| { type: "docSnapshot", value: DocSnapshot } \| { type: "subscribed", value: SubscriptionId }` | W T B |
| `TabMessage` | `{ type: "hello", client, protocolVersion } \| { type: "forward", client, message: ClientMessage } \| { type: "bye", client } \| { type: "leader", epoch, protocolVersion, coreVersion } \| { type: "deliver", to: ClientId, message: ServerMessage }` | T |
| `ControlMessage` | `{ type: "leader", protocolVersion, epoch } \| { type: "newer", protocolVersion }` | T (control channel) |

`Fatal.message` is a panic message and is not safe in an error report.

### UniFFI objects (U only, A-02)

| Rust type | Kotlin / Swift | Methods |
|---|---|---|
| `FfiVault` | class `FfiVault` | one per `Request` variant except `OpenVault`, `Subscribe` and the doc requests, plus `info`, `ready`, `close`, `subscribe`, `openDoc` |
| `FfiDocSession` | class `FfiDocSession` | `snapshot`, `applyUpdate(lineage, update)`, `nextEvent` (async, returns `DocEvent?`), `close` |
| `FfiSubscription` | class `FfiSubscription` | `next` (async, returns `Event?`), `close` |
| free functions | top level | `openVault(spec, options)` (async), `parseMarkdown(text)` |

### Reserved: types later rows add

Not designed here. Each row adds its rows to the tables above in its own pull request.

| Type or request | Row | Boundary | Note |
|---|---|---|---|
| `ResolveLink`, `SuggestLinks` | P1-06c | W T B U | Editor autocomplete and link resolution |
| `SearchQuery` (the operators) | P5-01 | W T U | P1-04b's `search` takes a plain query string; the language is [query-language.md](query-language.md) |
| `GetVaultData`, `SetVaultData` | P1-07, P1-09 | W T U | Vault-level UI data as JSON text |
| `AgentEvent`, `ToolCall` | P3-10 | W T U | The agent's run events and the requests that start, resume and stop runs. P3-07 built the loop they drive ([agent-loop.md](agent-loop.md)) and no boundary type. `ProposedEdit` is in the tables above (P3-06a) |
| `ModelRequest`, `ModelChunk`, `ModelInfo` | P3-01, P3-02 | W, into JS | WebLLM runs in JS, so the web model backend calls out of Wasm |
| Sync status event | P4-08 | W T U | |
| `UnlockRequest` (passphrase, passkey PRF output, recovery phrase) | P4-05a/b | W U | The only key-related input that crosses. Zeroized after use, never logged, never in an error, never on T (it is sent to the core only from the leader's own tab, or the unlock moves to the leader). P4-01 defines it |
| `DeviceInfo`, enrolment records | P4-10a | W T U | Public keys and labels only |

### What never crosses

- A `yrs::Doc`, a transaction, a `Storage`, a `StateStore`, an `Env` or any Rust handle
  other than `CoreWorker` and the three UniFFI objects.
- A JS handle into the core: file system handles, `File`, `Blob`, streams.
- Any key, wrapped key, nonce, or the index. Keys are made and used inside the core
  (P4-04).
- An `Error`'s `source` as an object. It crosses only as `detail` text.
- Maps. Lists of records are used, so that `serde-wasm-bindgen`, JSON and UniFFI agree.
- To the sync service: no `FileId`, `VaultId`, path or type from these tables. The
  service sees only the ciphertext envelopes and object ids P4-02 defines, and
  `robsidian-sync-worker` does not depend on these types.

### Keeping the list true

P0-03b puts every type in the tables in `robsidian_core::api` and adds a test, run with
`--features ts` (`crates/core/tests/ts_export.rs`), that exports their TypeScript and
fails if the exported set differs from [core-api-types.txt](core-api-types.txt), kept
next to this note. P0-05a added the Markdown metadata types of P0-04 and the protocol
types to `api` and to that list, and made the same test write every declaration into
`apps/web/src/core/protocol.gen.ts` and fail when that file is out of date
(`ROBSIDIAN_UPDATE_TS=1` rewrites it). P0-05a's round-trip tests send every message
type through JSON, and through `serde-wasm-bindgen` and a structured clone in Node; the
test through real `postMessage` and `BroadcastChannel` between tabs is P0-05b's.

## Feature flags of `robsidian-core`

Features add code and never change behaviour. A target difference is a `cfg`, not a
feature. Markdown parsing, the index and SQLite are not features: every client needs
them, and on the web SQLite is also where the files and state live (P0-S1).

| Feature | Default | Adds | Targets |
|---|---|---|---|
| `ts` | no | `ts-rs` derives (with `ts-rs/indexmap-impl` for frontmatter properties) and the export test (P0-03b) | all (dev and CI) |
| `rt-tokio` | no | `TokioEnv` | native; `compile_error!` on Wasm |
| `fs` | no | real-folder `Storage` with `notify` (P2-04) | native; `compile_error!` on Wasm |
| `test-util` | no | `ManualEnv` (P0-03b), `protocol::samples` (P0-05a), storage fault injection (P1-01b), `StatementLog` with rusqlite's `trace` feature (P5-09h) | all |
| `uniffi` | no | Added by A-02, not P0-03b | native; `compile_error!` on Wasm |
| `agent` | no | Agent tools (P3-06a); the agent loop on `rig-core`, `rig-agent` and `rig-durable`, with `serde_json` and `futures-util` (P3-07). The proposal types, tables and `Vault` methods are not behind it | all |
| `sync` | no | sync engine and crypto through `rencfs` (P4) | all |

P0-03b declares only `ts` and `test-util`. Each other feature is declared by the row that
adds its code (`rt-tokio` and `uniffi` by A-02, `fs` by P2-04, `agent` by P3-06a, `sync` by
P4), with its `compile_error!` on Wasm where the table says so. `core-ffi` enables
`rt-tokio` (and `uniffi`) from A-02. `robsidian-desktop` enables `fs` from P2-04.

## Crate versions

Checked with `cargo search` and `cargo info` on 2 December 2026. Re-check before
pinning.

| Crate | Version | Used for | First row |
|---|---|---|---|
| `wasm-bindgen` | 0.2.130 (pinned `=` in the workspace) | `core-wasm` | P0-05b |
| `wasm-bindgen-futures` | 0.4.80 | `WebEnv::spawn` | P0-05b |
| `js-sys`, `web-sys` | 0.3.107 | `WebEnv`; `js-sys` is a dev-dependency of `core-wasm` from P0-05a | P0-05b |
| `serde` | 1.0.229 | every `api` type | P0-03b |
| `serde_bytes` | 0.11.19 | `Bytes` | P0-03b |
| `serde_json` | 1.0.154 | the bridge codec, tests; the agent's tool arguments in the core, under `agent` | P0-05a, P3-07 |
| `base64` | 0.23.1 | the bridge codec | P2-01 |
| `serde-wasm-bindgen` | 0.6.5 | `JsValue` conversion | P0-05a |
| `wasm-bindgen-test` | 0.3.80 (dev); run by `wasm-bindgen-test-runner` from `wasm-bindgen-cli` 0.2.130 | the Wasm round-trip test, in Node | P0-05a |
| `ts-rs` | 12.0.1, feature `indexmap-impl` under `ts` | TypeScript from Rust types | P0-03b |
| `thiserror` | 2.0.21 | `Error`, `CoreError` | P0-03b |
| `uuid` | 1.29.3, feature `std` only (ids serialize through `String`), no RNG feature | ids | P0-03b |
| `async-lock` | 3.5.0 | the vault's model lock | P1-02b |
| `async-channel` | 2.5.0 | subscriptions, doc event queues, `blocking` | P0-03b |
| `futures-core` | 0.3.34 | `Stream` | P0-03b |
| `futures-util` | 0.3.34, `std` only | combinators, under `agent` | P3-07 |
| `getrandom` | 0.4.3 (`wasm_js` feature in `core-wasm`; on 0.4 the feature alone is enough) | `Env::fill_random` | P0-05b (`WebEnv`), A-02 (`TokioEnv`) |
| `unicode-normalization` | 0.1.26 | `VaultPath::key` | P0-03b |
| `tracing` | 0.1.44 | logs, under the rule above | the first row that logs |
| `comrak` | 1.2.0 | Markdown | P0-04 |
| `yrs` | 0.28.2, default features | documents | P1-02b |
| `similar` | 3.2.1, feature `unicode`; no deadline set (its `Instant::now()` panics on Wasm) | the diff of an outside change, merging by hunks | P1-02b |
| `sha2` | 0.11.3 | genesis ids, file hashes | P1-02b |
| `unicode-segmentation` | 1.13.3 | grapheme boundaries of the diff | P1-02b |
| `rusqlite` | 0.43.0 | `StateStore`, index, browser files | P1-01b |
| `sqlite-wasm-rs` | 0.6.3, feature `wasm-bindgen`, a direct dependency on Wasm | SQLite on Wasm | P1-01b |
| `sqlite-wasm-vfs` | 0.3.0, feature `sahpool` | OPFS VFS on the web | P1-01b |
| `tokio` | 1.54.1 | `TokioEnv` only | A-02 |
| `serde_json` | 1.0.154 | dev-dependency of the core for shape tests | P0-03b |
| `uniffi` | 0.33.0; A-02 checks it matches `gobley` | `core-ffi` | A-02 |
| `notify` | 9.0.0 | `fs` backend | P2-04 |
| `blocking` | 1.7.0 | a candidate for the `fs` backend outside tokio | P2-04 |
| `rig-core`, `rig-agent` | 0.47.2, the same pins as rig-durable's (re-checked on 11 December 2026), no default features | the agent loop, under `agent` | P3-07 |
| `rig-durable` | git, commit `f04bc7b0` of its main branch: 0.1.0 is not on crates.io yet. Switch to `=0.1.0` once the owner publishes it. Feature `sqlite` natively, `opfs` on Wasm | the run log, under `agent` | P3-07 |

## Changes made by P0-03b

Building the skeleton changed these points of the note. Each is applied above.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | The storage sketch of this note | The shape of [storage.md](storage.md) (P1-01a): `remove_file`, `remove_dir(path, recursive)`, `list(dir, recursive)`, `close`, defaulted `read_range` and `watch`; `FileStat.kind` with `EntryKind`; `DirEntry { path, stat }`; `WriteCondition::Unchanged(FileStat)`; struct variants of `StorageEvent`; `StorageError { kind, source }` with `StorageErrorKind` | P1-01a owns the trait; building to the old sketch would only be undone. `create_writer`, `batch` and `open_file` stay with P1-01b |
| 2 | `StorageCaps { atomicWrite, atomicRename, watch, caseInsensitive, persistent }` | storage.md's twelve fields, `caseSensitive` instead of `caseInsensitive`; `#[non_exhaustive]`, built from `Default` | The same; it crosses W, T and U inside `VaultInfo` |
| 3 | `invalid` and `denied` codes | Adds `notADirectory`, `isADirectory`, `notEmpty`, `pathRejected`, `nameTooLong`, `nameCollision` and `permissionDenied`; `busy`/`vaultInUse` also on the web for `DeleteVault` | storage.md's error mapping |
| 4 | `blocking(...) -> T` | `-> Result<T>`, `Err(Error::Cancelled)` when the host drops the work | A host whose runtime shuts down, or work that panics natively, would otherwise force a panic in the core |
| 5 | `MemoryStorage` in P0-03b | P1-01b, with the conformance suite | storage.md assigns it there; the skeleton's tests use a stub storage |
| 6 | Feature flags all present from P0-03b | Only `ts` and `test-util`; the rest come with their code | "Features add code"; an empty feature would promise code that is not there |
| 7 | `getrandom`, `tracing`, `async-lock`, `futures-util`, `uuid/serde` from P0-03b | Added by the row that first uses them | Nothing in the skeleton uses them |
| 8 | `NoteMetadata`, `Vault::metadata`, `parse_markdown` in the skeleton | Added by P0-04 with the `markdown` module; P0-03b leaves room for it | P0-04 runs on its own branch; two definitions would conflict |
| 9 | The `+atomics` guard | Kept; it fires only on nightly | See [The markers](#the-markers) |
| 10 | "Only the canonical form parses" | Also requires version 4 and the RFC 4122 variant | The ids are minted as v4; any other id did not come from the core |

What the skeleton does: `Vault::open` returns a vault in `ready` at once (no scan yet),
`info`, `state`, `ready`, `close` and `subscribe` work, and every other method returns
`unsupported`/`capability` (or `closed` after `close`) until its row fills it in. No
method panics. `VaultInfo.name` is empty until the vault registry (P1-01b) supplies
names, and `VaultOptions::default()` is writable with a 500 ms debounce, a starting
value for P1-05a.

## Changes made by P0-05a

P0-05a specified the protocol in [worker-protocol.md](worker-protocol.md) and changed
these points of this note. Each is applied above.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | No `Hello` on W | `ClientMessage::Hello { protocolVersion }`, answered by `Ready` or `ReloadRequired`, sent again after `Epoch` | B needs a handshake, the version is checked on every boundary, and after an epoch the UI learns its role |
| 2 | `TabMessage::Leader { epoch, protocolVersion }` | Adds `coreVersion` | A follower answers its UI's `Hello` itself |
| 3 | The Wasm module only in the leader's worker | Also in a follower, without a vault, for requests that need none (`ParseMarkdown`, the registry) | A tab with no vault must parse a pasted note |
| 4 | On a new epoch, `Subscribe` is resent | Failed with `leaderChanged` like the other per-epoch requests; the client says `Hello`, sends `OpenVault`, subscribes and reopens | A resent `Subscribe` would duplicate the client's own; the new core has no vault open |
| 5 | The sketch's requests | Adds `ListVaults`, `CreateVault`, `DeleteVault` (were reserved), `ListFiles`, `ReadFileRange`, `WriteFileBegin`/`Chunk`/`Commit`/`Abort`, `modified` on `WriteFile` (storage.md); `UploadId`, `VaultSummary`, `FileList`, `ListedFile`, `EntryKind`; `notFound`/`upload` | storage.md asked for them |
| 6 | `write_file(path, bytes, overwrite)` | Adds `modified: Option<Timestamp>` | `WriteFile` carries it |
| 7 | The Markdown metadata table (UTF-16 `TextRange`, `Property`, `TaskItem`, tagged `PropertyValue`) | P0-04's types (`Span`, UTF-8 bytes from the parser and UTF-16 units on the wire since P0-05b, `Frontmatter`, untagged `PropertyValue`, `Task`, ...); `NoteMetadata` fields camelCase on the wire | P0-04 merged with them; the range unit is open question 7 |
| 8 | TypeScript exported into `target/` | `apps/web/src/core/protocol.gen.ts`, checked for staleness | P0-05a picks the path |
| 9 | Each request "maps to one `Vault` method" | Also: each request has a class (`local`, `read`, `write`, `session`) and a reply type in `Request::CATALOGUE` | The relay and the epoch rules need them; the TypeScript gets them as `REQUESTS` |
| 10 | `Reply::NoteMetadata { value: NoteMetadata }` | `value: Box<NoteMetadata>` in Rust; the wire shape is unchanged | It is far larger than every other reply |

## Changes made by P1-01c

P1-01c wired the vault requests through the worker ([worker-protocol.md](worker-protocol.md#what-p1-01c-wired)).

| # | Was | Now | Why |
|---|---|---|---|
| 1 | `WebEnv` in `core-wasm` (P0-05b), not built | Built: `crates/core-wasm/src/env.rs` | `Vault::open` needs an `Env` in the worker |
| 2 | The dispatcher answers one client | `Dispatcher::with_host` and `handle_from(client, message)`: subscriptions belong to a client, and the vault closes when its last client leaves | "`CloseVault` detaches one client" |
| 3 | A second tab is a follower; `Busy` never reaches a web UI | Until the follower relay is built, `OpenVault` in a second tab answers `busy`/`vaultInUse` and the UI says the vault is open in another tab | The relay is a later row. P1-01d built it, so this change is undone: a second tab follows |
| 4 | `VaultInfo.name` empty until the registry supplies names | `OpenVault` and `VaultInfo` fill it from the registry row | The registry exists |

## Changes made by P1-02b

P1-02b built the document model ([document-model.md](document-model.md),
[the implementation plan](document-model-impl-plan.md)) and applied the changes
document-model.md asks of this note. Each is applied above.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | "After a note's first upload its id never changes" (`FileIdReplaced`) | The two cases of [FileId](#fileid); the second can retire an id that was already uploaded | document-model.md, change 1 |
| 2 | `LineageId` "defined by P1-02a" | Local, random, stored with the document, never synced, new only when the core replaces the document | Change 2 |
| 3 | "Rename of a folder is a rename of each entry under it" | One write on the folder's entry; folders cross as `VaultPath` | Change 3 |
| 4 | "A note's text has one owner at a time" | The document is the text, the file follows it, an outside change is merged before a read returns | Change 4 |
| 5 | Yjs client ids unspecified | From `Env::fill_random`, never stored | Change 5 |
| 6 | No document-model warnings | `collisionRenamed`, `conflictCopy`, `resurrected`, `massDeleteHeld` (`conflict`, only in `Warning`s) and `notEditable` (`denied`), with the targets in [Events](#events) | Change 6. A `conflictCopy` carries the copy's path |
| 7 | Origins of model changes unspecified | Repairs, merges and attaching report `Sync`; `write_file` onto a note reports `Local` | Change 7. `Agent` is an accepted proposal's origin (P3-06a); agent tools never write |
| 8 | `create_note` | Its text is the genesis | Change 8 |
| 9 | Open question 1, when an id is replaced | Answered: ids stay random, the genesis is content-addressed | Change 9. Where private state lives was already resolved (outside the vault folder) |
| 10 | `syncPending` asked for | Not added. A delete of a note whose document is not here yet fails with `Error::Busy` (kind `busy`, retryable; its code is still `vaultInUse`). P4-12, which brings the first download, adds `syncPending` | Only an attached vault before its first download meets it; no row before P4-12 can make that happen outside tests |
| 11 | "One `Entry*` event per file and one `Folder*` event for the folder" | A folder event covers what is under it: no `EntryRenamed` for entries moved by their folder's rename, no `EntryDeleted` for entries deleted with their folder | A folder of more than 1,024 files would otherwise overflow every subscription's queue on each rename. Proposed; the owner confirms |
| 12 | `VaultConfig::new` only | Adds `VaultConfig::from_sqlite`: files and state in one SQLite database, a note's write and its record in one transaction | storage.md's colocated path (the web) |
| 13 | `rename` and `rename_folder` with `update_links: true` | Failed with `unsupported`/`capability` until P1-08a; P1-08a rewrites links (link-resolution.md, "Rewriting links") | The split: rename semantics here, link rewriting in P1-08a |

What the vault does now: `open` migrates the state store to version 2, loads the path map,
recovers the op log, runs the after-change step once and starts the scan in the
background; the tree, content, file and folder methods work, with `restore` inside the
crate until a row adds the trash view. P1-05a filled in `open_doc` and the sessions (below);
a separate row wires `openVault` and the read and write requests.

## Changes made by P1-05a

P1-05a built document sessions and the editor binding. The API above is as built; these
points settle what the note left open.

| # | Point | As built |
|---|---|---|
| 1 | Echo suppression | A committed editor update carries its `SessionId` to the note's listeners; that session skips it, every other session gets it with origin `Local`. No `"local:<SessionId>"` `yrs` origin is needed |
| 2 | Merging queued updates | `DocEventStream` turns the note's signals into events as it is read, merging each run of one origin with `merge_updates_v1` over whatever is queued then. A session runs no task of its own; read a session's events from one place |
| 3 | When `Reset` is sent | After a failed commit reloaded the document (same lineage); when the session's note now resolves to another document (a merged loser's session moves to the keeper, E41 c) or its lineage changed; and after `apply_update` with a stale lineage, unless the session already told its editor the current lineage. `apply_update` with a stale lineage fails `conflict`/`lineageChanged` |
| 4 | Order of one session's updates | `apply_update` calls of one session run one at a time, in call order. The web client also keeps one `applyUpdate` in flight per session and merges what queues behind it |
| 5 | Closing | `DocSession::close`, dropping the session and `Vault::close` all end it: nothing is delivered after, not even queued events |
| 6 | Dispatcher | `Dispatcher::handle_from(client, …)`/`dispatch_from` carry the client; sessions belong to the client that opened them (`notFound`/`session` for anyone else, `notFound`/`vault` with no vault). `set_vault` is the seam `openVault` fills; `doc_events(session)` and `has_session` let the facade post `doc` messages after the `docSnapshot` reply and stop at `closeDoc`; `client_gone` ends a client's sessions |
| 7 | `WebEnv` | In `core-wasm` (`env.rs`): `spawn_local`, inline blocking work, `setTimeout` sleeps, `crypto.getRandomValues` |

## Open questions

1. **When can a `FileId` be replaced?** Answered by document-model.md (P1-02a): ids stay
   random, and it is a note's genesis that is content-addressed. An id is replaced in
   the two cases in [FileId](#fileid), and never otherwise.
2. **The vault registry.** Where the list of vaults lives on the web (it must be
   readable by a tab that is not the leader of any vault) and natively. P1-01a decides.
3. **Bookmarks and Obsidian.** Whether P1-09 imports `.obsidian/bookmarks.json` once,
   keeps it in step, or ignores it. Settled by P1-09: the app reads and writes the file itself, preserving unknown
   fields. See [bookmarks.md](bookmarks.md).
4. **Pull or callback events on UniFFI.** This note picks pull. A-01 confirms.
5. **Unlock in a follower tab.** `UnlockRequest` must not travel on T. Either the leader
   tab shows the unlock prompt, or the unlock moves to the tab that asked and makes it
   leader. P4-05a decides.
6. **Liveness of a follower.** The per-client Web Lock is an assumption that P0-05b must
   check in Chromium, Firefox and Safari (P0-S1 measured only Chromium). P1-01d uses it and
   checked it in Chromium only: a leader drops a reloaded follower's client when that
   tab's lock is granted to it (`e2e/vault.mjs`, `host.test.ts`).
7. **Text ranges.** Settled by P0-05b: decision 10 stands. `parse_note` counts UTF-8 bytes;
   the dispatcher converts every `Span` to UTF-16 code units with
   `NoteMetadata::to_utf16` when it builds a `noteMetadata` reply (and `Vault::metadata`
   does the same when it lands). See [worker-protocol.md](worker-protocol.md#open-questions).
8. **Maps on U.** Frontmatter properties cross as maps. A-02 decides whether `api`
   changes them to lists of key and value or `core-ffi` converts.

Resolved since the first draft, by the review: where state lives natively (app data
keyed by `VaultId`, outside the vault), several tabs (P0-S1's leader model), whether the
server sees ids (it never does), `NoteId` renamed to `FileId`, bytes on B (base64 in the
codec), cancelled writes (best effort, never `cancelled` after a commit), internally
tagged newtype variants (banned), Swift offsets (UTF-16 kept).

## Advisor review

The advisor reviewed the first draft. Every point and what was done:

| # | Point | Done |
|---|---|---|
| 1 | Multi-tab model from P0-S1, boundary T, `(ClientId, RequestId)`, per-client routing, bytes copied on T, `Busy` native only, lock and pool per `VaultId` | Applied: [Several tabs](#several-tabs-on-the-web), boundary T, `ClientId`, `TabMessage`, `Busy` marked native only |
| 2 | `epoch` in `Ready`, a message for a new epoch, what is resent, `leaderChanged` for writes | Applied: `Epoch`, `ServerMessage::Epoch`, `TabMessage::Leader`, [Epochs](#epochs), `interrupted`/`leaderChanged`. One change: a pending `ApplyUpdate` is not resent as is, because its session id belongs to the old epoch; reopening the session sends the same updates through the state-vector diff |
| 3 | `PROTOCOL_VERSION` in the hello, channel and lock names; the older tab reloads and never forwards | Applied to the hello and the channel name, plus a version-free control channel. Not applied to the lock name: the sahpool files are shared by every version, so they need one lock; a versioned lock would let an old and a new leader both try to open them |
| 4 | `lineage` and `stateVector` in `DocSnapshot`; `Update \| Reset` per session | Applied, and `ApplyUpdate` carries the lineage it was made against |
| 5 | Persistent alias for a replaced id, resolved at every entry; reset of open sessions; matching on the decrypted path map by clients | Applied in [FileId](#fileid); details to P1-02a |
| 6 | `StateStore` opaque and owned by P1-01a; `VaultConfig` non-exhaustive with a constructor; `browser { vaultId }`; `rusqlite` not behind `index`; exact bytes on the web | Applied. The `index` and `markdown` features were removed altogether |
| 7 | `rename_folder`, `delete_folder`, folder events | Applied: methods, requests, `FolderCreated`, `FolderRenamed`, `FolderDeleted` |
| 8 | B as the editor-host subset, with read-only queries | Applied in [Boundary B](#boundary-b-the-editor-host); `VaultPath` and `NoteMetadata` now cross B |
| 9 | `FileId` and `VaultId` are vault secrets; separate server object ids; `fileId` not safe in a report; `VaultId` local; `VaultInfo.name` sensitive | Applied |
| 10 | Redacting `Debug` for `VaultPath`; `Fatal.message` not safe; no paths in tracing | Applied, and the tracing rule also bans ids |
| 11 | Best-effort cancel | Applied in [Cancellation](#cancellation) |
| 12 | Two-stage parsing, replies with the id | Applied |
| 13 | No newtype variants in tagged enums; keep the browser round-trip test | Applied: every variant is a struct variant; `Reply` uses `value` |
| 14 | Closed `code` enum, `retryable`, `Conflict` not retryable, codes for a read-only vault and lost permission | Applied: `ErrorCode`, the codes table, `denied`/`readOnlyVault` and `denied`/`permissionLost` |
| 15 | `EntryRenamed` with the new `FileEntry`; merge only within one origin; events-before-reply only for synchronous `Entry*` | Applied (also for `Folder*`) |
| 16 | Reserve `ListVaults`, `CreateVault`, `DeleteVault`; who mints `VaultId` | Applied |
| 17 | No JS handles on W; import and export as batches; `write_file` onto a loaded note is diffed in | Applied |
| 18 | Where UI state lives | Applied: [Where UI state lives](#where-ui-state-lives), with reserved vault-data requests |
| 19 | `Env::spawn_blocking` | Applied, with the `blocking` helper and a rule for `rusqlite` |
| 20 | Optional `version` and `identity` in `FileStat` | Applied; details to P1-01a |
| 21 | State in app data keyed by `VaultId` | Applied |
| 22 | Keep random ids; ask P1-02a when replacement happens | Applied: open question 1 |
| 23 | Rename to `FileId`, field `id` | Applied. Records about one file use `id`; records that also carry a session or a path of their own (`DocSnapshot`, `DocEvent`, `CoreError`) use `fileId` so the meaning is plain |
| 24 | Cut UniFFI from P0-03b, `EventFilter`, `Locked`, `encryptedAtRest`, the Swift offsets question | Applied |
| 25 | Base64 in the bridge codec; attachments through a URL scheme | Applied |
| 26 | Reserve `Transport`; cap `IndexUpdated`; say why `Origin` is an object | Applied |
