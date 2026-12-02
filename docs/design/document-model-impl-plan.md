# Document model: implementation plan

Row: P1-02b ([#21](https://github.com/radumarias/robsidian/issues/21)). Status: plan for the
advisor's first review. No code is written before the review.

This plan turns [document-model.md](document-model.md) (P1-02a) into code in
`robsidian-core`, on top of the storage trait, `StateStore` and `SqliteVault` of
[storage.md](storage.md) (P1-01b) and the API of [core-api.md](core-api.md). It names the
modules and types, how the documents are stored, how the op log is used, the test for
each example the note assigns to P1-02b, what is left for later rows, and the risks.

> **Done when** (docs/plan/tasks-v1.md): A unit test for each case the note assigns to
> P1-02b passes.

Issue #21 still carries the old text ("each case in the note"); the pull request updates
the issue body to the plan's text.

## Decisions in one list

1. Two layers. `crate::model` is pure: genesis, the diff, the merge by hunks, the
   envelope, registers, the view with its repairs, and `plan_join`. It does no I/O and
   takes randomness only from `&dyn Env`. `crate::vault` holds the state, the storage
   calls, the op log, the events and the flows.
2. One `async_lock::Mutex<Model>` per vault serializes every change. A flow takes it,
   computes in memory, commits to state, then changes files, then emits. The lock may be
   held across `.await` (it is async); a `yrs` transaction never is.
3. A document change is applied in memory, its update taken with
   `TransactionMut::encode_update_v1`, committed to state, and only then given to
   listeners (sessions later, the sync outbox later). A failed commit reloads that
   document from state (decision 16 of the note).
4. Each document is stored as a base plus a tail in one generic pair of tables, for the
   vault document and every note document alike. The note's merge base is the stored
   base; the vault document's base is only a compaction point.
5. The state schema moves to `user_version` 2: one migration adds the document-model
   tables and `op_log` to the database P1-01b created.
6. Note writes use the colocated transaction (`SqliteStorage::write_in`) when the config
   came from `VaultConfig::from_sqlite`; every other file change (rename, remove, folder,
   trash) goes through the op log on every backend.
7. The view is a pure function of a plain Rust snapshot of the vault document plus a few
   local facts (case mode, which note documents are held, which deleted notes have edits
   past `gone`). It returns paths and the repairs to the fixed point. Files follow the view
   at once; the repairs are written back after the 0 to 2 s jitter.
8. Two devices in a test are two `Vault`s on their own `ManualEnv`, `MemoryStorage` and
   `StateStore`, joined by an exchange helper that calls the internal replica seam P4-08
   will build on. The harness lives in `vault::testkit` under `test-util` so P1-02c
   reuses it.
9. In-app edits in tests go through the seam P1-05a's `DocSession::apply_update` will
   call: an editor-side scratch `Doc` per (device, note) makes the edit and sends the diff
   as a v1 update.
10. Crash tests use `MemoryStorage::crash_after` for files and a new `StateStore`
    fault tool for state; a restart is a new `Vault` on `files.reopen()` and the same
    `StateStore`.

## Crates

Re-checked with `cargo info` on 2 December 2026; all are the latest.

| Crate | Pin | Use |
|---|---|---|
| `yrs` | `=0.28.2`, default features | Vault and note documents |
| `similar` | `=3.2.1`, features `unicode` | The diff. `TextDiffConfig::timeout` is never set: its `Instant::now()` panics on Wasm |
| `sha2` | `=0.11.3` | Genesis ids, file and attachment hashes |
| `unicode-segmentation` | `=1.13.3` | Prefix and suffix trim on grapheme clusters, grapheme distance |
| `async-lock` | `=3.5.0` | The model lock (core-api.md names it for this row) |
| `yjs` (npm, dev) | `13.6.33` | The golden-vector check in `apps/web` |

Checked here: a scratch crate with the four Rust crates builds for
`wasm32-unknown-unknown`; `yrs` pulls `fastrand` with `getrandom` 0.4 (`wasm_js`) and
`wasm-bindgen` resolves to the workspace's 0.2.130. The core never calls `Doc::new`,
`Options::default`, `Options::with_client_id` or `ClientID::random`, the only `yrs` paths
that draw from `fastrand`; `Doc` is `Send + Sync` (it declares both), and no `yrs`
observer is used, so the `yrs/sync` feature does not matter.

## Modules and types

### `crate::model` (pure)

| File | Holds |
|---|---|
| `model/mod.rs` | `TEXT_ROOT = "markdown"`, `FolderId` (UUID v4 form, internal, never crosses), `Hash([u8; 32])` (SHA-256, `Hash::of(&[u8])`, streamed `Hasher`) |
| `model/client.rs` | `fresh_client(env, avoid: &StateVector) -> ClientID` (53 bits from `fill_random`, drawn again while in `avoid`), `note_options(lineage, client)`, `vault_options(client)` (`with_guid_and_client_id`, `OffsetKind::Utf16`, `skip_gc: false`), `state_vector_of(updates) -> StateVector` (union of `encode_state_vector_from_update_v1` of base and tail, read before the `Doc` is built) |
| `model/genesis.rs` | `GENESIS_DOMAIN = b"robsidian/genesis/v1\0"`, `genesis_id(&str) -> Option<u64>` (`None` for the empty text), `genesis_update(&str) -> Option<Vec<u8>>`, `at_genesis(&Doc) -> bool` (state vector holds only the genesis id, delete set empty) |
| `model/text.rs` | `Op { tag: Equal \| Remove \| Insert, text }`, `diff(old, new) -> Vec<Op>` (the note's diff: grapheme trim, Histogram lines, Myers graphemes up to 2,000 per side), `apply(&TextRef, &mut TransactionMut, &[Op])` (running UTF-16 position), `Hunk`, `merge_text(base, onto, other) -> Result<Vec<Hunk>, Conflict>`, `apply_hunks`, `grapheme_distance(a, b)` |
| `model/envelope.rs` | `Envelope { bom: bool, eol: Eol, exceptions: Vec<(u32, Eol)> }`, `Eol { Lf, CrLf, Cr }`, `decode(&[u8]) -> Decoded { Text { text, envelope } \| NotUtf8 }`, `encode(new, old, &Envelope) -> Vec<u8>` (line diff of old and new canonical texts maps each break's ending), `Envelope::to_bytes` / `from_bytes` for the disk record |
| `model/register.rs` | `Reg<T> { value, rev: u64, base: u64, by: By, rw: Option<Rewrites> }`, `By { User, Repair }`, `EntryState { Live, Trashed(Gone), Deleted(Gone), Merged(Id) }`, `Gone { Sv(Vec<u8>) \| Hash(Hash) }`, `Blob { hash, size, seen: Vec<Hash> }` (at most 8), and `to_any` / `from_any` for each (`[value, rev, base, by]` arrays, numbers as `f64` below 2^53). `Rewrites` round-trips P1-08a's `rw` map; P1-02b reads it and never writes it |
| `model/vaultdoc.rs` | `VaultDoc` over a `yrs::Doc` with roots `files`, `folders`, `meta { format: 1 }`. Reads: `snapshot() -> Snapshot`. Writes, each inside a caller's `TransactionMut`: `insert_file`, `insert_folder` (`MapRef::insert` of a `MapPrelim`, never `get_or_init`), `set_name`, `set_parent`, `set_state`, `set_blob`, `repair(Repair)` (`Map::try_update`). `max_rev()`. A `meta.format` above 1 marks the vault read-only |
| `model/snapshot.rs` | `Snapshot { files: BTreeMap<FileId, FileRec>, folders: BTreeMap<FolderId, FolderRec> }`, plain Rust. `FileRec { kind, name, parent, state, genesis, blob }`, `FolderRec { name, parent, state }`. An entry whose registers do not decode is left out and reported once as a `Warning` (`corrupt`/`pathMap`) |
| `model/view.rs` | `CaseMode { Exact, Key }` (from `StorageCaps`: `Key` unless both `case_sensitive` and `normalization_sensitive`), `LocalFacts { case, held: BTreeSet<FileId>, past_gone: BTreeSet<FileId> }`, `View { files: BTreeMap<FileId, VaultPath>, folders: BTreeMap<FolderId, VaultPath>, by_path, merged_into }`, `compute(&Snapshot, &LocalFacts) -> (View, Vec<Repair>)`, `Repair { Rename, Reparent, Merge, MergeNotes { loser, keeper }, Resurrect }`, `free_name(stem, ext, siblings) -> String` |
| `model/join.rs` | `plan_join(&Provisional, &Shared, &dyn Env) -> JoinPlan` with the note's `Provisional`, `LocalNote`, `Shared`, `JoinPlan`, `NotePlan`, `ConflictCopy`; `conflict_name(path, date)` |
| `model/date.rs` | `utc_date(Timestamp) -> (i32, u8, u8)` (days-from-civil, no new crate) for `(conflict YYYY-MM-DD)` |

### `crate::vault`

| File | Holds |
|---|---|
| `vault/mod.rs` | `Vault` and `VaultConfig` (adds `from_sqlite`), the public methods wired below |
| `vault/model.rs` | `Model { vault: VaultState, notes: HashMap<FileId, NoteState>, files: HashMap<FileId, DiskRecord>, folders: HashMap<FolderId, VaultPath>, aliases: HashMap<FileId, FileId>, attached: bool, read_only: bool }`. `VaultState { doc, snapshot, view, max_rev }`. `NoteState { doc, lineage, base: Vec<u8>, tail_upto: i64, candidate: Option<Candidate>, first_text: Option<String>, dirty_since: Option<Timestamp> }`. `DiskRecord { path, stat: FileStat, hash, envelope: Option<Envelope>, trash_path: Option<VaultPath> }` |
| `vault/persist.rs` | The migration SQL and every read and write of the `dm_` tables and `op_log`, as functions over `&Transaction` / `&Connection` that run inside `StateStore::write` / `read` closures |
| `vault/oplog.rs` | `FileOp` (storage.md's five operations), `begin(tx, op) -> seq`, `finish(tx, seq)`, `recover(model, files)` with the tables below |
| `vault/open.rs` | `Vault::open`: load, recovery, then the scan as a spawned task; `ready` waits for it |
| `vault/scan.rs` | Import of new files, outside changes to known files, files gone from storage |
| `vault/outside.rs` | The note's steps 1 to 7 for one changed note file, and for `write_file` onto a note |
| `vault/flush.rs` | The debounce task and "Writing the file" |
| `vault/ops.rs` | Local vault-document operations: create, rename, move, delete, restore, folder create, rename and delete, attachment change |
| `vault/after.rs` | What follows every vault-document change, local or remote: snapshot, view, events, files following the view, scheduling repairs, twin merges, resurrection, attachment conflicts |
| `vault/files.rs` | Files following the view: moves in target order with a hidden temporary name for cycles, folder creation and removal, `.trash/` moves |
| `vault/replica.rs` | The seam P4-08 builds on: `replica_state()`, `export_since(&ReplicaState) -> Vec<SyncItem>`, `apply_remote(Vec<SyncItem>)`; `SyncItem { Vault(Vec<u8>), Note(FileId, Vec<u8>) }`. Hooks `RemoteFetch` (step 4) and `BlobSource` (attachment bytes, P4-09) |
| `vault/attach.rs` | `attach_as_creator`, `provisional() -> Provisional`, `export_shared() -> Shared`, `apply_join(JoinPlan)` with progress marks |
| `vault/events.rs` | The view diff to `Entry*`, `Folder*`, `FileIdReplaced` events; `FileChanged`; `Warning`s; emitted after the commit and before the method returns |
| `vault/testkit.rs` | `cfg(any(test, feature = "test-util"))`: `Device`, `Backend { Memory, Colocated }`, `exchange`, `exchange_vault_only`, `settle`, `assert_converged`, the editor-side scratch docs |
| `vault/tests/*.rs` | The example tests below |

Seams other rows call, all `pub(crate)` until their row needs more:

| Seam | For |
|---|---|
| `Vault::apply_local_update(id, update, origin)` and the post-commit listener list per note | P1-05a's `DocSession` (sessions, `Reset`, lineage check) |
| `Vault::replica_state`, `export_since`, `apply_remote`, `attach_as_creator`, `provisional`, `export_shared`, `apply_join`, `RemoteFetch` | P4-08 |
| `BlobSource` | P4-09 |
| `Vault::check_path(path)` and `rescan()` | P2-04's watcher and P1-15a's rescan on focus |
| The `index::update(tx, …)` call site in the colocated note write, a no-op | P1-04a |
| `Reg::rw` read in the resurrection check | P1-08a writes it |

### Public `Vault` methods this row fills in

| Method | Behaviour |
|---|---|
| `open`, `ready`, `close` | Load and recover in `open`; the scan runs in the background (`Scanning`, `ScanProgress`); `ready` resolves after it; `close` flushes every dirty note first |
| `list`, `entry`, `id_for_path` | From the view. `id_for_path` compares keys when the local storage ignores case. `size` and `modified` come from the disk record |
| `read_text` | The note document's text. When `caps.external_writers`, the file is stat'ed first and an outside change is merged before the read returns (core-api.md change 4). An attachment is `invalid`/`notANote`; a note held as bytes is `denied`/`notEditable`; an entry whose document has not arrived (only reachable through the replica seam in this row) is `notFound`/`file` until it does |
| `read_bytes` | The file's bytes; for a dirty note, its current text encoded with its envelope |
| `create_note` | E1; the text is decoded like file bytes, so a `\r\n` in it goes to the envelope |
| `write_file` | New path: a create (note or attachment). A note's path: the outside-change steps with origin `Local` (E23). An attachment's path: new bytes and `blob` |
| `rename` | Name and parent registers, folders created as needed, the file moved. `update_links: true` fails with `unsupported`/`capability` until P1-08a |
| `delete`, `create_folder`, `rename_folder`, `delete_folder` | As in the note's Operations table |
| `open_doc` | Stays `unsupported` until P1-05a |

The dispatcher is not wired here: no row has wired `openVault` yet, and every request but
`parseMarkdown` needs an open vault. P1-05a, which needs `openVault`, `openDoc` and
`applyUpdate` over the worker for its own check, wires them with the read requests.
worker-protocol.md is updated to say so.

## The in-memory model

- At open the vault document, the disk records, the local folder paths and the aliases
  are loaded. A note document is loaded on first use and then kept; there is no eviction
  in this row (P1-16b measures).
- Every document gets a fresh client id at each load, drawn after the stored base and
  tail have been read, so no stored client and no genesis id is drawn. Scratch documents
  get their own fresh ids, also avoiding the target document's state vector.
- Lineages are minted from `Env` (`LineageId::generate`) and stored; they change only on
  the note's Lineage table events.
- Background tasks (the debounce flush, the repair task) hold a `Weak<VaultInner>`, so a
  dropped vault stops them and a test restart starts clean.

## Persistence

One migration, `user_version` 1 to 2, run by `db::init` from an ordered list in
`storage/sqlite/migrations.rs`; the document-model SQL itself lives in
`vault/persist.rs`. `SCHEMA_VERSION` becomes 2; a fresh database runs the `fs_` schema and
then every migration. P1-04a adds version 3 the same way.

```sql
-- Base plus tail, for the vault document (doc = 'vault') and each note (doc = FileId).
CREATE TABLE dm_doc (
  doc        TEXT PRIMARY KEY,
  lineage    TEXT,               -- notes only
  base       BLOB NOT NULL,      -- one update v1; for a note, its merge base
  candidate  BLOB,               -- a note's state when a pending write was encoded
  cand_upto  INTEGER,            -- the last tail seq the candidate covers
  first_text TEXT                -- provisional vault: written with the first change past genesis
) WITHOUT ROWID;
CREATE TABLE dm_tail (
  doc    TEXT NOT NULL,
  seq    INTEGER NOT NULL,       -- grows per doc; compaction keeps the last seq of what it merged
  data   BLOB NOT NULL,          -- one update v1, as encode_update_v1 gave it
  PRIMARY KEY (doc, seq)
) WITHOUT ROWID;

-- This device's file for each entry: the disk record and the local path.
CREATE TABLE dm_file (
  file_id    TEXT PRIMARY KEY,
  path       TEXT NOT NULL UNIQUE,
  size       INTEGER NOT NULL,
  modified   INTEGER NOT NULL,
  version    BLOB,
  identity   BLOB,
  hash       BLOB NOT NULL,      -- SHA-256 of the bytes
  envelope   BLOB,               -- notes held as text
  trash_path TEXT                -- where this device put it in .trash/
) WITHOUT ROWID;
CREATE TABLE dm_folder (folder_id TEXT PRIMARY KEY, path TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE dm_alias  (old TEXT PRIMARY KEY, new TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE dm_meta   (key TEXT PRIMARY KEY, value) WITHOUT ROWID;   -- attached: 0 or 1

-- storage.md's op log. One row per file change in flight.
CREATE TABLE op_log (
  seq      INTEGER PRIMARY KEY AUTOINCREMENT,
  op       INTEGER NOT NULL,     -- 1 Write, 2 Rename, 3 Remove, 4 RenameDir, 5 RemoveDir
  file_id  TEXT,
  path     TEXT NOT NULL,
  to_path  TEXT,
  old_hash BLOB,
  new_hash BLOB,
  files    BLOB                  -- RemoveDir: (FileId, path, hash) triples
);

-- A join being applied: the stored plan, one row per step, marked done in the step's own
-- transaction.
CREATE TABLE dm_join (
  seq   INTEGER PRIMARY KEY,
  kind  INTEGER NOT NULL,        -- 1 copy, 2 vault update, 3 note plan, 4 local file
  file_id TEXT, path TEXT, data BLOB,
  done  INTEGER NOT NULL DEFAULT 0
);
```

| What the note keeps | Where |
|---|---|
| Vault document: base and tail | `dm_doc('vault')`, `dm_tail` |
| Per note: lineage, merge base, tail, candidate, first text | `dm_doc(FileId)`, `dm_tail` |
| Per file: local path, stat, version, identity, SHA-256, envelope | `dm_file` |
| Local folder paths | `dm_folder` |
| Local aliases | `dm_alias` |
| Join progress | `dm_join` |
| Provisional or attached | `dm_meta('attached')` |
| Link-rewrite journal, multi-document operations | Not created here; P1-08a adds them |

Rules:

1. Every committed transaction on a document appends one `dm_tail` row in the same state
   transaction as its record (decision 16). P1-15a may batch editor keystrokes; this row
   commits each update.
2. The base of a note moves only when a write or a merge is recorded; it is then
   `encode_state_as_update_v1` of the document at that moment, and the tail rows it
   covers are deleted in the same transaction.
3. The tail is compacted when it passes 500 rows or 1 MiB: the rows past `cand_upto` and
   the rows up to it are merged separately with `merge_updates_v1`, each into one row
   that keeps the last `seq` it covers, so `cand_upto` stays right. The vault document's
   tail is folded into its base instead, since it has no merge base.
4. In a provisional vault, the transaction that appends a note's first tail row while
   the document is at its genesis also writes `first_text`. Attaching clears the column.
5. A client id is never stored.

## Flows

### Open

1. Load `dm_meta`, the vault document (base plus tail), `dm_file`, `dm_folder`,
   `dm_alias`. A vault document that fails to load is `corrupt`/`pathMap`.
2. Op-log recovery, below, before anything else touches files.
3. Resume a join whose `dm_join` rows are not all done.
4. Spawn the scan; the state is `Scanning` until it ends, then `Ready`.

The scan lists storage recursively. Paths with a dot segment are skipped (they get no
id), except that `.trash/` is where this device's trashed files go.

| Found | Action |
|---|---|
| A tracked file, same stat | Not dirty: nothing. Dirty: flush |
| A tracked file, other stat | Outside change (steps 1 to 7) |
| An untracked file | New entry in a vault transaction shared by a batch of a few hundred files (one `rev` per batch, `base` 0, `by: user`), origin `Disk`; a note gets its genesis and document, an attachment or a non-UTF-8 note a `blob` |
| An untracked folder | Folder entry |
| A tracked file that is gone | Written as `trashed` (rule 3 of the note's outside-path section), unless the batch would trash more than 50 files and more than 20% of them: then nothing is written and a `Warning` (`massDeleteHeld`) is sent |

Matching vanished and new files by identity or content, and one folder rename for a moved
folder, are P2-04's (E14, E15); here they are a delete plus a create.

### A local edit

`apply_local_update(id, update, origin)`: decode (`invalid`/`updateMalformed`), apply to
the note document in a transaction with origin `"local"`, take the transaction's update,
commit it as a tail row (with `first_text` when rule 4 applies), hand it to the note's
listeners, mark the note dirty and arm the debounce. An edit to a note whose entry is
trashed or deleted runs the resurrection check (below).

### Writing the file

The note's steps, with the op log:

1. Encode the text with the envelope. If its hash is the disk record's, commit a new base
   and an empty tail; stop.
2. Colocated: one state transaction holds `write_in` (with `Unchanged(stat)`), the new
   base, the covered tail rows deleted, the new disk record and the index call site. No
   op-log row. On `Conflict`, merge the outside change first, then start again.
3. Otherwise: commit `op_log` `Write { file_id, path, old_hash, new_hash }` and the
   candidate (`dm_doc.candidate`, `cand_upto`); `Storage::write(path, bytes,
   Unchanged(stat))`; then commit step 3 at once (new disk record, candidate as base,
   covered tail rows deleted, op-log row and candidate removed). On `Conflict`: drop the
   row and the candidate in one commit, merge the outside change, start again.

Step 3 is committed eagerly in this row, which makes the crash points of E25 exact;
P1-15a may fold it into the next transaction, as storage.md allows.

### An outside change (steps 1 to 7)

As the note states, with these choices:

- Step 4 calls `RemoteFetch::fetch(file_id)` only when the vault is attached and a fetch
  hook is installed. No hook is installed outside tests in this row; the E26a tests
  install one that returns the other device's updates.
- The scratch merge checks that the base's text, encoded with the disk record's envelope,
  has the disk record's hash. If not, or the base cannot be read, the file's text is
  written as a conflict copy next to the note with a `Warning` (`conflictCopy`), and the
  document is left alone.
- Step 7 is one `StateStore::write`: the update as a tail row, the new or kept base, the
  emptied or kept tail, the new disk record. Listeners see the update after it. A failed
  commit reloads the note from state.
- The immediate write after a merge that leaves the text different from the file is a
  normal flush.

### Vault-document operations

Each local operation is one `TransactionMut` on the vault document with origin `"local"`
and one new `rev` (`max_rev + 1`); the update is committed as a tail row together with
any note-document change of the same operation (the genesis of `create_note`) and any
`op_log` rows for the file changes that follow. Then the files change, then the after-change
step runs. Refusals before any write: a path whose parent chain crosses a file, a folder
moved into itself (`invalid`), and a name taken in the view (see Questions, 3).

`delete` writes `gone` from the note document as this device holds it (every document is
held in this row). `delete_folder` writes the folder's `["deleted"]` and each visible entry
under it, one transaction. `restore` (state back to `live`, the file written back from the
document, the trash copy removed when its hash still matches) is model-level only, since
core-api.md has no restore method; E6 tests it.

### After every vault-document change

Local or remote, in this order, under the model lock:

1. Decode the snapshot; compute `LocalFacts` (held documents; for each trashed or deleted
   note, whether its state vector is past `gone`, ignoring clock ranges listed in the
   name and parent registers' `rw`).
2. `view::compute` to the fixed point: merged entries through `into`, cycles broken at the
   greatest `(rev, id)`, visible folders, visible files, clashes (exact or by key per
   `CaseMode`), keeper (folder first, then smallest `(rev, id)`), merge when eligible,
   else the first name free by key. Repairs carry `rev = max_rev + 1` and `base` = the
   register's current `rev`.
3. Diff the old view against the new one and emit events with the change's origin
   (`Sync` for remote updates and repairs).
4. Files follow the view (below).
5. Note twins whose two documents are both held: apply `encode_diff_v1` of the loser
   against the keeper's state vector to the keeper's document (origin `"sync"`, committed
   as a tail row of the keeper), carry the loser's disk record over to the keeper (the
   file is at the keeper's path already), send `FileIdReplaced`. The keeper is dirty and
   gets written.
6. Attachments: a register whose hash is neither the disk record's hash nor has it in
   `seen`, while the disk record's hash is this device's own write, makes this device
   write its bytes as `stem (conflict YYYY-MM-DD).ext`, a new attachment; then the
   winner's bytes come from `BlobSource` when it has them.
7. If repairs remain to be written, arm the repair task: sleep a random 0 to 2,000 ms from
   `Env`, take the lock, compute again, write what is still needed with `try_update` in
   one transaction (origin `"sync"`), including `state ["merged", keeper]`, `["live"]`
   for resurrections and the folder and file renames.

A remote note update for a merged loser whose state vector passes the keeper's is carried
into the keeper the same way. A remote note update for an id with no entry yet is stored
(new lineage) and shows when its entry arrives.

### Files following the view

Desired paths come from the view, current paths from `dm_file` and `dm_folder`.

1. Folders in target order, shallowest first: create missing ones
   (`create_dir_all`); move one whose local path differs (`RenameDir` through the op log),
   then update the current paths of everything under it in memory.
2. Files: move each whose local path differs (`Rename`). When the target is held by a
   tracked file that moves too, the chain is broken by moving one file to a hidden
   `.rbs-move-<16 hex>` name in the same folder first; the op log covers a crash.
3. Entries that left the view: a trashed note's file moves to `.trash/<name>` (` N` on a
   clash) and its `trash_path` is recorded; a deleted one is removed. Before either, the
   file's hash must match the disk record; if not, the outside change is merged first.
4. Entries with a held document and no local file are written from the document (no
   BOM, `\n`). Entries without a held document get no file yet.
5. A merge loser waiting for the keeper's document keeps its own file where it is, and
   the keeper gets no file (E5).
6. Folders that left the view are removed when empty, never with anything untracked in
   them.

### Attaching

- `attach_as_creator`: sets `attached`, clears every `first_text`. The test harness then
  takes `export_shared()` (the vault document and every note document as full updates).
- A joiner: scan, build `Provisional` (its notes' states, first texts, texts, file hashes;
  `deleted` from its tombstones, with their last path and genesis), call `plan_join`, then
  `apply_join`. The plan is stored as `dm_join` rows first, then applied in the note's
  order (copies, the shared vault document with the copies' entries and the aliases, each
  `NotePlan`, local files last), each step committed with its `done` mark. The model lock
  is held throughout, so no local edit falls between steps. Re-keying a local note to a
  shared id moves its `dm_doc`, `dm_tail` and `dm_file` rows and adds the alias.
- The note's "its local `VaultId` is replaced by the shared one" is not done: core-api.md
  keeps `VaultId` local and permanent, and the account-side id is P4-01's type. P4-02
  settles the wording.

## The op log

| Operation | Written by |
|---|---|
| `Write` | Note and attachment writes off the colocated path |
| `Rename` | File moves: rename, view changes, temporary names, `.trash/` moves |
| `Remove` | Permanent deletes |
| `RenameDir` | Folder renames and moves |
| `RemoveDir` | `delete_folder` with `Permanent`, listing the tracked files |

Recovery follows storage.md's tables, with P1-02a's row for a `Write` whose file matches
neither hash: of the old base and the candidate, the one whose text has the smaller
`grapheme_distance` to the file's text (a tie to the candidate) is the base, the file is
merged against it as an outside change, and the result is written as a new op. A `Rename`
whose target is a `.rbs-move-` name is finished to its final path from the view.

## Tests

Each example the note tags `[P1-02b]` has a test with its number in its name. Multi-device
tests start from A and B with the same exchanged state, both attached, unless the example
says otherwise, and end with `assert_converged`: the same view and texts on both (I1), no
two visible siblings with one key (I5), every id returned resolves (I6), no `\r` in any
note (I7). I2 and I3 are the expected texts, and a marker counted once where the example
inserts text.

The file and outside-change tests that need no fault tool run on both backends:
`Memory` (`MemoryStorage` and `StateStore::memory`, op-log path) and `Colocated`
(`SqliteVault::memory` through `from_sqlite`). Crash tests run on `Memory`.

### Path map: `vault/tests/path_map.rs`

| Example | Test | Checks |
|---|---|---|
| E1 | `e01_create_note_in_new_folder` | Folder and file entries and registers, one genesis item with the genesis client at clocks 0 to 6, the 7 file bytes, `FolderCreated` then `EntryCreated` (`Local`) |
| E2 | `e02_concurrent_renames_settle_on_one` | One register value on both (read, not predicted); the loser moves its file; `EntryRenamed` (`Sync`) there |
| E3 | `e03_rename_and_move_both_stick` | `Archive/Qux.md` on both; each register keeps its own `rev` and `base` |
| E4 | `e04_two_notes_at_one_path` | Keeper by `(rev, id)`; repair `["Roadmap 1.md", 10, 9, repair]`; both files; one write after the jitter, the second device's write is a no-op; `EntryRenamed` and `collisionRenamed` |
| E5 | `e05_daily_note_twins_merge` | The merged text exactly, `merged` state, one file per device, `FileIdReplaced`, applying the merge twice changes nothing |
| E5 | `e05_merge_waits_for_the_keepers_document` | With only the vault document exchanged: the keeper has the path, B's file stays, B's edits go to `f:db`, no `2026-12-02 1.md`; after the note documents arrive, as above |
| E6 | `e06_delete_wins_over_rename` | `trashed` with name `New.md`; files in each `.trash/`; `EntryDeleted` (`Sync`); restore gives `New.md` |
| E7 | `e07_edit_brings_a_deleted_note_back` | `live` written, `resurrected` warning, `Draft\nmore\n` on both |
| E8 | `e08_folder_rename_while_creating_inside` | `Job/a.md`, `Job/meeting.md` |
| E9 | `e09_folder_rename_and_file_rename` | `Job/b.md` |
| E10 | `e10_folder_cycle_is_broken` | Repair on the greatest `(rev, id)`; `X/Y/` on both; B's files moved |
| E11 | `e11_twin_folders_merge` | `merged` folder, both files under `Projects/`, `f:b`'s parent register untouched; a later move of `f:b` stands |
| E12 | `e12_folder_delete_while_creating_inside` | `Work/new.md` on both, `a.md` in each trash, `FolderCreated` (`Sync`) on A |
| E13 | `e13_case_clash_only_on_case_insensitive_storage` | (a) both kept on a case-sensitive device; (b) a case-insensitive device repairs `foo 1.md`, the case-sensitive one follows the register |
| E17 | `e17_old_id_reads_the_keeper` | `read_text`, `entry` on `f:db` answer for `f:da`; an alias does the same after a join |

### Outside changes and writes: `vault/tests/outside.rs`

| Example | Test | Checks |
|---|---|---|
| E18 | `e18_outside_change_nothing_pending` | Operations `insert(6, "🍪")`, `insert(13, "\nok")` in UTF-16; one transaction; `FileChanged` (`Disk`); new base |
| E19 | `e19_outside_change_with_pending_edits` | Merge by hunks conflicts; scratch merge; `Hello dear World!\nSecond line\n`; written at once |
| E19a | `e19a_merge_and_record_commit_together` | A failed step-7 commit stores nothing and the next open merges once; a crash after the commit and before the write ends with the same text once; never `WWorld!!` |
| E20 | `e20_outside_change_and_edit_at_one_place` | Both texts once, in the order the two client ids give |
| E21 | `e21a_crlf_kept_on_append`, `e21b_replaced_line_keeps_its_ending`, `e21c_bom_kept`, `e21d_no_final_newline_added`, `e21e_endings_only_change_is_no_edit` | The bytes written; for (e) no edit, no write, a new envelope |
| E22 | `e22_non_utf8_held_as_bytes_then_replaced` | (a) `blob`, `genesis` null, read-only, `notEditable`, never written; (b) old entry `trashed`, new note with `genesis("café\n")` |
| E23 | `e23_write_file_onto_a_note_merges` | As E19 with origin `Local`; the lineage is unchanged |
| E24 | `e24_own_write_echo_is_ignored` | Same stat: nothing; other stat, same hash: stat recorded, no edit, no event |
| E25 | `e25a_crash_before_record`, `e25b_crash_before_write`, `e25c_outside_edit_after_write_uses_candidate`, `e25d_tie_goes_to_candidate` | The recovery row taken, the final text (`a\nbc\n`, `a\nB\n`), distances 3/1 and 2/2 |
| E26 | `e26_restart_replays_base_and_tail` | `xyz\n` written after reopen; base moved, tail empty |
| E26a | `e26a_a_fetch_makes_it_equal`, `e26a_b_fetch_holds_more`, `e26a_c_file_holds_more` | With the fetch hook: no edit; written `Milk\nEggs\nBread\n`; `insert(10, "Jam\n")` |

### Attaching: `vault/tests/join.rs`

Each test calls `plan_join` and checks the plan, then applies it and checks both devices.
`model/join.rs` also tests `plan_join` alone on the same inputs.

| Example | Test | Checks |
|---|---|---|
| E27 | `e27_join_at_genesis_keeps_local` | R0, alias, `FileIdReplaced`, lineage kept, nothing to upload |
| E28 | `e28_join_merges_both_edits` | R2 on the first text, `insert(17, "!")`, `Hello brave world!\n` |
| E28a | `e28a_same_outside_change_kept_once` | R1, `Hello world\nTuesday\n` |
| E28b | `e28b_common_change_and_different_edits` | R2, `insert(17, "!")`, `Tuesday` once |
| E28c | `e28c_addition_taken_or_conflict_copied` | R2 `insert(20, "Call Ana\n")`; the `Wednesday` variant is R3 |
| E29 | `e29_equal_texts_take_shared` | R1, new lineage, file bytes unchanged |
| E30 | `e30_shared_holds_joiners_first_text` | R2 with the shared text as base, `insert(11, "- x\n")` |
| E30a | `e30a_joiner_holds_shared_first_text` | R2 with the joiner's text as base, no operation, no copy |
| E31 | `e31_no_base_makes_a_conflict_copy` | R3, `Plan (conflict 2026-12-02).md` holding `v1b` written first, one `conflictCopy` warning; a resumed join after the copy makes no second copy |
| E32 | `e32_joiners_rename_is_written` | Matched by genesis, R0, the shared `name` register gets `["Ideas 2025.md", 2, 1, user]` |
| E32a | `e32a_creators_rename_is_adopted` | B's file moves, the register is untouched |
| E33 | `e33_provisional_delete_trashes_shared_at_genesis` | Shared note trashed; the edited variant keeps it and writes it on B |

### Attachments: `vault/tests/attachments.rs`

| Example | Test | Checks |
|---|---|---|
| E34 | `e34_losing_version_becomes_a_copy` | A writes `plot (conflict 2026-12-02).png` with `h1`, B does nothing; the `seen` variant makes no copy |
| E35 | `e35_identical_attachments_merge` | `merged`; with different bytes, `img 1.png` |

### The genesis vector

| Test | Checks |
|---|---|
| `model::genesis::tests::golden_update_plan` | `genesis_id("# Plan\n- one\n") == 1921648015257371` and the 37-byte update equals the note's hex |
| `model::genesis::tests::same_text_same_update` | Two devices' genesis updates are byte-identical and merge into one text |
| `apps/web/src/core/genesis.test.ts` (vitest, `yjs` 13.6.33 as a dev dependency) | `yjs` reads the text, its state vector holds the 53-bit id exactly, a deletion of genesis characters puts the id in the delete set and syncs to a second replica, `Y.UndoManager` undoes over it with a 53-bit session client, and `yjs` encodes the document to the same bytes |

Both read one fixture, `crates/core/tests/fixtures/genesis-v1.json` (`text`, `genesisId`,
`update` hex), so they cannot drift apart.

### Pure tests

`model::text`, `model::envelope`, `model::view` and `model::join` also test the "checked"
values of the note directly (the operations of E18, E19 and E28 to E30a, the distances of
E25, the repairs of E4, E10, E11 and E13), so a failure in a flow test points at the layer.

## Changes this row makes to other files

| File | Change |
|---|---|
| `docs/design/core-api.md` | Applies the ten changes document-model.md asks for (still pending); adds the warning codes; `VaultConfig::from_sqlite`; adds `similar`, `sha2` and `unicode-segmentation` to the crate table |
| `docs/design/storage.md` | Applies the four changes document-model.md asks for (the `Write` "Anything else" row is still the old one); `SCHEMA_VERSION` 2 and the migration list; the `StateStore` fault tool |
| `docs/design/worker-protocol.md` | The dispatcher wiring moves to P1-05a (see above) |
| `docs/design/document-model.md` | A "Changes made by P1-02b" section for anything the code shows differently |
| `crates/core/src/api/error.rs`, `apps/web/src/core/protocol.gen.ts` | New `ErrorCode`s, regenerated TypeScript |
| `crates/core/src/storage/sqlite/` | Migration list; `StateStore::crash_after(n)` and `clear_faults()` under `test-util` |
| `crates/core/Cargo.toml`, `Cargo.lock` | The five crates above |
| `apps/web/package.json`, lockfile | `yjs` 13.6.33 as a dev dependency (P1-05a moves it to dependencies) |
| Issue #21 | Body's "Done when" brought to the plan's text |

New error codes, all in `Warning`s except `notEditable`:

| Code | Kind | When |
|---|---|---|
| `collisionRenamed` | `conflict` | A clash repair renamed an entry |
| `conflictCopy` | `conflict` | A join or a failed scratch merge wrote a conflict copy; one per join, listing every copy |
| `resurrected` | `conflict` | An edit brought a deleted note back |
| `massDeleteHeld` | `conflict` | A scan would have trashed too many files |
| `notEditable` | `denied` | A note held as bytes; also the error of `read_text` and of a write to it |

`syncPending` (kind `busy`) is not added: `Error::Busy` has no code today, and only an
attached vault's first download (P4-12, E6a) needs it.

## Left for later rows

| What | Row |
|---|---|
| Sync transport, outbox, first download, `syncPending` (E6a), the real step-4 fetch, VaultId wording | P4-02, P4-08, P4-12 |
| Attachment bytes between devices (`BlobSource`) | P4-09 |
| Index rows in the colocated write (the call site is there, a no-op) | P1-04a |
| Link rewrites, `rw` written, the journal, L3, `update_links: true` (E7a, E36 to E39) | P1-08a |
| `DocSession`, `open_doc`, `Reset` delivery, lineage check, echo suppression, dispatcher wiring (E40, E41) | P1-05a |
| Watching with 300 ms coalescing, moves matched by identity or content, folder-move detection, the mass-delete guard's tests, device-local substitute names (E14 to E16) | P2-04 |
| Batched tail commits, step 3 folded lazily, kill tests in the browser | P1-15a |
| Lazy documents (the note allows skipping them), document cache eviction, state-vector growth | P1-16b |
| A public restore method | Whichever row adds the trash view (P1-08b) |

## Risks

1. **Size.** About 40 examples, most with two devices, plus files following the view.
   The harness and the pure layer come first, so each flow lands on tested parts. If the
   diff grows past what one review can hold, the natural split is the join and
   attachments (E27 to E35) into a second pull request; that would change the plan row,
   so it is the advisor's or the owner's call, not this session's.
2. **Files following the view** is new logic with many edges (swaps, nested folder moves,
   case-only renames on insensitive storage, trash clashes, a target held by an untracked
   file). The order (folders shallowest first, then files, temporary names for chains)
   and the op log bound it; P1-02c's random runs will press on it.
3. **Crash simulation across two stores.** `crash_after` stops only file calls; without
   the new state fault tool E25 (a), (c), (d) and E19a cannot be reached. The tool is
   small, test-only, and follows `MemoryStorage`'s semantics.
4. **Determinism.** Every device must compute the same repairs: ids compared as canonical
   strings, losers in `(rev, id)` order, free names by key on every device, repair `rev`
   from the shared `max_rev`. The concurrent-write winner is always read, never predicted.
   `similar` must never get a deadline.
5. **The model lock across awaits** serializes the vault: an outside merge waits for a
   slow write. Correct first; P1-16b measures.
6. **Spec tensions found while planning**, listed under Questions: the collision rule,
   `VaultId` on join, the colocated path for renames, and the scan's handling of vanished
   files.
7. **Number encoding in registers.** `rev`, `base`, sizes and genesis ids are `f64` in
   `Any`; all stay below 2^53, and a decoded value that is not a whole number below
   2^53 makes the entry undecodable rather than rounded.

## Questions for the advisor

Each has the choice this plan makes and the alternative.

1. **Rename, delete and folder methods.** core-api.md leaves `rename` to P1-08a and
   `delete` to P1-08b, but E2, E3, E6, E8 to E12 test exactly these operations. This plan
   wires them in `Vault` now, with `update_links: true` refused until P1-08a. The
   alternative is to keep the public methods stubbed and test through `pub(crate)` model
   operations only.
2. **Dispatcher.** Not wired here (no `openVault` yet); P1-05a wires it. Alternative: wire
   `openVault` for `StorageSpec::Memory` plus this row's read and write requests now.
3. **Collisions by key.** storage.md (decision 8, owner question 1) refuses a create or
   rename onto a key held by a sibling on every backend (`invalid`/`nameCollision`);
   document-model.md (Case rule 2) refuses only on storage that ignores case and warns
   elsewhere. This plan follows storage.md: an exact clash is `alreadyExists`, a key-only
   clash `invalid`/`nameCollision`, everywhere. E13's imports are unaffected.
4. **Vanished files in the scan.** This plan writes them as `trashed` behind the
   mass-delete guard, and leaves identity and content matching to P2-04. Alternative:
   leave all of "Changes to paths made outside the app" to P2-04 and write the file back
   from the document meanwhile, which never loses data but undoes a user's delete.
5. **Colocated path.** Only note and attachment writes use `write_in`; renames and
   removals use the op log even on the web, so one tested path serves every backend.
   Alternative: add `rename_in` and friends to `SqliteStorage`.
6. **Warning codes and kinds** as in the table above.
7. **Conflict-copy dates** use the UTC date of `Env::now`; the core has no time zone.
   A local date would need a host-provided offset in `Env`.
8. **`VaultId` on join.** document-model.md says the joiner's local `VaultId` is replaced
   by the shared one; core-api.md keeps `VaultId` local and permanent and gives the
   account side its own id (P4-01). This plan leaves `VaultId` alone and asks P4-02 to fix
   the note's wording.
