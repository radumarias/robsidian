# Document model: implementation plan

Row: P1-02b ([#21](https://github.com/radumarias/robsidian/issues/21)). Status: revised
after the advisor's review of the plan; implemented on this branch.

This plan turns [document-model.md](document-model.md) (P1-02a) into code in
`robsidian-core`, on top of the storage trait, `StateStore` and `SqliteVault` of
[storage.md](storage.md) (P1-01b) and the API of [core-api.md](core-api.md). It names the
modules and types, how the documents are stored, how the op log is used, the test for
each example the note assigns to P1-02b, what is left for later rows, and the risks.

> **Done when** (docs/plan/tasks-v1.md, narrowed by the split below): A unit test for each
> example the note assigns to P1-02b passes (E1 to E13, E17's merged half, E18 to E26,
> E26a).

## The split (proposed; the owner confirms)

The advisor recommended splitting the row, and the coordinator adopted it, pending the
owner's confirmation in the pull request:

- **P1-02b (this row)**: the pure model layer with the view and its repairs; vault
  operations (`rename`, `delete` and the folder methods wired in `Vault` now,
  `update_links: true` still `unsupported`, restore crate-internal); the scan and import;
  attachments as entries with `blob`; outside changes; writing files; the op log and the
  crash tests; a minimal replica seam and the two-device harness; the genesis vectors in
  Rust and in `yjs`; `first_text` written on every path; every version-2 table, including
  `dm_join` and `dm_alias`. Examples E1 to E13, E17 (the merged half), E18 to E26, E26a.
- **P1-02d (new row)**: the join (`plan_join`, `apply_join`), aliases, attachment conflict
  copies and attachment merges. Examples E27 to E33, E17's alias half, E34, E35, and the
  advisor's point 12 (attachment conflict copies). Opus, xhigh, advise; needs P1-02b;
  milestone Phase 4, since nothing in Phase 1 waits on it.
- P1-08a narrows to link rewriting: rename and move semantics are in P1-02b.

Issue #21 still carries the old text ("each case in the note"); the pull request updates
the issue body to the narrowed text and asks the owner to create the P1-02d issue.

## Decisions in one list

1. Two layers. `crate::model` is pure: genesis, the diff, the merge by hunks, the
   envelope, registers, and the view with its repairs. It does no I/O and
   takes randomness only from `&dyn Env`. `crate::vault` holds the state, the storage
   calls, the op log, the events and the flows.
2. One `async_lock::Mutex<Model>` per vault serializes every change. Only entry points
   take it; everything below takes `&mut Model`. Nothing is awaited under it except
   `StateStore` and `Storage` calls; a `yrs` transaction is never held across an await.
   See the review points 1 and 2.
3. A document change is applied in memory, its update taken with
   `TransactionMut::encode_update_v1` (or, for a received update, the received bytes),
   committed to state through one function, `persist::append_update(tx, commit)`, and only
   then given to listeners (sessions later, the sync outbox later). A failed commit
   reloads that document from state (decision 16 of the note) and tells its listeners
   with a reload signal.
4. Each document is stored as a base plus a tail in one generic pair of tables, for the
   vault document and every note document alike. The note's merge base is the stored
   base; the vault document's base is only a compaction point.
5. The state schema moves to `user_version` 2: one migration adds every document-model
   table (including `dm_join` and `dm_alias`, which P1-02d fills) and `op_log` to the
   database P1-01b created.
6. Note writes use the colocated transaction (`SqliteStorage::write_in`) when the config
   came from `VaultConfig::from_sqlite`; every other file change (rename, remove, folder,
   trash) goes through the op log on every backend.
7. The view is a pure function of a plain Rust snapshot of the vault document plus a few
   local facts (case mode, which note documents are held, which deleted notes have edits
   past `gone`). It returns paths and the repairs to the fixed point. Files follow the view
   at once; the repairs are written back after the 0 to 2 s jitter.
8. Two devices in a test are two `Vault`s on their own `ManualEnv`, `MemoryStorage` and
   `StateStore`, joined by an exchange helper that calls the internal replica seam P4-08
   will build on. The seam is provisional: P4-08 may reshape it. The harness lives in
   `vault::testkit` under `test-util` so P1-02c reuses it.
9. In-app edits in tests go through the seam P1-05a's `DocSession::apply_update` will
   call: an editor-side scratch `Doc` per (device, note) makes the edit and sends the diff
   as a v1 update.
10. Crash tests use one `CrashPoint` shared by `MemoryStorage` and a new `StateStore`
    fault tool, so a crash after `n` changing calls counts calls to both stores; a restart
    sets the old vault's kill flag (its queued tasks never run again), then opens a new
    `Vault` on `files.reopen()` and the reopened `StateStore`.

## The advisor's points, as built

Must:

1. **Cancellation.** Every mutating flow (the public methods, `read_text` when it merges an
   outside change, the flush, the repair task, `apply_remote`) runs as one task spawned
   with `Env::spawn`; the caller awaits a oneshot for its result. A caller dropped
   mid-flow does not stop the flow, so no half-written step is left. Test:
   `cancel_dropped_caller_finishes_the_flow`.
2. **Lock discipline.** The lock is taken only at entry points and the functions below
   take `&mut Model`. Under it only `StateStore` and `Storage` calls are awaited. Events go
   out with `try_send` to unbounded channels. The scan releases the lock between batches
   and yields. `RemoteFetch` is never awaited under the lock: the flow drops the lock,
   fetches, takes it again and restarts the outside-change steps from step 1.
3. **Open** runs the whole "after every vault-document change" step once, after recovery
   and before the scan, so repairs, twin merges and files following the view are settled
   for what was stored.
4. **Scan decisions** are confirmed with a fresh `stat` under the lock, and skipped for a
   path with an op-log row in flight. `NotFound` on a file listed as untracked is not an
   error (it was removed in between).
5. **`first_text`** is written on every path that leaves the genesis: whatever the origin
   (local edit, outside change, `write_file`, a received update, a twin merge, recovery),
   the commit records whether the document was at its genesis before the change and is not
   after, and `append_update` writes the first text in the same transaction. One test per
   path.
6. **Flush retry loop.** A `Conflict` merges the outside change and retries. If the file
   has turned non-UTF-8, the flush for that note is suspended (no retry, no write) until
   the file changes again. The conflict-copy path of the scratch merge updates the disk
   record in the same transaction as the copy, and follows E31's rule: a copy with the
   same bytes already at the copy's name is not made twice. Tests for both.
7. **`dm_file.path` is nullable**: `NULL` when the entry has no file at a vault path (in
   `.trash/` through `trash_path`, or vanished and held by the mass-delete guard). When a
   twin loser's disk record goes to the keeper, the loser's row is deleted first.
8. **Origins.** An internal `Source` enum separates what was received (`Received`) from
   what was made here (`Local`, `Disk`, `Repair`, `Import`, `Recovery`); the public
   `Origin` is derived from it. Every document commit goes through
   `persist::append_update(tx, &Commit)` inside the state transaction.
9. **Temporary move names** use the prefix `.robsidian-move-`, outside the backends'
   `.rbs-` namespace; storage.md gains a line that backends never touch it.

Should:

10. **A target held by an untracked file.** With `external_writers`, the target is
    stat'ed before the commit; file writes always use `CreateNew` or `overwrite: false`
    for new paths; on `AlreadyExists` the file there is imported, the repair runs, and the
    step is retried. All file I/O goes by `dm_file.path`, never by the view's path. A move
    that fails stays a difference to retry and sends a `Warning`. Test:
    `move_onto_an_untracked_file_imports_it`.
11. **Crash sweeps.** For each of flush, outside merge, rename, trash, folder rename, the
    temporary-name swap and the twin merge: loop `n` from 0 with `crash_after(n)` on the
    shared crash point, restart, settle, and compare with the run that did not crash;
    every marker once.
12. Attachment conflict copies: moved to P1-02d with the copies themselves.
13. A twin keeper that takes the loser's disk record takes its base too. A resurrected or
    restored note whose file sits in `.trash/` with the recorded hash moves it back, then
    flushes, so CRLF and BOM are kept. `delete` in trash mode flushes a dirty note first.
14. **Replica seam.** `apply_remote(Vec<SyncItem>)` is one state transaction and one
    after-change pass per call. Received updates are stored as received, so pending
    structs survive (`encode_state_as_update_v1` in `yrs` 0.28.2 also includes pending
    structs, checked in its source and by a test). A delete of an entry whose document is
    not stored fails with a retryable `busy`. `replica_state` and `export` read stored
    updates. Test: `out_of_order_note_updates_survive_a_restart`.
15. Further tests: E5 on A (A writes no file for `f:db` while waiting) and a late edit to
    the loser carried into the keeper; a merge by hunks that succeeds on one device and
    Known limit 7; a note whose file turns non-UTF-8; the mass-delete guard; E21 (b)'s
    appended `d\r\n` half; the migration against a real version-1 database image.
16. Import writes `genesis_update(text)` straight to `dm_doc` and keeps no `Doc`; note
    documents load on first use. `dm_doc` and `dm_tail` are ordinary rowid tables.
17. The listener seam carries a reload signal (`Reset` with the same lineage) after a
    failed commit.

Nits: 18, the migration list is passed into `db::init` (no layering inversion), and each
migration and its `user_version` bump are one transaction; `first_text` is a `BLOB`. 19,
compaction is skipped while a candidate exists. 20, the scan reports a tracked folder that
is gone; an import that overflows a subscriber's queue sends `Lagged`; the `conflictCopy`
payload shape is written down in core-api.md; `at_genesis` is decided by the state vector
and the text's length.

Answers: (Q4) vanished files are trashed behind the guard only with the guard tested
here, a fresh `stat`, a dirty note never trashed (its file is written again), the held
state being "entry live, no file", re-evaluated at the next scan. (Q6) the kinds are
accepted; the UI keys on the code. (Q7) UTC. (Q8) `VaultId` is never replaced.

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
| `model/snapshot.rs` | `Snapshot { files: BTreeMap<FileId, FileRec>, folders: BTreeMap<FolderId, FolderRec> }`, plain Rust. `FileRec { kind, name, parent, state, genesis, blob }`, `FolderRec { name, parent, state }`. An entry whose registers do not decode is left out and reported once as a `Warning` (`corrupt`/`pathMap`). An absent `state` is not that: it reads as `live` (document-model.md, "Absent registers", P1-02k), and an absent `name` or `parent` reads as the register this device read last (P1-02p) |
| `model/view.rs` | `CaseMode { Exact, Key }` (from `StorageCaps`: `Key` unless both `case_sensitive` and `normalization_sensitive`), `LocalFacts { case, held: BTreeSet<FileId>, past_gone: BTreeSet<FileId> }`, `View { files: BTreeMap<FileId, VaultPath>, folders: BTreeMap<FolderId, VaultPath>, by_path, merged_into }`, `compute(&Snapshot, &LocalFacts) -> (View, Vec<Repair>)`, `Repair { Rename, Reparent, Merge, MergeNotes { loser, keeper }, Resurrect }`, `free_name(stem, ext, siblings) -> String` |
| `model/join.rs` | P1-02d: `plan_join(&Provisional, &Shared, CaseMode, &dyn Env) -> Result<JoinPlan>` ([Attaching (P1-02d)](#attaching-p1-02d)). P1-02b keeps only `conflict_name(path, date)` in `model/view.rs` |
| `model/date.rs` | `utc_date(Timestamp) -> (i32, u8, u8)` (days-from-civil, no new crate) for `(conflict YYYY-MM-DD)` |

### `crate::vault`

| File | Holds |
|---|---|
| `vault/mod.rs` | `Vault` and `VaultConfig` (adds `from_sqlite`), the public methods wired below |
| `vault/model.rs` | `Model { vault: VaultState, notes: HashMap<FileId, NoteState>` (a cache, loaded on first use), `stored: BTreeSet<FileId>` (notes with a `dm_doc` row), `files: HashMap<FileId, DiskRecord>, folders: HashMap<FolderId, VaultPath>, attached: bool, read_only: bool }`. `VaultState { doc, snapshot, view, max_rev }`. `NoteState { doc, lineage, base: Vec<u8>, tail_last: i64, dirty: bool }`. `DiskRecord { path: Option<VaultPath>, stat: FileStat, hash, envelope: Option<Envelope>, trash_path: Option<VaultPath>, suspended: bool }` |
| `vault/persist.rs` | The migration SQL and every read and write of the `dm_` tables and `op_log`, as functions over `&Transaction` / `&Connection` that run inside `StateStore::write` / `read` closures |
| `vault/oplog.rs` | `FileOp` (storage.md's five operations), `begin(tx, op) -> seq`, `finish(tx, seq)`, `recover(model, files)` with the tables below |
| `vault/open.rs` | `Vault::open`: load, recovery, then the scan as a spawned task; `ready` waits for it |
| `vault/scan.rs` | Import of new files, outside changes to known files, files gone from storage |
| `vault/outside.rs` | The note's steps 1 to 7 for one changed note file, and for `write_file` onto a note |
| `vault/flush.rs` | The debounce task and "Writing the file" |
| `vault/ops.rs` | Local vault-document operations: create, rename, move, delete, restore, folder create, rename and delete, attachment change |
| `vault/after.rs` | What follows every vault-document change, local or remote: snapshot, view, events, files following the view, scheduling repairs, twin merges, resurrection |
| `vault/files.rs` | Files following the view: moves in target order with a hidden temporary name for cycles, folder creation and removal, `.trash/` moves |
| `vault/replica.rs` | The provisional seam P4-08 builds on: `replica_state()`, `export_since(&ReplicaState) -> Vec<SyncItem>`, `apply_remote(Vec<SyncItem>)`, `attach_as_creator()`; `SyncItem { Vault(Vec<u8>), Note(FileId, Vec<u8>) }`. Hook `RemoteFetch` (step 4). `BlobSource` is P4-09's |
| `vault/join.rs`, `vault/attachments.rs` | P1-02d ([Attaching (P1-02d)](#attaching-p1-02d)): `provisional()`, `join_rows`, `attach_as_joiner`; E34's `copies`. P1-02b has `attach_as_creator` in `vault/replica.rs`, which the harness needs |
| `vault/events.rs` | The view diff to `Entry*`, `Folder*`, `FileIdReplaced` events; `FileChanged`; `Warning`s; emitted after the commit and before the method returns |
| `vault/testkit.rs` | `cfg(any(test, feature = "test-util"))`: `Device`, `Backend { Memory, Colocated }`, `exchange`, `exchange_vault_only`, `settle`, `assert_converged`, the editor-side scratch docs |
| `vault/tests/*.rs` | The example tests below |

Seams other rows call, all `pub(crate)` until their row needs more:

| Seam | For |
|---|---|
| `Vault::apply_local_update(id, update, origin)` and the post-commit listener list per note | P1-05a's `DocSession` (sessions, `Reset`, lineage check) |
| `Vault::replica_state`, `export_since`, `apply_remote`, `attach_as_creator`, `RemoteFetch` (provisional) | P4-08, P1-02d |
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
- Background tasks (the debounce flush, the repair task, the scan at open) hold a
  `Weak<VaultInner>`, so a dropped vault stops them and a test restart starts clean.
  `close` sets `Closing` first, and each task stops at its next step once the vault is
  closing (the scan between batches).
- Memory is never ahead of private state once a flow is done. `Model.track` counts the
  changes made to each document in memory and not committed, and holds the op-log rows
  begun and not ended. `heal` runs when a flow takes the lock and wherever a flow goes on
  past an error it only warns about (before an outside change is merged, a note written,
  the files made to follow the view, each scan batch): a document left changed is loaded
  again from state, and a row left open is recovered as at open. A vault document that
  cannot be loaded again, or a row that cannot be recovered, turns the vault read-only
  with a warning; the next open recovers the row. A commit on top of a change that was
  never committed is refused (`internal`/`bug`) and the documents loaded again: stored,
  it would leave a gap in the clock that hides every later change after a restart.

## Persistence

One migration, `user_version` 1 to 2. `db::init` takes the ordered list of migrations as
an argument from `StateStore`'s caller side (`vault::persist::MIGRATIONS`), so the storage
layer does not depend on the vault layer; each migration and its `user_version` bump run
in one transaction. `SCHEMA_VERSION` becomes 2; a fresh database runs the `fs_` schema and
then every migration. P1-04a adds version 3 the same way.

```sql
-- Base plus tail, for the vault document (doc = 'vault') and each note (doc = FileId).
CREATE TABLE dm_doc (
  doc        TEXT PRIMARY KEY,
  lineage    TEXT,               -- notes only
  base       BLOB NOT NULL,      -- one update v1; for a note, its merge base
  candidate  BLOB,               -- a note's state when a pending write was encoded
  cand_upto  INTEGER,            -- the last tail seq the candidate covers
  first_text BLOB                -- provisional vault: written with the first change past genesis
);
CREATE TABLE dm_tail (
  seq    INTEGER PRIMARY KEY AUTOINCREMENT,  -- one counter for all documents; compaction
                                             -- keeps the last seq of what it merged
  doc    TEXT NOT NULL,
  data   BLOB NOT NULL           -- one update v1: encode_update_v1, or the received bytes
);
CREATE INDEX dm_tail_doc ON dm_tail (doc, seq);

-- This device's file for each entry: the disk record and the local path.
CREATE TABLE dm_file (
  file_id    TEXT PRIMARY KEY,
  path       TEXT UNIQUE,        -- NULL: no file at a vault path (in .trash/, or vanished and held)
  size       INTEGER NOT NULL,
  modified   INTEGER NOT NULL,
  version    BLOB,
  identity   BLOB,
  hash       BLOB NOT NULL,      -- SHA-256 of the bytes
  envelope   BLOB,               -- notes held as text
  trash_path TEXT,               -- where this device put it in .trash/
  flags      INTEGER NOT NULL DEFAULT 0   -- 1: flush suspended (file not UTF-8)
);
CREATE TABLE dm_folder (folder_id TEXT PRIMARY KEY, path TEXT NOT NULL);
CREATE TABLE dm_alias  (old TEXT PRIMARY KEY, new TEXT NOT NULL);   -- P1-02d fills it
CREATE TABLE dm_meta   (key TEXT PRIMARY KEY, value);               -- attached: 0 or 1

-- storage.md's op log. One row per file change in flight.
CREATE TABLE op_log (
  seq      INTEGER PRIMARY KEY AUTOINCREMENT,
  op       INTEGER NOT NULL,     -- 1 Write, 2 Rename, 3 Remove, 4 RenameDir (5 RemoveDir reserved)
  file_id  TEXT,
  path     TEXT NOT NULL,
  to_path  TEXT,
  old_hash BLOB,
  new_hash BLOB,
  files    BLOB                  -- RemoveDir: (FileId, path, hash) triples
);

-- Planned for a join applied in steps; P1-02d applies a join in one transaction instead
-- and keeps here (kind 1) the conflict copies it made, until they are acknowledged, so
-- that their warning is sent again at open (Attaching (P1-02d)).
CREATE TABLE dm_join (
  seq   INTEGER PRIMARY KEY,
  kind  INTEGER NOT NULL,
  file_id TEXT, path TEXT, data BLOB,
  done  INTEGER NOT NULL DEFAULT 0
);
```

| What the note keeps | Where |
|---|---|
| Vault document: base and tail | `dm_doc('vault')`, `dm_tail` |
| Per note: lineage, merge base, tail, candidate, first text | `dm_doc(FileId)`, `dm_tail` |
| Per file: local path, stat, version, identity, SHA-256, envelope, flush suspended | `dm_file` |
| Local folder paths | `dm_folder` |
| Local aliases (P1-02d) | `dm_alias` |
| Join progress (P1-02d) | `dm_join` |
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
4. In a provisional vault, the transaction that commits a change taking a note document
   away from its genesis also writes `first_text`, whatever the change's source (point
   5). Attaching clears the column.
6. Compaction is skipped while a candidate exists.
5. A client id is never stored.

## Flows

### Open

1. Load `dm_meta`, the vault document (base plus tail), `dm_file`, `dm_folder`,
   `dm_alias`. A vault document that fails to load is `corrupt`/`pathMap`.
2. Op-log recovery, below, before anything else touches files.
3. The whole after-change step, once (point 3).
4. Spawn the scan; the state is `Scanning` until it ends, then `Ready`. (Resuming a join
   is P1-02d's.)

The scan lists storage recursively. Paths with a dot segment are skipped (they get no
id), except that `.trash/` is where this device's trashed files go.

| Found | Action |
|---|---|
| A tracked file, same stat | Not dirty: nothing. Dirty: flush |
| A tracked file, other stat | Outside change (steps 1 to 7) |
| An untracked file | New entry in a vault transaction shared by a batch of a few hundred files (one `rev` per batch, `base` 0, `by: user`), origin `Disk`; a note gets its genesis and document, an attachment or a non-UTF-8 note a `blob` |
| An untracked folder | Folder entry |
| A tracked file that is gone | Confirmed with a fresh `stat`. A dirty note's file is written again. Otherwise written as `trashed` (rule 3 of the note's outside-path section), unless the guard holds: the scan would trash more than 50 files and more than 20% of the tracked ones, or every tracked file of more than 3, or anything at all when the whole listing is empty. Then the entries stay live with `dm_file.path` NULL, a `Warning` (`massDeleteHeld`) is sent, and the next scan decides again |
| A tracked folder that is gone | Reported in the scan's result; its entries follow from the files |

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
   covered tail rows deleted, op-log row and candidate removed). On any storage error:
   drop the row and the candidate in one commit (the write did not happen); on
   `Conflict`, merge the outside change and start again. A new file whose path a file
   the core does not track holds gets no row: the flush imports that file first.
4. The retry loop (point 6): if the outside change finds bytes that are not UTF-8, the
   flush for that note is suspended (`dm_file.flags`) and nothing is written until the
   file changes again; the note is then read-only like E22 (a).

Step 3 is committed eagerly in this row, which makes the crash points of E25 exact;
P1-15a may fold it into the next transaction, as storage.md allows. When step 3's commit
fails after the file was written, the row stays open in memory and `heal` recovers it
before the note is merged or written again, so the core's own write is never merged as
an outside change.

The debounced flush waits twice as long after each failed try, up to 60 s, and warns once
per note until a flush of it succeeds. A read-only vault does not flush; the edits stay in
state.

### An outside change (steps 1 to 7)

As the note states, with these choices:

- Step 4 calls `RemoteFetch::fetch(file_id)` only when the vault is attached and a fetch
  hook is installed, with the lock released (point 2); the fetched updates are applied as
  received, then the steps start again from step 1. No hook is installed outside tests in
  this row; the E26a tests install one that returns the other device's updates.
- The scratch merge checks that the base's text, encoded with the disk record's envelope,
  has the disk record's hash. If not, or the base cannot be read, the file's text is
  written as a conflict copy `stem (conflict YYYY-MM-DD).md` (UTC date) next to the note
  with a `Warning` (`conflictCopy`), the disk record takes the file's new stat and hash in
  the same transaction, and the document is left alone, so the next flush writes it over
  the file. A copy name already holding the same bytes is reused, not made again.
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
   note that is not a member of a twin group, whether its state vector is past `gone`,
   ignoring clock ranges listed in the name and parent registers' `rw` for it and, for a
   group's keeper, for every member of its group).
2. `view::compute` to the fixed point: merged folders through `into`, twin groups of
   files through their marks (P1-02e), cycles broken at the greatest `(rev, id)`, visible
   folders, visible files, clashes (exact or by key per `CaseMode`), keeper (folder
   first, then smallest `(rev, id)`), merge when eligible, else the first name free by
   key. Repairs carry `rev = max_rev + 1` and `base` = the register's current `rev`.
3. Diff the old view against the new one and emit events with the change's origin
   (`Sync` for remote updates and repairs).
4. Files follow the view (below).
5. Note twins whose two documents are both held: apply `encode_diff_v1` of the loser
   against the keeper's state vector to the keeper's document (origin `"sync"`, committed
   as a tail row of the keeper) and, for a merge nobody has written yet, write the mark
   `merged:<keeper>` in the same commit (only when the vault can write; else nothing is
   merged). Carry the loser's disk record over to the keeper when the keeper has none (the
   file is at the keeper's path already), send `FileIdReplaced`. The keeper is dirty and
   gets written. Text follows written marks only: every member of a written twin group
   whose document is here has its diff applied to that group's keeper again (it carries
   deletes, which add nothing to a state vector). Steps 2 to 5 run up to 4 times when
   following the view imported a file in the way, or when a member's text changed a
   keeper that is trashed or deleted, so that an edit past its `gone` brings it back in
   this step. (P1-02e; before it, the mark was `state ["merged", keeper]` and
   `Tracking::merged` carried once more a mark a delete overwrote.)
6. Attachments: conflict copies are P1-02d's ([E34](#attachment-conflict-copies-e34-vaultattachmentsrs)):
   before files follow the view, an attachment whose disk record's hash is neither the
   register's nor in its `seen` becomes a copy. Before P1-02d, a register whose hash
   differs from the disk record kept the local file as it was.
7. If repairs remain to be written, arm the repair task: sleep a random 0 to 2,000 ms from
   `Env`, take the lock, compute again, write what is still needed with `try_update` in
   one transaction (origin `"sync"`): folder and attachment merges, `["live"]` for
   resurrections and the folder and file renames. A note merge is never the task's (step
   5 writes it with its text).

A remote note update for a merged loser is carried into the keeper the same way. A remote note update for an id with no entry yet is stored
(new lineage) and shows when its entry arrives.

### Files following the view

Desired paths come from the view, current paths from `dm_file` and `dm_folder`.

1. Folders in target order, shallowest first: create missing ones
   (`create_dir_all`); move one whose local path differs (`RenameDir` through the op log),
   then update the current paths of everything under it in memory. A folder whose target
   lies under its own current path (two devices broke one cycle differently) first moves
   to a `.robsidian-move-<16 hex>` name in its parent. Passes repeat while they make
   progress, up to twice the number of folders.
2. Files: move each whose local path differs (`Rename`). When the target is held by a
   tracked file that moves too, the chain is broken by moving one file to a hidden
   `.robsidian-move-<16 hex>` name in the same folder first; the op log covers a crash.
   Moves use `overwrite: false`; a target held by an untracked file is point 10.
3. Entries that left the view: a trashed note's file moves to `.trash/<name>` (` N` on a
   clash) and its `trash_path` is recorded; a deleted one is removed. Before either, the
   file's hash must match the disk record; if not, the outside change is merged first.
4. Entries with a held document and no local file are written from the document (no
   BOM, `\n`). Entries without a held document get no file yet.
5. A merge loser waiting for the keeper's document keeps its own file, and the keeper
   gets no file (E5); when the keeper's path changes, the loser's file moves there (it
   stands for the keeper on disk). A dirty note with no file waits while another entry's
   file holds its path, so the flush rests.
6. Folders that left the view are removed when empty, never with anything untracked in
   them.

### Attaching

P1-02b has only `attach_as_creator` (sets `attached`, clears every `first_text`), which the
two-device harness uses: A attaches as creator, and B starts empty, attaches, and receives
A's state through `apply_remote`. The joiner's plan and its application are P1-02d's
([Attaching (P1-02d)](#attaching-p1-02d)). `VaultId` is never replaced (Q8).

## The op log

| Operation | Written by |
|---|---|
| `Write` | Note and attachment writes off the colocated path |
| `Rename` | File moves: rename, view changes, temporary names, `.trash/` moves |
| `Remove` | Permanent deletes |
| `RenameDir` | Folder renames and moves |
| `RemoveDir` | Not written: `delete_folder` deletes each entry as a single delete (`Rename` into `.trash/` or `Remove`), then removes each folder left empty, so an untracked file keeps its folder. The code 5 and the `files` column are reserved |

Recovery follows storage.md's tables, with P1-02a's row for a `Write` whose file matches
neither hash: of the old base and the candidate, the one whose text has the smaller
`grapheme_distance` to the file's text (a tie to the candidate) is the base, the file is
merged against it as an outside change, and the result is written as a new op. A `Rename`
whose target is a `.robsidian-move-` name is finished to its final path from the view.
A `RenameDir` by case only on storage that ignores case is done again, not taken as half
done.

A write of bytes (an attachment, or a note held as bytes) goes through the op log with
its entry change. A new file's entry commits with the `Write` row; the folder records
and the disk record commit with the row's end. An overwrite's new `blob` (or E22 (b)'s
trash plus create) commits with the row's end, once the file holds the bytes. A write
that fails deletes the new entry (and its new folders) again. Recovery of such a row:
a file with the new bytes is recorded (a new file) or taken as an outside change of the
old bytes, which brings the new `blob` (an overwrite); a new file that is not there, or
that another file stands in for, leaves an entry with no bytes anywhere, which is deleted.

## Tests

Each example the note tags `[P1-02b]` has a test with its number in its name. Multi-device
tests start from A and B with the same exchanged state, both attached, unless the example
says otherwise, and end with `assert_converged`: the same view and texts on both (I1), no
two visible siblings with one key (I5), every id returned resolves (I6), no `\r` in any
note (I7). I2 and I3 are the expected texts, and a marker counted once where the example
inserts text.

Two backends: `Memory` (`MemoryStorage` and `StateStore::memory`, op-log path) and
`Colocated` (`SqliteVault::memory` through `from_sqlite`). The tests whose writes differ
between the two paths run on both: E1, E4, E5, E18, E19, E21 (a), E23 and E26;
`first_text_on_write_file` runs on `Colocated`. The rest, and every crash test, run on
`Memory`.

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
| E17 | `e17_old_id_reads_the_keeper` | `read_text`, `entry` on `f:db` answer for `f:da` (the alias half is P1-02d's) |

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

### The advisor's further tests

| Point | Test |
|---|---|
| 1 | `cancel_dropped_caller_finishes_the_flow` |
| 5 | `first_text_on_local_edit`, `first_text_on_outside_change`, `first_text_on_write_file`, `first_text_on_received_update`, `first_text_on_twin_merge`, `first_text_on_recovery` |
| 6 | `flush_suspended_when_file_turns_non_utf8`, `conflict_copy_updates_disk_record_once` |
| 10 | `move_onto_an_untracked_file_imports_it` |
| 11 | `crash_sweep_flush`, `crash_sweep_outside_merge`, `crash_sweep_rename`, `crash_sweep_trash`, `crash_sweep_folder_rename`, `crash_sweep_swap`, `crash_sweep_twin_merge` |
| 13 | `restore_moves_the_trashed_file_back`, `delete_flushes_a_dirty_note_first` |
| 14 | `out_of_order_note_updates_survive_a_restart`, `delete_without_the_document_is_retryable` |
| 15 | `e05_a_side_writes_no_file_while_waiting`, `e05_late_loser_edit_reaches_the_keeper`, `merge_by_hunks_on_one_device`, `known_limit_7`, `note_turns_non_utf8`, `mass_delete_guard_holds`, `e21b_appended_crlf_line`, `migration_from_a_version_1_image` |
| 17 | `failed_commit_sends_a_reload` |
| 19 (and persistence rule 3) | `tail_compacts_past_500_rows` |
| 20 | `import_overflow_sends_lagged` |

The diff review's tests are in `vault/tests/review.rs` (listed under "Diff review" below).

### The genesis vector

| Test | Checks |
|---|---|
| `model::genesis::tests::golden_update_plan` | `genesis_id("# Plan\n- one\n") == 1921648015257371` and the 37-byte update equals the note's hex |
| `model::genesis::tests::same_text_same_update` | Two devices' genesis updates are byte-identical and merge into one text |
| `apps/web/src/core/genesis.test.ts` (vitest, `yjs` 13.6.33 as a dev dependency) | `yjs` reads the text, its state vector holds the 53-bit id exactly, a deletion of genesis characters puts the id in the delete set and syncs to a second replica, `Y.UndoManager` undoes over it with a 53-bit session client, and `yjs` encodes the document to the same bytes |

Both read one fixture, `crates/core/tests/fixtures/genesis-v1.json` (`text`, `genesisId`,
`update` hex), so they cannot drift apart.

### Pure tests

`model::text`, `model::envelope` and `model::view` also test the "checked" values of the
note directly (the operations of E18 and E19, the distances of E25, the repairs of E4,
E10, E11 and E13), so a failure in a flow test points at the layer.

## Changes this row makes to other files

| File | Change |
|---|---|
| `docs/design/core-api.md` | Applies the ten changes document-model.md asks for (still pending); adds the warning codes; `VaultConfig::from_sqlite`; adds `similar`, `sha2` and `unicode-segmentation` to the crate table |
| `docs/design/storage.md` | Applies the four changes document-model.md asks for (the `Write` "Anything else" row is still the old one); `SCHEMA_VERSION` 2 and the migration list; the shared crash point and the `StateStore` fault tool; backends never touch `.robsidian-move-` names |
| `docs/design/worker-protocol.md` | The dispatcher is wired by a separate row (see above) |
| `docs/design/document-model.md` | Case rule 2 and the Operations paragraph follow storage.md's collision rule; `VaultId` is never replaced on join; conflict copies carry the UTC date; E27 to E35 and E17's alias half retagged P1-02d; a "Changes made by P1-02b" section |
| `docs/plan/tasks-v1.md` | P1-02b's "Done when" narrowed, the P1-02d row added, P1-08a narrowed to link rewriting |
| `crates/core/src/api/error.rs`, `apps/web/src/core/protocol.gen.ts` | New `ErrorCode`s, regenerated TypeScript |
| `crates/core/src/storage/` | `StateStore::migrate` with the vault's migration list; a `CrashPoint` shared by `MemoryStorage` and `StateStore`, and `StateStore::fail_writes(n)` and `clear_faults()`, under `test-util` |
| `crates/core/Cargo.toml`, `Cargo.lock` | The five crates above |
| `apps/web/package.json`, lockfile | `yjs` 13.6.33 as a dev dependency (P1-05a moves it to dependencies) |
| Issue #21 | Body's "Done when" brought to the plan's text |

New error codes, all in `Warning`s except `notEditable`:

| Code | Kind | When |
|---|---|---|
| `collisionRenamed` | `conflict` | A clash repair renamed an entry |
| `conflictCopy` | `conflict` | A failed scratch merge (here) or a join (P1-02d) wrote a conflict copy; the `target` is the copy's path; a join sends one per join |
| `resurrected` | `conflict` | An edit brought a deleted note back |
| `massDeleteHeld` | `conflict` | A scan would have trashed too many files |
| `notEditable` | `denied` | A note held as bytes; also the error of `read_text` and of a write to it |

`syncPending` (kind `busy`) is not added: `Error::Busy` has no code today, and only an
attached vault's first download (P4-12, E6a) needs it.

## Left for later rows

| What | Row |
|---|---|
| The join, aliases, attachment conflict copies and merges (E17's alias half, E27 to E35) | P1-02d |
| Sync transport, outbox, first download, `syncPending` (E6a), the real step-4 fetch | P4-02, P4-08, P4-12 |
| Attachment bytes between devices (`BlobSource`) | P4-09 |
| Index rows in the colocated write (the call site is there, a no-op) | P1-04a |
| Link rewrites, `rw` written, the journal, L3, `update_links: true` (E7a, E36 to E39) | P1-08a |
| `DocSession`, `open_doc`, `Reset` delivery, lineage check, echo suppression (E40, E41) | P1-05a |
| Dispatcher wiring of `openVault` and the read and write requests | A separate row |
| Watching with 300 ms coalescing, moves matched by identity or content, folder-move detection, tuning the mass-delete thresholds, device-local substitute names (E14 to E16) | P2-04 |
| Batched tail commits, step 3 folded lazily, kill tests in the browser | P1-15a |
| Lazy documents (the note allows skipping them), document cache eviction, state-vector growth | P1-16b |
| A public restore method | Whichever row adds the trash view (P1-08b) |

## Risks

1. **Size.** About 30 examples, most with two devices, plus files following the view and
   the crash sweeps. The harness and the pure layer come first, so each flow lands on
   tested parts. The join and attachments moved to P1-02d (the split above).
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
6. **Spec tensions found while planning** are settled (Questions below).
7. **Number encoding in registers.** `rev`, `base`, sizes and genesis ids are `f64` in
   `Any`; all stay below 2^53, and a decoded value that is not a whole number below
   2^53 makes the entry undecodable rather than rounded.

## Questions for the advisor (answered)

1. Rename, delete and folder methods are wired in `Vault` now; `update_links: true` stays
   `unsupported`; restore is crate-internal.
2. The dispatcher is not wired; a separate row wires `openVault` and the requests.
3. Collisions follow storage.md on every backend: an exact clash is `alreadyExists`, a
   key-only clash `invalid`/`nameCollision`, the entry itself excluded, for create, rename
   and restore. document-model.md is fixed to match.
4. Vanished files: trashed behind the guard, with the conditions under "Answers" above.
5. Only note and attachment writes use `write_in`; moves and removals use the op log on
   every backend.
6. The codes and kinds above are accepted.
7. UTC dates.
8. `VaultId` is never replaced; document-model.md is fixed to match.

## Fixes from P1-02c's random runs

P1-02c's seeded runs (`vault/tests/random.rs`, `ROBSIDIAN_PROP_RUNS=10000`) found these in
this row's code. Each has a regression test that failed before its fix; the seed run
named is the one the shrinker started from.

| Bug | Root cause | Fix | Test |
|---|---|---|---|
| Twin merged, then renamed: doubled | The text merge ran at once, the `merged` mark with the repairs after the jitter; a rename in between ended the clash with the text already in the keeper. Also a third note at the path, unknown to the merging device | Mark and text in one commit (`after::merge_twin`); text follows written marks only; the repair task never writes a note merge | `twin_merge_then_rename_doubles`, `twins_then_a_third_note_at_their_path` |
| Waiting twin after a restart: busy for ever | The waiting loser's file stayed at the old path when the keeper was renamed; the flush met it (`Exists`), imported nothing and asked for another step | The loser's file follows the keeper (`files::stand_in`); `flush::writable` waits while another entry's file holds the path | `twins_rename_and_third_twin_settle_after_restart`, `waiting_twin_file_follows_its_renamed_keeper` |
| Folder under the folder that takes its path | Following the view renamed a folder into its own subtree; storage refused it | Step aside to a temp name in its parent first, through the op log; passes repeat while they make progress | `folders_moved_into_each_other`, `folder_moves_under_the_folder_that_takes_its_path`, `crash_sweep_folder_move_under_its_own_path` |
| A failed write left its row | Only `Conflict` and `AlreadyExists` ended the row; recovery later judged a changed file by the stale row and took the candidate as base | Any storage error ends the row and drops the candidate | `failed_write_ends_its_row` |
| `write_file` over an unseen outside change: doubled | The bytes, built from the changed file, went over a document without that change; the write then met the changed file and merged it again | `scan::merge_before_write` merges the file first (with the fetch, without the flush) and keeps the lock; `write_onto_note` merges against the file's text; a conflict with the base behind is a conflict copy | `write_file_over_an_unseen_outside_change_doubles`, `write_file_over_an_unseen_outside_change_keeps_in_app_edits` |
| Merge by hunks drops or undoes a delete, doubles text (seed run 7079) | A hunk was judged from its ranges only; next to the other side's change its two sides stood for different base ranges | Runs carry base ranges; a hunk is decided only where both sides stand for one base range, a one-sided hunk also at its shifted places | `merge_by_hunks_keeps_deletes_next_to_a_hunk`, `model::text` tests |
| A twin loser's deletes lost (strict seed runs 1257, 7290) | The loser's diff was applied only when its state vector passed the keeper's; a mark a delete overwrote stopped the carry | The diff is always applied; `Tracking::merged` carries once more when a delete overwrites a mark | `twin_loser_deletes_reach_its_keeper`, `twin_mark_overwritten_by_a_delete_still_carries_deletes` |
| A crash after a new note's write met an untracked file: text lost (runs 11453, 12888 from 10000) | The row began before the write met the file; recovery took the file for the note's own write changed outside | The flush stats a new file's path before its row | `crash_sweep_create_over_an_untracked_file` |
| A crash in a move of a file changed outside: doubled (run 17417 from 10000) | `Rename` recovery found the file at `to` with an unknown hash and left the record at `from`; the scan imported it | The file at `to` only is the note's, recorded with its old stat | `crash_sweep_move_of_a_file_changed_outside` |

Two more needed a design change and were left as Known limits 8 and 9 of the note, each
with an ignored test: `three_twins_decided_apart_double` (seed runs 11677 and 16775 from
10000) and `twin_mark_overwritten_by_a_restore_doubles` (runs 10651 and 11384). P1-02e
fixes them ([Twin groups (P1-02e)](#twin-groups-p1-02e)).

The harness also learned the mass-delete guard (an entry held with its file gone), no
longer skips `write_file` over an unmerged outside change (it predicts both merges), and
accepts a change that went to a conflict copy under Known limit 7 when it was left for a
later scan or when the device crashed after the call. It knows a conflict copy by its id
(from the `conflictCopy` warning), with the markers the copy held when it was made, so a
copy renamed later still counts as one for I2.

## Diff review

The advisor's review of the finished diff found that memory could run ahead of private
state on an error path that is not a crash. Each point, and what was done:

| Point | Finding | Done | Tests |
|---|---|---|---|
| MUST 1 | A document changed in memory and then neither committed nor reloaded (an error between the change and its commit) leaves a clock gap that hides every later change after a restart: `new_bytes_entry`, `overwrite_entry`'s E22 (b), the scratch merge, `apply_items`; a vault reload that fails keeps the diverged document | `Model.track.unstored` counts uncommitted changes per document (set in `change_note`, `apply_note_update`, `change_vault`, `receive_vault`; a commit takes them off). `heal` reloads what is left when a flow takes the lock and at the catch points; a vault document that cannot be reloaded turns the vault read-only with a warning. `commit` refuses a change on top of an uncommitted one (`internal`/`bug`) and reloads. `create_dir_all` now runs after the entry's commit; the E22 (b) record comes from the write | `failed_mkdir_leaves_no_gap`, `bad_remote_item_leaves_no_gap`, `commit_over_an_uncommitted_change_is_refused` |
| MUST 2 | Attachment and bytes writes are not atomic with their vault-document change and cannot be recovered | `write_bytes` takes the opening rows (a new entry commits with `OpBegin(Write)`) and the closing rows (the new `blob`, or E22 (b), commit with the row's end). Recovery of a bytes `Write`: the new bytes are recorded, or merged as an outside change of the old (which writes the `blob`); a new file with no file, or with another file at its path, is deleted. A file the core does not track at the target is imported first, so `write_file` answers `alreadyExists` (or, with `overwrite`, writes over it); the advisor suggested import then repair as for notes, but a caller of `write_file` asked for that path and holds the bytes only for the call, so it is told. A race that still hits `AlreadyExists` deletes the new entry and imports the file | `crash_sweep_attachment_create`, `crash_sweep_attachment_overwrite`, `attachment_onto_an_untracked_file` |
| MUST 3 | A closing commit that fails after the file operation succeeded is never recovered in the session: the core's own write can be merged later as an outside change and double text (E19a, `WWorld!!`); also moves, folder moves, bytes writes, removals | `Model.track.open_ops` holds the rows begun and not ended. `heal` runs their op-log recovery before the next flow touches files (lock, `merge_file`, `write_note`, `follow`, each scan batch); a row that fails turns the vault read-only with a warning and stays for the next open. `StateStore::fail_writes_after(skip, n)` (test-util) reaches the point | `failed_closing_commit_is_recovered_in_session`, `failed_recovery_turns_the_vault_read_only` |
| SHOULD 4 | The scan matches tracked files by exact path: a case-only outside rename on storage that ignores case imports a twin and can delete the only file | Records are indexed by path key when storage ignores case (`Model::record_at`); the scan, `check_path`, `import_paths` and the folder filter use it. A file listed under another spelling takes it: the record's path, and the entry's name (origin `Disk`), as an app rename would. A record put at another record's key drops that one in the same transaction | `case_only_outside_rename_keeps_the_file` |
| SHOULD 5 | `close` does not stop background work: the scan holds a strong handle, the flush and repair tasks never check the state, `Closing` is never set | `close` sets `Closing` first. The flush and repair tasks check after taking the lock (the flush also stops when read-only). The scan at open holds a `Weak` and upgrades per step; `rescan` runs the same steps | `close_stops_the_scan`, `vault::skeleton_tests::lifecycle_and_info` (now sees `Closing` then `Closed`) |
| SHOULD 6 | One unreadable note document blocks open (`past_gone`); the view is replaced before its events go out, so an error between loses them | A note whose document cannot be loaded counts as not past its delete, with one `corrupt` warning; repairs and twin merges skip it. `Model.track.emitted` holds the view the last events went out for, and the after-change step diffs against it | `unreadable_note_does_not_block_open`, `events_survive_a_step_that_failed` |
| SHOULD 7 | The mass-delete guard does not protect small vaults | Also held: every tracked file of more than 3 gone, or anything gone when the whole listing is empty (the full scan only; `check_path` looks at one path) | `mass_delete_guard_holds_small_vaults` |
| SHOULD 8 | The flush retries forever with a warning each time | Backoff from the debounce, doubling to 60 s; one warning per note until a flush of it succeeds | `failing_flush_backs_off_and_warns_once` |
| SHOULD 9 | `folder_to` orphans the old folder when the target exists, and the scan imports it again | The old path is kept as a folder record no entry has; step 6 removes it once empty | `folder_rename_onto_an_existing_folder_leaves_no_orphan` |
| SHOULD 10 | `oplog::rename_dir` takes a case-only rename on storage that ignores case as half done and can remove the folder | A case-only rename is done again; `folder_to` treats a case-only target as free, so it goes through the op log at all | `crash_sweep_folder_case_rename` |
| SHOULD 11 | The scan is quadratic: every batch loads all of state for the op log, tracked files are found by a linear search, `put_record` scans every record | `in_flight` reads only `op_log`; the path index serves the scan, `taken` and `put_record`; the folder filter uses a set | Covered by the scan tests |
| SHOULD 12 | Tests: `first_text_on_twin_merge` may never assert; `Device::text` merges before it reads; sweeps missing | Both twin cases are fixed by which device made a folder first, and both assert (a note first heard of through sync, already edited, gets no first text: `apply_items` drops it). `Device::doc_text` reads the model with no merge; E19a, E25 (a) to (d), `first_text_on_recovery` and every sweep's markers check it first. `crash_sweep_by` compares what a closure looks at (by path for a create, with folders for folder renames). `Device::edit` takes the healed model, as an editor holds only what was committed | `crash_sweep_delete_folder` and the tests above |
| NIT 13 | `apply_local_update` maps every error to `updateMalformed` | Only an update that does not decode | Existing |
| NIT 14 | `write_file`'s doc says `modified` is kept | It says the value is accepted and not applied yet | — |
| NIT 15 | A compacted note row over 1 MiB makes every later commit merge the whole tail again | The byte count leaves out the first row (the last compaction's) | `tail_compacts_past_500_rows` |
| NIT 16 | A stale envelope hint can outlive a new disk record | Every new disk record clears the note's hint; the merge by hunks sets its hint after its commit | Existing |
| NIT 17 | `EntryRenamed.from` (and later paths) after a `FolderRenamed` name the old folder | Paths in events after a folder rename are given as the rename leaves them; core-api.md says so, and that a client tracking ids or paths re-paths or drops by prefix on `Folder*` events | `entry_rename_after_folder_rename_uses_the_new_folder` |
| NIT 18 | The listener channel is unbounded | Left for P1-05a, which adds the sessions that listen | — |

Decisions 2 to 7 of the review are accepted as built (the owner confirms 2).

Known limits left: a crashed create of an attachment in new folders leaves the folders
(empty) after the entry is deleted; the recovery cannot tell which folders the create
made. A failed vault-document reload or op-log recovery leaves the vault read-only until
it is opened again.

## Twin groups (P1-02e)

Row P1-02e ([#195](https://github.com/radumarias/robsidian/issues/195)).

> **Done when** (docs/plan/tasks-v1.md): `three_twins_decided_apart_double` and
> `twin_mark_overwritten_by_a_restore_doubles` pass un-ignored, P1-02c's random runs
> (including seeds 11677, 16775, 10651, 11384) converge, and Known limits 8 and 9 are gone
> from the note.

The design is the note's [Twin groups](document-model.md#twin-groups). In the code:

| Where | Change |
|---|---|
| `model/vaultdoc.rs` | `FileRec.marks: BTreeMap<FileId, Mark>` (`Mark { born, keeper_born }`, each `Option<u64>`), decoded from the entry's `merged:` keys by iterating the entry map; `FileState::Merged` goes, and a format-1 file `state` `["merged", into]` decodes as `Live` with `Mark::LEGACY` to `into` (the loser's `born` unknown, `into`'s 0, so `into` stays the keeper). `Repair::NoteMerge` and `AttachmentMerge` carry the `Mark`, and `VaultDoc::repair` inserts it only when its key is absent, asserting in debug builds that both entries are untouched with `rev` equal to their `born`. `FORMAT` becomes 2; `ensure_format` writes it when absent and raises a lower one |
| `model/view.rs` | `groups(&Snapshot)`: a union-find over the marks, leaving out marks to unknown entries; a group's keeper is its smallest `(born, id string)`. `resolve_file` and the file loop rule go; `visible` takes group keepers only; `View.merged_into` maps every other member to its keeper (`groups` of the fixed point's snapshot copy `s`, with the merges it decided); a new `View.written_into` does the same for the snapshot's written marks alone (`View::written`). `Resurrect` is not computed for a member |
| `vault/after.rs` | `written_keeper` goes (`View::written`). `compute_view` does not look for edits past `gone` in members, and counts every member's `rw` ranges for its keeper. `twin_merges` writes each merge the view decided, with its loser's diff, in one commit as before, then refreshes `written_into` from the snapshot and applies every member here to its written keeper; it reports whether text reached a keeper that is trashed or deleted in the view, and `after_change` then runs its loop once more. `carry` (shared with `leave`) moves a member's disk record to the keeper, with the member's base for a note. The pass over `Tracking::merged` goes |
| `vault/model.rs` | `Tracking::merged` goes |
| `vault/ops.rs` | `restore` resolves a member to its keeper first, and so answers `NotFound` when the keeper is neither trashed nor deleted; `resolve_for_doc` reads `View::written` |
| `vault/files.rs` | `leave`: a member whose text is in the keeper first moves its file to the keeper's path when the keeper has none here (`stand_in`), then hands over its record (`after::carry`); only a file that cannot stand for the keeper is removed. The `FileState::Merged` arm goes |
| `vault/open.rs` | Read-only when `format > FORMAT` (a literal 1 before) |

Tests:

| Test | Checks |
|---|---|
| `three_twins_decided_apart_double`, `twin_mark_overwritten_by_a_restore_doubles` | Un-ignored: no marker twice in any of their seeds (E5a, E5b). On `main` they double the marker in 1 and 3 of 8 seeds |
| `vault::tests::path_map` (E5) | The loser has the mark `merged:f:da` and `state ["live"]` |
| `model::view` unit tests | `e05a_three_twins_decided_apart_are_one_group` (keeper first by `(born, id)`, a renamed member keeps its `born`), `e05b_a_members_state_is_not_read` (no resurrection for a member; the keeper's state is the group's), `a_mark_to_an_unknown_entry_joins_nothing` (advisor's point 10), `the_clash_keeper_is_the_group_keeper` (and unknown `born` orders last) |
| `model::view::twin_groups_hold_in_any_arrival_order` | Advisor's point 19: random twins, downhill marks, renames and trashes, each its own update from its own client, applied in two random orders over 300 seeds; after every update the groups are those the marks make, keeper first by `(born, id)`, a merge's clash keeper is its group's keeper, no keeper carries a mark to an entry here, members never show, the repairs reach a fixed point; both orders end equal |
| `model::vaultdoc` unit tests | A mark survives a concurrent trash and restore and is never written again; a format-1 merge reads as a mark that keeps `into` the keeper, for both id orders, and the format is raised |
| `vault::tests::twins` | Advisor's points 5 (`a_members_link_rewrite_does_not_bring_its_trashed_keeper_back`), 6 (`a_members_edits_bring_a_trashed_keeper_back_on_a_device_at_rest`) and 14 (`e05a_a_members_file_moves_to_the_keepers_path_with_its_envelope`, CRLF kept, a rename and no removal); a member's delete is dropped and its `restore` acts on the keeper; a keeper's delete stands; format 2; `twin_groups_random_three_devices` (advisor's point 19: three devices, random edits, renames, deletes, restores and partial sends around the merges; converged, no marker twice; `ROBSIDIAN_TWIN_RUNS` runs, 24 by default) |
| Existing twin tests | `twin_merge_then_rename_doubles`, `twin_loser_deletes_reach_its_keeper`, `twin_mark_overwritten_by_a_delete_still_carries_deletes`, `twins_then_a_third_note_at_their_path`, `waiting_twin_file_follows_its_renamed_keeper`, `twins_rename_and_third_twin_settle_after_restart` keep passing |

Checks, as the gate runs them:

```sh
cargo test -p robsidian-core --lib -- vault::tests::random::three_twins_decided_apart_double \
  vault::tests::random::twin_mark_overwritten_by_a_restore_doubles
ROBSIDIAN_PROP_RUNS=10000 cargo test --release -p robsidian-core --lib random_runs_converge
ROBSIDIAN_PROP_RUNS=10000 ROBSIDIAN_PROP_START=10000 cargo test --release -p robsidian-core --lib random_runs_converge
# both again with ROBSIDIAN_PROP_STRICT=1
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown
```

## Attaching (P1-02d)

Row P1-02d ([#161](https://github.com/radumarias/robsidian/issues/161)). It needs P1-02b
and P1-02e, both merged.

> **Done when** (docs/plan/tasks-v1.md): A unit test passes for each example the note
> assigns to P1-02d: E17 (alias half, with an alias of a twin group's member resolving to
> its keeper), E27 to E33, E34, E35.

The design is the note's [Join as a function](document-model.md#join-as-a-function),
[Matching](document-model.md#matching),
[When a `FileId` is replaced](document-model.md#when-a-fileid-is-replaced) and
[Attachments](document-model.md#attachments), with the points in
[Changes made by P1-02d](document-model.md#changes-made-by-p1-02d). This section is the
plan as built, after the advisor's review of it ([Plan review](#plan-review)).

### The flow

`Vault::attach_as_joiner(items: Vec<SyncItem>) -> Result<JoinReport>` is a crate seam next
to `attach_as_creator`. P4-08 calls it once the first download has brought the shared
vault document and every note document; the harness passes the creator's
`export_since` from an empty replica state.

1. Refuse when the vault is attached already (`invalid`/`vaultMismatch`) or cannot write
   (`denied`/`readOnlyVault`).
2. Scan, as `rescan` does (Matching step 1).
3. Take the model lock (heal recovers any op-log row left) and refuse again. Run the
   after-change step, so that local twin merges are written, then `flush_all`. A visible
   note still dirty whose record is not suspended refuses the join with `busy`,
   retryable: the rules read the texts the files hold.
4. `provisional(m) -> Provisional`, from memory and private state.
5. `plan_join(&provisional, &shared, m.case, env) -> Result<JoinPlan>`, pure.
6. `join_rows(m, &plan, &shared)` gives the rows, the report and the envelope hints of
   R3's shared notes. The new vault document's memory state is built from the shared
   state and the plan's update first, so that nothing can fail between the commit and
   memory.
7. One `Model::commit` of every row, ending with `SetAttached(true)`. Its mirrors bring
   memory in step: note documents replaced, re-keyed or dropped, records, folders,
   aliases. A failed commit stores nothing and loads the touched documents and the vault
   document again from state, so memory stays the provisional vault's. After the commit
   the vault document is swapped in; the hints of ids the shared vault does not know go,
   and R3's are set. `track.emitted` keeps the view from before the join.
8. The after-change step with origin `Sync`: events against the view before the join
   (`FileIdReplaced` first, then `Retarget` to the sessions on both ids), twin merges,
   attachment copies, and files following the view: copies moved to their names, shared
   notes' files written. Then `flush_all`, so that the files hold the shared texts when
   the call returns. The join is done by then: an error in this step is sent as a
   `Warning`, and the next change or the next open finishes it.
9. One `conflictCopy` warning when the plan made copies, with the first copy's path in
   path order. `JoinReport` lists every copy. The list is kept in `dm_join` (kind 1)
   until `acknowledge_join`; each open sends the warning again while it is there.

A crash before step 7's commit leaves the provisional vault as it was, and the join runs
again from the start. After the commit, the files are behind the view as after any remote
change, and the op log and the after-change step at open finish the moves and writes. No
step changes a file that private state does not already describe, so the join needs no
progress marks. The crash sweep checks both sides of the commit on both backends.

### Types (`model/join.rs`, pure)

```rust
pub(crate) struct Provisional {
    pub(crate) snapshot: Snapshot,                 // the provisional vault document
    pub(crate) view: View,                         // and its view on this device
    pub(crate) notes: BTreeMap<FileId, LocalNote>, // every note with a document, live or not
    pub(crate) records: BTreeMap<FileId, Record>,  // each file here: hash and size
}
pub(crate) struct LocalNote {
    pub(crate) state: Vec<u8>,                     // full state
    pub(crate) first: Option<String>,              // the stored first text; None at genesis
}
pub(crate) struct Shared {
    pub(crate) vault: Vec<u8>,
    pub(crate) notes: BTreeMap<FileId, Vec<u8>>,   // each document's updates merged
}
pub(crate) enum Rule { R0, R1, R2, R3 }
pub(crate) struct JoinPlan {
    pub(crate) vault: Vec<u8>,                     // one update on the shared vault document
    pub(crate) notes: BTreeMap<FileId, NotePlan>,  // by shared id: each matched note
    pub(crate) local: BTreeMap<FileId, LocalPlan>, // by local id: each local file entry
    pub(crate) folders: BTreeMap<FolderId, FolderId>, // local folder -> shared folder
    pub(crate) copies: Vec<ConflictCopy>,          // R3 and file copies, in path order
    pub(crate) trashed: Vec<FileId>,               // step 6
    pub(crate) rules: BTreeMap<FileId, (Rule, Vec<Applied>)>, // by shared id
}
pub(crate) enum NotePlan {
    KeepLocal { local: FileId, apply: Option<Vec<u8>> },               // R0
    Take { local: FileId, rule: Rule, base: Vec<u8>, tail: Vec<Vec<u8>>, applied: Vec<Applied> },
    TakeWithCopy { local: FileId, copy: FileId },                      // R3
}
pub(crate) enum LocalPlan {
    Matched(FileId),                          // record (R0: document too) re-keyed; alias
    Copied { alias: FileId, copy: FileId },   // the record goes to the copy; alias
    Kept,                                     // a new shared entry with its own id
    Dropped(Option<FileId>),                  // a tombstone or a member; alias if any
}
pub(crate) struct ConflictCopy {
    pub(crate) id: FileId,
    pub(crate) from: FileId,                  // the local entry whose file it is
    pub(crate) alias: FileId,                 // the shared entry at that file's path
    pub(crate) path: VaultPath,
    pub(crate) text: Option<String>,          // a note copy's text, its genesis
}
```

`JoinReport` is the plan without its bytes: the rule and `applied` per shared id, the
aliases, the copies and the trashed entries. The tests read it, as the note's "the
examples call `plan_join` and check the plan, then apply it".

### `plan_join`, step by step

The matching steps are the note's; their numbers are given.

1. Load the shared vault document into a scratch `Doc` with a client it does not hold;
   every register the plan writes is written in one transaction on it, with
   `ensure_format`, and the plan's `vault` is that transaction's update. `written` is
   `view::groups` of the shared snapshot: the groups the marks in it make. The shared view
   is `view::compute` with `past_gone` computed as the joiner's after-change step will
   (the effective state of each trashed or deleted note against its `gone`, `rw` ranges
   left out). `R` is the shared `max_rev() + 1`.
2. **Effective shared documents** (the advisor's blocking point 1). A shared note's
   document merged (`client::merge`) with the document of each member of its written
   group. Every text, `at_genesis` check and stored state the rules below use is the
   effective one. A merge the view decided and nobody wrote moves no text (Twin groups,
   rule 4): its keeper is matched alone, and the twin merge after the join applies the
   member's text with its mark, as any twin merge does.
3. **Folders** (step 4). Each visible local folder, shallowest first, is matched to the
   visible shared folder at its path: exact, then by key when that key is held by one
   unmatched folder on each side. The others are inserted with their own ids, `name` and
   `parent` `[value, R, 0, user]`, the parent mapped through the matches.
4. **Files by path** (step 2). Each visible local file is matched to the visible shared
   file at its path, exact and then by unique key. Only keepers are visible, so no member
   is matched on either side. A path-matched entry's registers are not written.
5. **Notes by genesis** (step 3). Among the visible notes with a document still
   unmatched, a local and a shared note with the same non-null genesis, each the only
   one with it on its side; since P1-02i, not when both first paths are known and differ
   ([Join matching: notes from one template](#join-matching-notes-from-one-template-p1-02i)). For `name` and then `parent` (the value mapped): local `base`
   0, nothing; local `base` above 0 and shared `base` 0, write `[local value, R, shared
   rev, user]` (E32); both above 0, nothing (E32a). A register not written leaves the
   joiner's file to move.
6. **Notes deleted while provisional** (step 6). Each local note entry trashed or
   deleted with a document, not a member, has the path its name and its parent chain give
   in the local snapshot (folders whatever their state) and its genesis. It is matched to
   an unmatched visible shared note with that path (exact, then key) and that genesis.
   When the effective shared document is at its genesis, the plan writes its `state`
   `["trashed", gone]`, `gone` being its state vector (E33). Otherwise nothing, and the
   shared note is written on the joiner. Every local tombstone is `Dropped`, aliased to
   its shared note when matched; a live local entry that is not visible (its folder is
   gone) is `Dropped` with no alias, and the scan finds its file again.
7. **Rules** (step 7), for each matched pair of notes with documents: `L` the local text,
   `S` the effective shared text, `g_l` and `g_s` the genesis ids, a null one standing for
   the empty text.
   - **R0**: `g_l == g_s`, not null, and the local document at its genesis.
     `KeepLocal`, with `apply` the effective shared state's diff against the local state
     vector when it changes the state vector or the text.
   - **R1**: `L == S`. `Take { base: the effective state, tail: [] }`.
   - **R2**: the bases the note names: the first text (`first`, or `L` at genesis, or `""`
     for a null genesis; base state `genesis_update(first)`) when `g_l == g_s`; `S` (base
     state: the effective state) when `genesis_id(S) == g_l`; `L` (base state
     `genesis_update(L)`) when `genesis_id(L) == g_s`. Genesis ids are content-addressed,
     so the bases known are one text, with one exception: each side's text is the other
     side's first text (`a` edited to `b` here, `b` edited to `a` there). No base is known
     then. With one base text and `merge_text(base, S, L)` not conflicting, its hunks are
     applied with `apply_hunks` to a scratch note `Doc` holding the effective state, with
     a client it does not hold; `applied` is what `apply_hunks` returns; the plan is
     `Take { base: the base state, tail: [effective state unless it is the base, the
     scratch's update unless empty], applied }`. Each base state is one the shared
     document holds (genesis states are content-addressed, and E30's base is the shared
     state itself), so it is an ancestor of the file and of the document, as
     [What the core keeps](document-model.md#what-the-core-keeps-for-each-note) asks
     after a merge by hunks whose write is pending. The note is dirty, and step 8 of the
     flow writes it.
   - **R3**: otherwise. A copy request with `L`.
   A matched shared note whose document is not in `Shared` is `busy`, retryable.
8. **A pair where either side has no document** (an attachment, a note held as bytes):
   both bytes with an equal hash (the disk record's and the shared `blob`'s), or the local
   entry with no file here, is `Matched`. Otherwise the local file becomes a copy in its
   own form (the advisor's blocking point 2): a note copy with its text when the local
   side has a document, else a copy of the bytes with `blob [record hash, size, []]`,
   its kind kept.
9. **Local files unmatched** and visible are inserted with their own ids: kind, `name`
   and `parent` (mapped) `[value, R, 0, user]`, `state ["live"]`, the local genesis or
   `blob`, no marks: `Kept`.
10. **Copies** are named last, against the planned vault (shared entries, kept entries,
    matched names): next to the shared entry each stands for, `conflict_name(its name,
    conflict_suffix(env.now()))`, `free_name` against the names in that folder and the
    copies named before it, in path order. Each is a new entry with a new id from `env`,
    `[value, R, 0, user]`, the parent of that shared entry, `genesis_id(text)` or the
    `blob`. R3's shared note becomes `TakeWithCopy`.
11. **Local members** (a provisional vault has none in practice: one device never makes
    two entries at one path) are `Dropped`, aliased to where their keeper went.
12. **Shared files unmatched** need nothing in the plan: `join_rows` stores their
    documents and the after-change step writes their files.

### Rows (`vault/join.rs`)

| What | Rows |
|---|---|
| The vault document | `ReplaceDoc { Vault, base: the shared vault as received, tail: [plan.vault] }` |
| R0 | `RekeyDoc { from: l, to: s }`, then `apply` as a `Commit` (source `Received`); `DeleteFile(l)`, `PutFile(s, record)`; `PutAlias(l, s)` |
| R1, R2 | `ReplaceDoc { s, new lineage, base, tail }`; `DropDoc(l)`; the record re-keyed; `PutAlias(l, s)` |
| R3 | `ReplaceDoc { s, new lineage, base: the shared state as received }`; `ReplaceDoc { copy, new lineage, base: genesis_update(L) }`; `DeleteFile(l)`, `PutFile(copy, record)`; `DropDoc(l)`; `PutAlias(l, s)`. The hint `(record's envelope, L)` for `s` makes its first write keep the file's line endings and BOM |
| A file matched or copied | The record re-keyed or given to the copy; `PutAlias(l, s)` |
| Every other shared note with a document | `ReplaceDoc { s, new lineage, base: as received }`: unmatched notes, members, tombstones |
| Local tombstones and members | `DropDoc`, `DeleteFile`; `PutAlias` when the plan has one |
| Kept local entries | Nothing |
| Matched folders | `DeleteFolder(l)`, `PutFolder(s, path)` |
| The copies | `JoinCopies(list)` when there are any |
| Last | `SetAttached(true)`, which clears every `first_text` |

New `Row` variants in `persist.rs`: `ReplaceDoc { doc, lineage, base, tail }` (the
document's row and tail replaced, no candidate, no first text), `RekeyDoc { from, to }`
(`dm_doc` and `dm_tail` rows moved to the new key), `DropDoc(id)`, `PutAlias(old, new)`,
`JoinCopies(list)` and `AckJoin` (`dm_join` kind 1). `Loaded` gains `aliases`. A file
record's path stays where it was: files following the view move it.

### Aliases and resolution

`Model.aliases: BTreeMap<FileId, FileId>`, loaded from `dm_alias`. `Model::unalias(id)`
is one lookup: a vault is joined once, and an alias's target is a shared id, never
aliased itself. `Model::resolve(id)` is `view.resolve(unalias(id))`: the alias to its
entry first, then that entry's twin group to its keeper (E17). Every place that resolves
an id a caller gave uses it: `Vault::entry`, `ops::visible_file` and `restore`,
`ops::resolve_for_doc` (which starts with `unalias`), `doc.rs` (`open`, `rebind`,
`apply_one`) and `events::entry_events`, which sends `FileIdReplaced { old, new }` for an
id that left the view when its resolution is in it. A call fails with `NotFound` only
when neither finds a live or trashed entry. Aliases are never removed.

### Sessions

R0 keeps the document and its lineage under a new key: the `RekeyDoc` mirror moves the
listeners, and `rebind` moves the binding to `s` and sends no `Reset`, since only a
re-key keeps the lineage while the document's key changes (E27). The shared updates R0
applies reach the editor as updates. R1 to R3 give a new lineage and a `Reset`. An update
sent during the join against a replaced document is refused with `lineageChanged`, as
for any reset; holding the editor read-only while attaching is the UI's (P4-08's row).
The after-change step sends `FileIdReplaced` before it signals `Retarget` to the sessions
of the old id and the new one, so the client learns the new id before any message keyed
by it (the advisor's Q10).

### Attachment conflict copies (E34, `vault/attachments.rs`)

`lost(record, blob)`: the record is not suspended, has a path, and its hash is neither
the register's hash nor in its `seen`. `copies(cx, m) -> Result<bool>` runs in each
after-change pass after the twin merges and before files follow the view (it sets the
pass's `again`), and only when the vault can write. For each visible file with no
document here whose record `lost`, one commit: a new entry (a new id, the same kind,
`conflict_name(name, conflict_suffix(now))` with `free_name` in its folder, the folder
at its path as `parent`, `[value, max_rev + 1, 0, user]`, `blob [record hash, record
size, []]`) written with source `Repair`, `DeleteFile(original)` and
`PutFile(copy, record)`. Files following the view then move the file, bytes untouched.
One `conflictCopy` warning per copy, with its path, sent after the step's events. The
original has no record here afterwards, so the check cannot fire twice; its bytes come
with P4-09.

A twin attachment member (the question in the note's P1-02d row): `files::leave` copies
an attachment member whose record `lost` against its keeper's `blob` the same way, next
to the keeper, instead of `stand_in`, `carry` or removal.

E35 needs no code beyond P1-02e's: equal hashes with bases 0 merge with a mark
(`AttachmentMerge`), and different hashes rename one to `img 1.png`. Its test pins both.

### How the join meets twin groups

| Case | What happens |
|---|---|
| A written group in the shared vault | Only its keeper is visible, so only the keeper is matched. Decisions read its effective document, the keeper with every member of its written group; the members' documents are stored as received, as P4-02's row asks of every device |
| A merge the shared vault's view decided and nobody wrote | Matching uses its view keeper, whose own document alone is read. The twin merges of flow step 8 write the mark with the member's text in one commit, as anywhere else; if a rename dissolves the group first, the member's text never reached the keeper |
| A local note matched to a keeper | Its alias points to the keeper. If the keeper later becomes a member (a twin made elsewhere comes first), the alias still resolves through the group (E17) |
| Entries the join adds | Copies and kept local entries are written with `rev` R and `base` 0, so their `born` is R in any later mark, and a twin made at the same path elsewhere merges with them as with any new entry (two joiners' identical copies do) |
| A local member | Dropped and aliased (step 11); none in practice |
| E33 against a keeper | The trash is written on the keeper; `gone` is the effective document's state vector, so the written members' items are not past it |

### Tests

`vault/tests/join.rs` and `vault/tests/attachments.rs`, on devices: "imported while
offline" is `write_outside` and a scan on a device that is not attached; A attaches as
the creator; `Device::join(&a)` calls `attach_as_joiner(a.everything())` and returns the
`JoinReport`. The clock starts at 2 December 2026 (`advance` by 1,796,169,600 s), so the
copies have the examples' names. The editor is `sessions.rs`'s.

| Test | Checks |
|---|---|
| `e17_an_alias_resolves_to_its_entry_then_its_group` | B joins A: alias `b -> a`. A then meets C, whose twin comes first and is the keeper: `entry(b)`, `read_text(b)` and `entry(a)` answer for C's entry with the merged text, also after a restart |
| `e27_the_same_vault_on_two_devices_is_r0` | Genesis 1921648015257371 on both; R0; alias and `FileIdReplaced`; the open editor gets nothing (no `Reset`); B's export since A's replica state is empty for the note; the editor types on its old lineage and A gets it; the alias after a restart |
| `r0_brings_the_shared_edits_to_an_open_editor` | Colocated. A's document twenty edits past its genesis: R0; the editor gets them as updates, no `Reset`, keeps its lineage and types on |
| `e28_both_edited_one_note_is_r2_from_the_first_text` | R2; `applied == [Insert(17, "!")]`; `Hello brave world!\n` in B's file and on A |
| `e28a_the_same_outside_change_on_both_is_r1` | Merging the histories gives `Tuesday` twice (checked); R1; the text once on both |
| `e28b_the_same_outside_change_and_different_edits_is_r2` | Histories merged: `Tuesday` twice; R2, `[Insert(17, "!")]`, `Hello brave world!\nTuesday\n` |
| `e28c_two_additions_at_one_place` | R2, `[Insert(20, "Call Ana\n")]`; with `Wednesday`, R3: the copy holds B's text, `Plan.md` A's |
| `e29_the_joiners_text_equals_the_shared_text` | R1; the open editor gets a `Reset` with a new lineage; B's files unchanged and no write or rename on its storage |
| `e30_the_shared_note_still_holds_the_joiners_first_text` | R2, `[Insert(11, "- x\n")]`; with A's text changed again, R3 |
| `e30a_the_joiner_holds_the_shared_notes_first_text` | R2, nothing applied, no copy; B's file takes A's text |
| `e31_no_common_base_is_r3` | R3; B's tree is exactly `Plan.md` (A's text), `Plan (conflict 2026-12-02).md` (B's) and `Link.md` (`[[Plan]]`, not rewritten, here and on A); the copy's own genesis; one warning; `join_copies` lists it; the warning again after a reopen, not after `acknowledge_join` |
| `r3_keeps_the_files_envelope_at_its_path` | B's file with a BOM and CRLF: the copy holds its bytes unchanged, and `Plan.md` A's text in that envelope |
| `e32_a_note_renamed_by_the_joiner` | Genesis match, R0; the shared name is B's, as a rename (`base` above 0); one note at `Ideas 2025.md` on both |
| `e32a_a_note_renamed_by_the_creator` | The shared register unchanged, B's file moved to `Ideas 2025.md`; the same with both renamed |
| `e33_a_note_deleted_on_one_side` | The shared note trashed by B's plan and moved to `.trash/` on A; with A's edit first, the delete dropped and `Old.md` written on B; a note only B had and deleted stays in B's `.trash/` and is not in the shared vault |
| `join_folders_and_unmatched_entries` | A matched folder, a local-only folder; kept notes keep their ids, in the shared folder, and appear on A |
| `join_attachments_by_hash` | Equal hash: alias, no copy. Other hash: `pic (conflict 2026-12-02).png` with B's bytes; nothing at `pic.png` on B until P4-09; one warning |
| `a_document_against_bytes_makes_a_copy` | Blocking point 2, both ways: B's note held as bytes against A's document is copied as bytes; B's document against A's bytes is copied as a note |
| `join_with_twin_groups_in_the_shared_vault` | A's written group with C's twin: B matches the keeper by R0 and takes the group's text; each marker once |
| `join_is_refused_when_attached_read_only_or_missing_a_document` | `vaultMismatch`; `busy` with a matched note's document missing, with nothing changed and the join working after; `readOnlyVault` |
| `a_rescan_after_the_join_changes_nothing` | The mixed fixture (R0, R2, R3, an attachment copy, E32a's move, E33's trash): B's files as expected; a rescan and a restart change neither the view, the files nor the vault document; the index holds the shared ids |
| `join_crash_sweep` | The mixed fixture on both backends, a crash after each changing call until a join completes: B's own bytes of the R3 note and the attachment are always in some file; after a restart, and the join again if it had not committed, B ends as the join with no crash leaves it, with no op-log row |
| `two_joiners` | B and C join with the same local note and the same R3 copy the same day: one note and one copy (twins merged); with different copy texts, `Plan (conflict 2026-12-02) 1.md`; each text once |
| `join_random_runs` | Each device imports notes in folders with random first texts, edits them with unique markers, makes outside changes, renames and trashes some, and adds attachments; A attaches, B joins, `exchange`: converged, no marker twice, every marker live at the join kept, each device's attachment bytes kept, no op-log row. `ROBSIDIAN_JOIN_RUNS` runs, 64 by default, which must reach all four rules |
| `e34_only_the_device_whose_change_lost_makes_a_copy` | From `plot.png` at `h0` on both, A writes `h1` and B `h2`: the register holds one, `seen [h0]`; only the other device makes `plot (conflict 2026-12-02).png` with its bytes, with one warning; the winner none |
| `e34_a_change_that_saw_the_other_makes_no_copy` | B saw `h1`, then wrote `h2` and `h3`: `[h3, [h2, h1, h0]]`, no copy anywhere |
| `a_members_changed_bytes_become_a_copy` | E35's merge written by A; B changes its member's bytes before it sees the mark: B copies them next to the keeper, with one warning |
| `e35_the_same_attachment_added_on_two_devices` | Same bytes: the mark `merged:<keeper>` on the later entry, one file; other bytes: `img 1.png` |

Pure tests in `model/join.rs`: R2's bases one text, and the crossing case R3 (Q6); the
effective document with written groups only (blocking point 1); the same seed gives the
same plan (the vault update compared by content: a new entry's keys are encoded in no
fixed order); step 6 at genesis and after an edit; a copy name taken; the register rules
of E32, E32a and both renamed; a document against bytes both ways.

### Changes to other files

| File | Change |
|---|---|
| `docs/design/document-model.md` | Creator and joiners, Join as a function, Matching, When a `FileId` is replaced, the deletion table, Attachments, E31, Known limits 14 to 17, the requirements rows of P1-02d, P4-08 and P4-09, [Changes made by P1-02d](document-model.md#changes-made-by-p1-02d) and its advisor review |
| `docs/design/core-api.md` | `conflictCopy` from a join and from E34; R0's sessions keep their lineage |
| `docs/plan/tasks-v1.md` | P4-08 and P4-09 gain the requirements of the review's points 5, 7 and 13 and of Q9 |
| This plan | The module table, `dm_join`'s comment and the after-change step's point 6 point here |

### Checks

```sh
cargo test -p robsidian-core --lib -- model::join vault::tests::join vault::tests::attachments
cargo test --workspace
ROBSIDIAN_JOIN_RUNS=2000 cargo test --release -p robsidian-core --lib join_random_runs
ROBSIDIAN_PROP_RUNS=10000 cargo test --release -p robsidian-core --lib random_runs_converge
ROBSIDIAN_PROP_RUNS=10000 ROBSIDIAN_PROP_START=10000 cargo test --release -p robsidian-core --lib random_runs_converge
ROBSIDIAN_PROP_STRICT=1 ROBSIDIAN_PROP_RUNS=10000 cargo test --release -p robsidian-core --lib random_runs_converge
ROBSIDIAN_TWIN_RUNS=500 cargo test --release -p robsidian-core --lib twin_groups_random_three_devices
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown
```

Strict runs 11631 and 16981 (of 10,000 to 19,999) fail on `main` and are P1-02g's; the
strict run here covers 0 to 9,999. P1-02g found the test's oracle wrong in both, not the
model ([Changes made by P1-02g](document-model.md#changes-made-by-p1-02g)); strict runs 0
to 19,999 pass after it.

### Plan review

The advisor reviewed this plan before the code: sound, and one transaction is the right
call. Each point, and what was done; the note's
[Advisor review (P1-02d)](document-model.md#advisor-review-p1-02d) has the same list.

| # | Point | What was done |
|---|---|---|
| 1 | Blocking: the effective document must use written groups only; a merge the view decided and nobody wrote moves no text | `effective` reads `view::groups` (the marks); step 2 above; a pure test |
| 2 | Blocking: a matched pair with a document on one side and bytes on the other was refused forever as `busy` | Either way round, the local file becomes a copy in its own form (step 8); a pure test and a device test |
| 3 | No loss found; pin R2's base, R3's move and the scan with a rescan after the join | `a_rescan_after_the_join_changes_nothing` |
| 4 | The creator's delete before attaching against the joiner's unchanged copy brings it back | Known limit 14 |
| 5 | Keystrokes between the flush and the `Reset` are refused: P4-08 must hold editors read-only | P4-08's row and issue body |
| 6 | An error after the commit must not leave pre-join memory; persist the copy list and warn at open until acknowledged; widen the crash sweep | Memory is built before the commit and swapped after it; a failed commit reloads; errors after it are warnings. `dm_join` kind 1, `join_copies`, `acknowledge_join`. `join_crash_sweep` on both backends with the mixed fixture |
| 7 | No link rewrite for a copy; R3 must keep the file's envelope at the path; a file appearing at a copied attachment's path before its fetch needs a rule | E31's test checks the link; the envelope hint and its test; P4-09's row and issue body |
| 8 | Two joiners | `two_joiners`; the fetched flag stays in P4-09's row |
| 9 | More tests | R0 with an open editor, aliases after a restart, an unmatched tombstone's file in `.trash/`, and the tests of points 2, 3, 6 and 8 |
| Q1 | One transaction; `dm_join` for the copy list | Done |
| Q2 | Move the file, with the envelope fix | Done |
| Q3 | One warning and `JoinReport`, persisted; `CoreError` unchanged | Done |
| Q4 | Drop local tombstones, keep their files in `.trash/` | Done |
| Q5 | `join_random_runs` at 64 in CI, 2,000 as evidence | Done |
| Q6 | More than one base: the same text; assert it | The pure test found one exception, the crossing case, where the two bases differ; no base is known there and R3 applies (step 7) |
| Q7 | Written groups only | Blocking point 1 |
| Q8 | Copy a twin attachment member with other bytes | Done |
| Q9 | Agreed, except blocking point 2; P4-08 retries `busy` | P4-08's row |
| Q10 | Send `FileIdReplaced` before any message keyed by the new id | The after-change step emits it before it signals `Retarget` |
| - | "Change wins over delete" for attachments is not built here: a byte-loss path once devices sync | Known limit 15; its row is opened separately |

The advisor's second review, of the diff, found nothing that blocks; it agreed on Q6.

| # | Point | What was done |
|---|---|---|
| S1 | R3's envelope hint is in memory only: a crash between the commit and the shared note's first write leaves that file with `\n` and no BOM, the copy keeping the user's envelope | Known limit 16 of the note; nothing is lost |
| S2 | Step 3 pairs two unmatched notes with one unique non-null genesis even when neither side recorded a rename: two notes from one template text become one | Known limit 17 of the note; a later row decides (P1-02i, which fixed it) |

## Attachments: change wins over delete (P1-02h)

Row P1-02h ([#225](https://github.com/radumarias/robsidian/issues/225)). It needs P1-02d,
merged.

> **Done when** (docs/plan/tasks-v1.md): A unit test of a permanent delete racing an
> attachment change on two devices keeps the changed bytes, P1-02c's random runs (with
> attachments) pass, and Known limit 15 is gone from the note.

The design is rule 6 of the note's [Attachments](document-model.md#attachments), the
extended rule 3, the resurrection paragraph of [The view](document-model.md#the-view), the
rows of [Deletion and tombstones](document-model.md#deletion-and-tombstones), E34a to
E34d, and [Changes made by P1-02h](document-model.md#changes-made-by-p1-02h). This section
was written for the advisor's review before the code and revised after it
([Advisor review (P1-02h)](document-model.md#advisor-review-p1-02h)).

### The rule, and the two cases it has

Before this row, an attachment's delete was confirmed on every device that found its
own disk record unchanged. The device that had just written new bytes finds exactly
that, so a permanent delete that raced the change removed the only copy of them (E34a).
The rule has two halves, one for the view and one for the disk:

1. **The view.** An entry held as bytes (a `blob` register: an attachment, or a note held
   as bytes) that is trashed or deleted with a `gone` that is not its `blob` hash was
   changed by a write the delete had not seen. The view counts it as live. It is decided
   from the vault document alone, so every device computes the same view, whether it holds
   the bytes or not, and sends a `resurrected` warning. It is written back as `state
   ["live"]` by the repair task only when `gone` is in the `blob`'s `seen`; otherwise the
   verdict may be transient (E34d), and the view alone shows the entry. A change of bytes
   on an entry whose `state` is not `live` writes `live` with its `blob`. An entry the
   view brought back is live for the files too, also while it shows nowhere.
2. **The disk.** A file held as bytes is trashed or removed only when its disk record's
   hash is the `blob` register's hash or in its `seen`. Otherwise its bytes lost the
   register to a write that had not seen them (E34's test), and they become a conflict
   copy, whatever the state of the entry they belonged to (E34b), and also when they
   belonged to a twin member whose keeper is trashed or deleted (E34c). The check is made
   in `files::leave` itself, after `confirm`, where the file would be trashed or removed;
   `copies` stays the pass for visible entries. A file whose copy cannot be written stays
   where it is.

Together: when an entry leaves the view because of a delete, its `blob` hash equals the
`gone` the delete wrote (else the view would keep it). A record with that hash holds
bytes the delete saw; a record whose hash is in `seen` holds bytes a change the delete saw
had replaced; any other record holds bytes no other device has seen, and is copied. So
no device removes or trashes bytes that exist nowhere else, and the view and the disk side
never act on one file with different answers: the disk side acts only on files whose
entry left the view, and only after confirming the file still holds its record's bytes.

`gone` for an entry held as bytes is always the hash its `blob` register holds on the
deleting device. `delete` and `delete_folder` (`ops::gone_of`) and `write_file`'s E22 (b)
already wrote that; the scan's outside delete (`scan::gone_here`) and E22 (b) by an
outside change (`outside::bytes_changed`) wrote the disk record's hash, which differs from
the register's on a device whose bytes are stale (a newer version not fetched yet). With
rule 1 that would bring the entry back at once, undoing the user's delete; both move to
the register's hash. The record's hash stays the fallback for an entry with no `blob`.

### In the code

| Where | Change |
|---|---|
| `model/view.rs` | `brought_back(&FileRec)`: a `blob`, a trashed or deleted `state`, and a `gone` that is not the `blob` hash (a `gone` that is not 32 bytes names none). `compute` counts every file of the snapshot that is not a member of a written group, and that is in `facts.past_gone` or `brought_back`, as live in its working copy, and lists it in a new `View.revived`. It pushes `Repair::Resurrect(id)` for a note as before, and for an entry held as bytes only when `gone` is in the `blob`'s `seen` (`final_return`). `path_in` (a tombstone's path from the registers) moves here from `model::join`, which uses it from here |
| `vault/after.rs` | `report` warns `resurrected` for the ids that enter `View.revived` since the view the last events went out for, not for `Resurrect` repairs, so an entry shown with nothing written is warned about once; `Model::revived` is gone |
| `vault/files.rs` | `leave`: an entry in `View.revived` keeps its file, as a live one does (B1). A member whose keeper is live or brought back and shows nowhere keeps its file instead of falling through to `remove` (B1). `keep_lost(id, beside)`, called by the member branch against the keeper and by the `Trashed` and `Deleted` arms against the entry itself, after `confirm`: a file with no document whose record `attachments::lost` against `beside`'s `blob` becomes a copy, or stays where it is when the vault cannot write (B2). `restores` asks for another pass when it took back a file held as bytes, so E34's check sees it in the same step (N3) |
| `vault/attachments.rs` | `copy_rows(m, id, beside)` places the copy at `beside`'s view path when it is visible, as before; otherwise in the folder `beside`'s `parent` register names (through `view.folder_into`), under `conflict_name` of its `name` register, at the root when that chain does not resolve here (`path_in`). `taken` is the names of the visible entries in that folder. `copies` is unchanged: the visible entries |
| `vault/ops.rs` | `overwrite_entry`: the commit that writes the `blob` also writes `state ["live"]` when the entry's `state` is not `live` (B3). `merge_before_delete`: `delete` and `delete_folder` merge the file of an entry with no document first (`outside::merge_file`, then the after-change step when it changed), and read the entry again for its `gone` (N2). A file that cannot be read fails the delete, a folder's included, before anything is deleted: going on would only move the error to the after-change step, which confirms the file before it trashes or removes it |
| `vault/outside.rs` | `bytes_changed`: the same `live` with the `blob` (B3); its E22 (b) writes the `blob` register's hash as `gone`, else the record's |
| `vault/scan.rs` | `gone_here`: for an entry with no document, the `blob` register's hash, else the record's |
| `vault/testkit.rs` | `probe(what)` and `probes()`: per-thread counts of the rare paths above, read by the random runs' statistics; called under `#[cfg(test)]` only |
| `api/error.rs` | `Resurrected`'s doc: an attachment changed while it was deleted comes back too |

### Crash windows

| Window | What happens |
|---|---|
| The changer, between its storage write and the `Write` row's end (`write_file`) | Recovery at open, before the after-change step, merges the file as an outside change of the old bytes, which writes the `blob`; the step then computes the view with it. A delete received before the crash cannot be of the entry the write changed: `write_file` holds the lock, and a deleted entry is not visible, so a write after the delete makes a new entry |
| The changer, whose change is an outside change not merged when the delete arrives | `leave` confirms the file first: the stat differs, the change is merged (`bytes_changed` writes the `blob`), and the pass runs again with the entry back in the view. A crash before that merge's commit changes nothing; at open the after-change step, which runs before the scan, does the same |
| The disk side's copy (E34b, E34c) | One commit: the copy's entry and its `blob`, the record moved from the original to the copy. A crash before it: the next after-change step decides again. After it: the original has no record, so nothing trashes or removes the file, and files following the view move it to the copy's path through the op log (`Rename`), recovered as any move |
| The resurrection, decided and not written yet | The view keeps the entry on every device from the vault document alone, so no file is removed while the `live` write waits for its jitter; a crash before the write means the next open computes it again and arms the task again |
| The deleter, between its delete's commit and the removal of its own file | At open, the after-change step removes it when the entry is still deleted, or keeps it, as stale bytes in `seen` until P4-09's fetch, when a change came in meanwhile |
| A `Remove` row in flight | Recovery at open runs before any remote update is applied, so the removal it completes was decided on the state the device still has; mid-session, `heal` recovers an open row before the next flow applies anything |

### Random runs

`vault/tests/random.rs` gains attachment changes; permanent deletes of attachments are
`Kind::Delete`'s (one in three is permanent), which now meets attachments often:

| Op | Weight | What it does |
|---|---|---|
| `Kind::AttachWrite` | 5 | On a device: two in three times, when a visible attachment exists, `write_file` onto it with `overwrite: true`, one in four of those with bytes the device wrote earlier for it (an undo); otherwise `write_file` of a new attachment (`p.png` or `q.png`, in the root or a visible folder) with `overwrite: false`, one in four of those at the root with one of two shared byte strings, so that two devices create twins. Other bytes are unique per run (`bin <n>` and `0xFF`, as `OutCreate`'s). An overwrite of a file changed outside and not scanned yet is refused with `changedInStorage`, which the op accepts |
| `Kind::OutAttach` | 2 | On a device with outside writers: overwrite an attachment's file in storage, one in four times with bytes the device wrote earlier for it, else with new unique bytes; merged at once with `check_path` three times in four, else left for a later scan |

The oracle, beside the existing checks. Each attachment version a device writes is
recorded with that device, its entry when known, and a state: `Live` when the call
succeeded, `Lazy` when written outside and left for a scan, `Maybe` when its op crashed or
failed, `Gone` once the same device replaced it (in the app or outside) or removed it
outside. After each op and during the final sync, the run reads every device's snapshot
and records each trashed or deleted entry's `gone`, the two kinds apart. At the end, every `Live` or
`Lazy` version must be the bytes of one of its device's visible files, unless:

- its device's `blob` register of its entry, of that entry's keeper, or of a conflict copy
  made of it named it in the `seen` of another hash after the write (a change that saw it
  replaced it; the `seen` at the end is not enough, since a change back to it puts its
  hash in its own `seen`);
- a permanent delete of one of those entries named it as `gone`, and its device saw the
  delete after the write (each poll notes when a device's `state` register first holds a
  `gone`, and each version when it was written; the final sync polls after each step, so a
  state held only between two steps counts): bytes written on an entry the device already
  held as deleted, one its view brought back, must stay (B3);
- a delete to the trash named it, its device saw the delete after the write, and the
  bytes are in that device's `.trash/`;
- for twins (bytes added more than once), Known limit 19 of the note: a member's file
  removed under a trashed keeper whose bytes are in some `.trash/`. (Known limit 20, a
  twin's file in its device's `.trash/` under a trash that named those bytes, was excused
  here too until P1-02n fixed it; see below.)

A write that returns an error but whose bytes the entry's register names was committed
(its entry may have left the view after it), and counts as `Live`.

A version written outside learns its entry at a poll, and also when its device restarts,
since the open scans the file (P1-02t). Before that, a delete for good right after a
restart did not excuse the bytes: `outside_file_deleted_right_after_a_restart`, the shrunk
case of strict run 19474 under P1-02p's first restart check.

Three checks do not mirror the code and read none of the excuses above: no version
written once is the `blob` of two visible entries; every conflict copy's file holds bytes
its device wrote; and every attachment shown has its bytes in a visible file of some
device (the advisor's second review, point 3), unless they went for good: a permanent
delete of the entry named them (a restore of a deleted entry, or Known limit 21), or the
user removed or overwrote them outside the app. Each excuse is counted in the statistics. The harness has no
fetch (P4-09), so the existing check that a visible attachment's file holds the register's
hash is relaxed to "the register's hash or one in its `seen`": a device keeps the version
it had until the fetch. A file whose hash is neither is a lost record the after-change
step should have copied, and still fails.

Statistics count the outcomes of the oracle and the core's rare paths (`testkit::probe`).
A run of at least 10,000 asserts that the resurrection of an attachment happened, written
back and not, and so did the copy of a trashed or deleted entry, a member's copy, and
versions excused by a permanent delete and by the trash. On the code before the fix, 80 of
3,000 runs failed the oracle; shrunk cases are replayed as tests (E34a for good, to the
trash, through `delete_folder` and through an outside delete, and N2), with E34b and E34c
cases the statistics found on the fixed code, each checked to take its path. B1 and B3
have hand-made cases (`attachment_brought_back_in_a_folder_not_arrived`: a move into a
folder that a foreign send leaves out, and `attachment_change_back_before_its_live_write`:
a change back to the deleted bytes before the `live` write); each fails "lost" with its fix
taken out. The 10,000 runs on the final oracle found Known limit 21 (two permanent deletes,
one before the change), replayed as `attachment_two_deletes_one_before_the_change`, and
the strict runs a false failure of the oracle's `seen` excuse, replayed as
`attachment_change_back_on_another_device`.

Weights change the cases every seed generates; the replayed regression cases are literal
op lists, whose kinds keep their meaning.

### Tests

`vault/tests/attachments.rs`, on devices from `plot_on` (a file with `H0` under one id on
each):

| Test | Checks |
|---|---|
| `e34a_a_permanent_delete_racing_a_change_keeps_the_changed_bytes` | The row's "Done when". A writes `H1` with `write_file`; B deletes, for good and to the trash; delivered both at once, A first, or B first. On both: `plot.png` visible with `blob [H1, .., [H0]]` and `state ["live"]` written; A's `plot.png` holds `H1`; B has no file, or its `H0` back from `.trash/`. Each device whose view brought the entry back warned `resurrected` once. Fails before the fix: A removes `H1` |
| `e34a_an_outside_change_not_merged_brings_it_back` | A's `H1` written outside and not scanned when B's delete arrives: merged before the file would be removed; the entry comes back with `H1` on A |
| `e34a_a_delete_that_saw_the_change_stands` | B had `H1` before deleting: `gone` is `H1`, the entry stays deleted on both, A removes its file, no `resurrected` |
| `e34a_an_undo_before_the_live_write_keeps_the_entry` | B3: B's delete reaches A (no settle), A saves `H0` again before the repair task: `state ["live"]` with `blob [H0, .., [H1, H0]]`, the entry and A's file stay |
| `e34a_a_change_whose_folder_has_not_arrived_keeps_its_file` | B1: three devices; C makes `Pics`, B moves `plot.png` into it and deletes it, A changes it and gets B's updates without C's folder: hidden, in `revived`, A keeps `H1`; then `Pics/plot.png` with `H1` |
| `e34d_a_delete_that_arrives_before_the_change_it_saw` | N1: three devices, both winners over seeds. C saved `H2` and gets B's delete (which saw A's `H1`) first: shown, `state` still `["deleted", H1]`, one warning. When `H1` wins, the delete stands and C keeps `H2` as a copy; when `H2` wins, it stays shown and A keeps `H1` as a copy |
| `e34b_a_change_that_lost_to_the_deleted_change_keeps_its_bytes` | B2 and N3: both modes, both winners over seeds. B wins: deleted or trashed, A's `H1` in `plot (conflict 2026-12-02).png`. A wins: shown, not written (`H2` not in `seen`); after a trash, B's `H2` comes back from `.trash/` and becomes B's copy. Fails before the fix |
| `bytes_taken_back_from_the_trash_are_checked_at_once` | N3: in the step that takes `H2` back from `.trash/`, B makes its copy |
| `a_copy_of_a_deleted_entry_brings_its_folder_back` | E34b in a folder `x` B deletes with `delete_folder`: A's copy is `x/plot (conflict 2026-12-02).png`, and `x` shows again on both (E12) |
| `e34c_a_twin_members_bytes_survive_its_keepers_delete` | E35's merge written by A; A deletes the keeper for good; B changes its member to `H2` before it hears of either: B holds `H2` in `img (conflict 2026-12-02).png` at the root. Fails before the fix |
| `a_delete_over_an_outside_change_not_scanned_stands` | N2, both modes: `gone` is the outside bytes, no `resurrected`, the file is removed or trashed |
| `a_stale_device_deletes_the_version_its_register_names` | A writes `H1`; B gets the register and keeps `H0` (no fetch); B deletes in the app, or its file goes outside and a scan finds it: `gone` is `H1`, the delete stands on both. Before the fix of `gone_here`, the outside delete came back at once |
| `e22b_over_stale_bytes_and_racing_a_change` | Q6: E22 (b) on a stale device names the register's hash and stays trashed; E22 (b) racing A's change brings the old entry back at `old.md` and renames the new note `old 1.md`, with `collisionRenamed` |
| `crash_sweep_delete_racing_an_attachment_change` | `crash_sweep_by` on A applying B's delete: after every crash point and a restart, A shows `plot.png` with `H1` and no op-log row is left |
| `crash_sweep_copy_of_a_deleted_entry` | The same for E34b on a seed where B's write wins: `H1` is in one of A's files after every crash, at the end in the copy |

`model::view` unit tests: `a_byte_entry_changed_since_its_delete_comes_back` (both delete
modes, the gate written or not, a delete that names the register's hash, a `gone` that is
not a hash, a member, a note) and `a_byte_entry_brought_back_in_a_folder_not_arrived`.

Each test was run against the code with its fix taken out, one fix at a time (the rule,
B1, B2, B3, N2, N3, the gate, `gone_here`, E22 (b)'s `gone`, and the copy's placement),
and fails there.

### Changes to other files

| File | Change |
|---|---|
| `docs/design/document-model.md` | Decision 11, the `state` register's `gone`, The view's resurrection paragraph and its written-back list, the deletion table and the paragraph after it, Attachments rules 3 and 6, E34a to E34d, Known limit 15 removed, Known limits 18 to 21, the P1-02c, P4-02 and P4-09 requirement rows, [Changes made by P1-02h](document-model.md#changes-made-by-p1-02h), [Advisor review (P1-02h)](document-model.md#advisor-review-p1-02h) and [Advisor review 2 (P1-02h)](document-model.md#advisor-review-2-p1-02h) |
| `docs/design/core-api.md` | `resurrected`: also an attachment changed while it was deleted, and when it repeats; `delete` and `delete_folder` merge an outside change first, and fail on a file that cannot be read |
| `docs/plan/tasks-v1.md` | P1-02h's row names the disk half, E34b and E34c; P4-09's row decides whether a stale device may delete for good or overwrite before it fetches; P4-02's row keeps no purge from taking an entry brought back by a change for deleted. The issue bodies of #225, #82 and #73 are prepared for the owner, not applied |

### Checks

```sh
cargo test -p robsidian-core --lib -- vault::tests::attachments model::view vault::tests::random::attachment
cargo test -p robsidian-core --lib
ROBSIDIAN_PROP_RUNS=10000 cargo test --release -p robsidian-core --lib random_runs_converge
ROBSIDIAN_PROP_STRICT=1 ROBSIDIAN_PROP_RUNS=20000 ROBSIDIAN_PROP_START=0 cargo test --release -p robsidian-core --lib random_runs_converge
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown
```

All pass but the strict runs, where runs 16164 and 19564 fail, strict or not, on the core
before P1-02h too (checked). The attachment ops change the case each seed makes, and these
two are note cases outside this row: I4 on a CRLF file after a lazy outside edit (16164),
and a marker doubled when a trashed note edited on another device comes back while a new
note takes its path (19564). Both are left to a later row; the row's "Done when" asks for
the 10,000 runs, which pass.

### Questions for the advisor

Answered by the review ([Advisor review (P1-02h)](document-model.md#advisor-review-p1-02h)):
1. `gone` is the register's hash: agreed, with N4's wording.
2. The write: kept, with B3 and the gate of N1.
3. A copy goes in the folder the `parent` register names: agreed.
4. E34b and E34c: within the row.
5. A member's bytes become a copy: kept.
6. E22 (b) racing a change: acceptable; the test asserts `collisionRenamed`.
7. The oracle: strengthened as asked.

The advisor approved the code with nothing blocking; its eight points and what was
done are in [Advisor review 2 (P1-02h)](document-model.md#advisor-review-2-p1-02h).

## Join matching: notes from one template (P1-02i)

Row P1-02i ([#226](https://github.com/radumarias/robsidian/issues/226)). It needs P1-02d,
merged.

> **Done when** (docs/plan/tasks-v1.md): A unit test of two template notes under
> different names on two devices joins them as two notes, the join examples E27 to E33
> still pass, and Known limit 17 is gone from the note.

The design is steps 3 and 5 of the note's [Matching](document-model.md#matching), the
[first path](document-model.md#words-used-here),
[Why step 3 compares first paths](document-model.md#why-step-3-compares-first-paths), E32b
to E32d, Known limits 14, 22 and 23, and
[Changes made by P1-02i](document-model.md#changes-made-by-p1-02i). This section was
written for the advisor's review before the code and revised after it
([Plan review](#plan-review-p1-02i)) and after the review of the code
([Code review](#code-review-p1-02i)).

### The rule

Step 3 keeps its pairs (the same non-null genesis, the only one with it on each side,
among the visible notes with a document that step 2 left), and drops a pair when both
notes' first paths are known and their keys differ. A first path is known when:

1. the file's `name` and `parent` registers have `base` 0; their `rev` is the file's
   birth;
2. no folder its `parent` register names, followed through each folder's own `parent`
   register to the root whatever the folders' states (the chain `view::path_in`
   follows), has a `name` or `parent` with `base` above 0 and a `rev` at or above that
   birth; a folder not in the snapshot, or a chain that does not end, makes it unknown;
3. and the view shows the file at exactly (not by key) the path `view::path_in` gives
   from those registers. `first_path` returns that path.

Point 2 goes beyond the row's suggestion: a folder renamed above a note moves it without
touching the note's registers (E32c). Its `rev` bound is the advisor's point 3: a folder
renamed before the note was made did not move it. Point 3 makes a repair count whether or
not it is written: a clash rename or a cycle break the view decided moves the file in the
view only until it is written, and then its `base` counts in point 1 or 2; a folder
merge, written or not, shows the file under the keeper folder's path, which point 3
compares. Repairs count as users' writes do.

A dropped pair is two unmatched notes, and the existing steps place them: the local note
is a new shared entry with its own id (step 5, `LocalPlan::Kept`), and the shared one is
open to step 6, which can match a local tombstone to it by path and genesis (E32d), and is
otherwise written on the joiner as any unmatched shared file.

Step 5 (the advisor's blocking point): a local note it adds whose first path the joiner
does not know, among those step 3 could read (a document and a non-null genesis), is
inserted with `base` 1 on the register the joiner changed: `name` when the local `name`
has `base` above 0, `parent` when the local `parent` has, and `parent` when neither has
(a folder above it, a repair or the view moved it). The other register keeps `base` 0, so
that step 3's registers still write a later joiner's rename or move onto it (the second
review's blocking point). Folders and other entries are inserted as before.

### In the code

| Where | Change |
|---|---|
| `model/join.rs` | `first_path(s: &Snapshot, view: &View, id: FileId) -> Option<VaultPath>`: points 1 to 3, the chain walked at most `s.folders.len() + 1` steps. `Planner::created_apart(l, s)`: `first_path` of the local note (local snapshot and view) and of the shared one (shared snapshot and `sview`) both `Some` with different `key()`; `match_files` keeps a unique genesis pair unless it holds. `Planner::first_path_marks(l) -> (u64, u64)`: for a note with a document and a genesis whose local `first_path` is `None`, the `base` of its `name` and `parent` as step 5 above gives it, else `(0, 0)`; step 5 writes `Reg::user(name, R, name_base)` and `Reg::user(parent, R, parent_base)`. `registers` runs only for the pairs kept, and step 6 reads what is left |
| `vault/tests/join.rs` | The device tests below, and the random joins' model |

No change to persistence, the API or the editor. The vault document gains no field: one
create in it can carry `base` 1, which only the twin merge's `base` 0 test and step 3 read.

### Crash windows

| Window | What happens |
|---|---|
| A rename or move in the provisional vault, between its commit and its file move | Its registers commit with its op-log rows before any file moves, and recovery at open finishes the moves. So no file is at a new path while its registers hold the old one, and a rename made in the app is never read as a template's note |
| The join, before its commit | Nothing is stored. The join runs again from the start on the same provisional state and the shared state as downloaded; `plan_join` is pure, so it keeps and drops the same pairs and marks the same notes |
| The join, after its commit | The local note of a dropped pair is a new shared entry, inserted with its mark in the plan's one vault update, and its file is already at its path; nothing moves. Step 3 does not run again |
| A repair decided by the view and not written when the join plans, on either side | Point 3: the first path is unknown before the write and after it, so the plan is the same either way |

### Tests

| Test | Checks |
|---|---|
| `e32b_two_notes_from_one_template_stay_two` | The row's "Done when". A imports `Meeting Ana.md` and B `Meeting Bob.md`, one template text; unedited, and with a line added on each. B joins: no alias, no rule, no `FileIdReplaced`, B's id unchanged; after converging, both devices show both paths, each with its own text, and both entries carry the template's genesis. Fails with the rule taken out |
| `e32c_a_folder_renamed_on_one_side_still_matches` | A renames `Projects` to `Work` before attaching; and B instead. B's id is an alias of A's, R0, one note: at `Work/Ideas.md`, or at `Projects/Ideas.md` when B renamed; both folders show on both (Known limit 23). Fails with point 2 taken out |
| `e32d_a_rename_outside_read_as_delete_and_create` | On B, unedited: step 6 trashes A's `Ideas.md`, one note at `Ideas 2025.md`, B's new id kept; on B with A's edit: both names, A's edit kept; on A: both names, B's id kept; on A with both edited: two notes, each with its own edit |
| `a_later_joiner_still_reads_the_first_joiners_rename` | The blocking point. A attaches without the note; B renamed the note, or the folder above it (also into a folder A had), and joins: no alias, and the shared entry's `name` or `parent` has `base` above 0; C and D hold the note unrenamed and join after it: each id is an alias of B's, and after exchanges among all four every device shows one note at B's path. The note and folder variants also run in the order C, B, D: B's and D's ids are aliases of C's, one note, at B's path for the note and at C's for the folder (Known limit 23). Fails with step 5's mark taken out, and the folder runs with point 2 taken out |
| `a_later_joiners_rename_is_kept_over_the_first_joiners_move` | The second review's blocking point. B renamed the folder above the note (`Projects` to `Work`), or moved the note into `Work`, and joins; C renamed the note to `Plan.md` and joins: C's id is an alias of B's, the shared `name` is `Plan.md` above `base` 0, and every device shows one note at `Work/Plan.md`. Fails with the mark always on `name` |
| E27 to E33, E32 and E32a included, the mixed fixture's rescan and crash sweep, two joiners | Unchanged, and pass |
| `model::join` unit test `step_3_keeps_apart_notes_created_at_two_paths` | One pair at a time: both at known first paths with different names, apart (`Kept`, no rule); renamed here, renamed there, moved there, matched; a folder above renamed there, and moved here, after the note, matched; a folder above renamed before the note, apart; a clash the view renames, not written, matched under `CaseMode::Key` and apart under `Exact`; a note under a folder merged into one named in another case, matched under `Key` and apart under `Exact`; first paths equal by key while step 2's key match was ambiguous, matched. Fails with the rule, point 2, the `rev` bound, or point 3 taken out |
| `model::join` unit test `step_5_keeps_a_first_path_unknown` | Step 5's `base` on `name` and `parent`: `name` for a note renamed here, also under a folder renamed after it; `parent` for a note moved here, and for one under a folder renamed after it; both for a note renamed and moved; none for a note at its first path, one under a folder renamed before it, and an empty note. Fails with the mark taken out, with it always on `name`, or with the `rev` bound taken out |
| `join_random_runs` | The advisor's Q6. Each side keeps its own record: each note's first text, and whether it was renamed (the result of `rename`, no longer dropped) or is under a folder renamed after it; `random_side` gains a folder rename (`e` to `f`, from a generator of its own so that the other cases stay as they were) and a note made in the renamed folder after it. The run expects B's alias for each of its visible notes exactly as the record gives it (A's note at the same path; else A's only unmatched note with its first text, when B's is the only one too and either was renamed; else none) and checks both directions against the join's aliases. In a run where neither side renamed, the visible paths after the join are both sides' paths and the copies, less the notes step 6 trashed. Both outcomes, pairs kept apart and pairs matched through a rename, are counted, and 64 runs must reach each (7 and 7). Step 2 is modelled by the exact path, as no two names in the runs are equal by key only; a note a side shows without having recorded it (made anew by an outside change) is recorded as made where it is, with the first text the device stored. In a quarter of the runs a third device C, with a history from its own generator, joins once A and B agree: its aliases are expected as above against the shared vault as the test saw it (A's notes B matched nothing into and the notes B added keep their records; a note B matched into A's and a copy are not checked), and the three devices must agree with every marker once and each device's attachment bytes kept. Fails with the rule taken out in 64 runs, and with point 2, the `rev` bound or step 5's mark taken out in 2,000 |

Each fix was taken out alone (the rule, point 2, the `rev` bound, point 3, step 5's mark,
and the mark put always on `name`), and the tests named above fail without it.

### Changes to other files

| File | Change |
|---|---|
| `docs/design/document-model.md` | Decision 9, the first path in [Words used here](document-model.md#words-used-here), the meaning of `base` and rule 6 of the vault document, Matching steps 3 and 5, [Why step 3 compares first paths](document-model.md#why-step-3-compares-first-paths) with its crash windows, E32b to E32d, Known limit 14, Known limit 17 removed, Known limits 22 and 23, the P2-04 requirement row, [Changes made by P1-02i](document-model.md#changes-made-by-p1-02i), [Advisor review (P1-02i)](document-model.md#advisor-review-p1-02i), [Advisor review 2 (P1-02i)](document-model.md#advisor-review-2-p1-02i), and S2 of the P1-02d review |
| `docs/plan/tasks-v1.md` | Nothing: the row's work and check are as written. P2-04's row and a row for Known limit 23 are filed apart from this branch |

### Checks

```sh
cargo test -p robsidian-core --lib -- vault::tests::join model::join
ROBSIDIAN_JOIN_RUNS=2000 cargo test --release -p robsidian-core --lib join_random_runs
cargo test -p robsidian-core --lib
ROBSIDIAN_PROP_RUNS=10000 cargo test --release -p robsidian-core --lib random_runs_converge
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown
```

All pass: the join and pure tests (38), the 2,000 random joins in release (every rule;
267 pairs kept apart, 238 matched through a rename; 491 runs with a third device, 4 of
its notes matched through step 5's mark), `cargo test --lib` (421 passed, 4 ignored, on
`main` with P1-02j), the 10,000 random runs in release, `cargo fmt --check`, clippy and
the wasm32 build.

### Plan review (P1-02i)

The advisor's review of the plan, and what was done about each point, is the note's
[Advisor review (P1-02i)](document-model.md#advisor-review-p1-02i): the blocking point
(step 5's mark, and the three-device test), the comparison made exact, the scale of what
the rule gives up, the folder's `rev` bound, the split folder of Known limit 23, the
joiner's case mode, and the random joins' model. The questions this section asked were
answered there: the rule is agreed with the blocking point; repairs count as moves;
renames outside the app read as a delete and a create are acceptable; Known limit 22 is
acceptable for v1; Known limit 23 is recorded, and its row is filed apart.

### Code review (P1-02i)

The advisor's review of the code, and what was done about each point, is the note's
[Advisor review 2 (P1-02i)](document-model.md#advisor-review-2-p1-02i): the blocking point
(step 5 marks only the register the joiner changed, with a test of both reproductions), a
fourth joiner and the order C, B, D in the three-device test, the cost of a marked entry
in a clash, and the random joins' oracle with a third device in a quarter of the runs.

## Twin attachment in the trash (P1-02n)

Known limit 20 of the note, fixed as the note's
[Changes made by P1-02n](document-model.md#changes-made-by-p1-02n) says. Of the row's two
fixes, the member takes its file back: writing the mark in the trashing transaction
misses a trash made on a device that does not hold the member, and one that arrives
before the repair task writes the mark.

- `vault/files.rs`: `give_back`, called by `leave` for a trashed or deleted entry once
  its file is confirmed unchanged, before `keep_lost`. When the entry is an attachment
  and the visible entry at its file's path is another attachment with no record here
  whose `blob` hash is the record's hash, the record moves to it (`DeleteFile`,
  `PutFile`, one commit) and the file stays. Probe: "member takes its file back from a
  trashed or deleted keeper".
- Test: `a_twin_takes_its_file_back_from_a_keeper_trashed_before_the_mark` (trash and
  delete for good): B's file stood for A's keeper, A trashes it before B writes the mark,
  and B's file stays at `img.png`. It fails without the fix (`img.png` empty on B).
- Random runs: both Known-limit-20 excuses are removed (the version in a trash, and the
  attachment shown with its bytes in a trash).
- Nothing changes in the vault document or its schema, and nothing in `ops.rs`, so the
  change stays apart from P1-02l's deletes.

## Attachment deletes, every `gone` kept (P1-02l)

Row P1-02l ([#232](https://github.com/radumarias/robsidian/issues/232)), now "Deletes, every
`gone` kept". It needs P1-02h, merged.

> **Done when** (docs/plan/tasks-v1.md, as amended by this row): Three-device unit tests
> for two deletes with each winner and for a delete racing a written resurrection pass,
> for attachments and for notes, pass, the random runs' Known-limit-21 excuse is removed
> and they pass, and Known limit 21 is gone from the note.

The design is [Changes made by P1-02l](document-model.md#changes-made-by-p1-02l). This
section was written for the advisor's review before the code and revised after it
([Advisor review (P1-02l)](document-model.md#advisor-review-p1-02l)): B1 (settled only on
proven descent), N1 to N8, and the note side as a stated row change (Q1).

### The rule

An entry's deletes are the `del:<client>` keys of its entry, plus its `state` register
when that holds a format-2 delete. Each delete names what it deleted: a note's state
vector, or an entry's version (`gone` the hash, and `seen`). The view reads each one:

| Delete | Applies when | Settled when |
|---|---|---|
| Of an entry held as bytes, with `seen` | The `blob` register's hash is `gone` and its `seen` is the delete's `seen` | Let `d` be `gone` followed by the delete's `seen`, with repeats next to each other dropped. Some `i` with `blob.seen[i] == gone` has `blob.seen[i..]` equal to the start of `d`, and either as long as `d` or `blob.seen` is cut (8 long). Every `i` is tried |
| Of an entry held as bytes, format 2 (no `seen`) | The `blob` register's hash is `gone` (P1-02h's rule) | `gone` is in the `blob`'s `seen` (P1-02h's `final_return`) |
| Of a note | This device's document has no item past `gone`, the `rw` ranges of the note and its group left out | When it does not apply |
| Of an entry with no `blob` and no document here | Always | Never |

An entry is hidden while some delete applies (`View.dead`, with its mode: for good when one
of those is for good, else trashed). When none applies it is in `View.revived` and counts
as live. The settled deletes are removed by `Repair::Undelete(id, keys)`, whether or not
the entry comes back. A twin group's member is still not read.

Who removes which deletes, in the transaction of its own write:

| Write | Removes | Adds |
|---|---|---|
| A delete (`delete`, `delete_folder`, the scan's outside delete, E22 (b) in `write_file` and in an outside change, the join's trash of a shared note at its genesis, the undo of a failed create, op-log recovery) | The deletes it covers (`FileRec::covered_by`): one with its own `gone` and `seen`; for bytes, those that name the version the register holds or that it settles; for a note, those whose `gone` its `gone` contains (`covers_except` with no exceptions) | `del:<own client>`, always inserted (N3) |
| A restore | Every delete it sees (`restore_file`) | Nothing |
| A change of bytes (`overwrite_entry`, `bytes_changed`) | The deletes its new version settles (`settle`) | Nothing |
| The repair task | The settled deletes (`Repair::Undelete`) | Nothing |

Removing the format-2 delete writes `state ["live"]` with `try_update`; removing a `del:`
key is `MapRef::remove`, which writes nothing when the key is gone already. `undelete`
returns whether it wrote (N4). "Own client" is the client id of the vault document the
transaction writes (`txn.doc().client_id()`).

### In the code

| Where | Change |
|---|---|
| `model/vaultdoc.rs` | `FORMAT` 3. `DelKey { State, Client(u64) }`, `Delete { permanent, gone, seen }` with `names`, `settled_by`, `of_bytes` (hash and `seen` from one register, N5). `FileRec.state` became `FileRec.deletes`; `has_deletes`, `covered_by`, `settled_by`, and `state()` for tests. `VaultDoc::delete_file`, `undelete`, `restore_file`, `settle`; `set_file_state` is gone. `insert_file` writes `state ["live"]` and, in tests only, the entry's `del:` keys (N7). `Repair::Undelete(FileId, Vec<DelKey>)` (N8). A `del:` key whose suffix is not a number, or whose value does not decode, is not a delete |
| `model/client.rs` | `sv_of`: a `gone` read as a state vector only when it is one. `StateVector::decode_v1` asserts client ids below 2^53 in debug builds, and a note's `gone` is a hash when its device had no document |
| `model/view.rs` | `applies` and `settled` per delete; `LocalFacts.past_gone` is a set of `(FileId, DelKey)`; `View.dead`. `brought_back` and `final_return` are gone |
| `vault/after.rs` | `compute_view` asks `outside::past_gone` per delete. The keeper check after a twin merge reads `View.dead` (N2) |
| `vault/outside.rs` | `past_gone` for one `gone`. `bytes_changed` settles instead of writing `live`; its E22 (b) uses `delete_file` |
| `vault/ops.rs` | `gone_of` returns the `Delete`. `delete`, `delete_folder`, `overwrite_entry` and the failed create write through `delete_file` and `settle`. `restore` answers `NotFound` unless `View.dead` holds the entry (N2) |
| `vault/scan.rs`, `vault/oplog.rs`, `model/join.rs` | Their deletes go through `delete_file`. Op-log recovery reads `revived` for a live entry (N2). Join's `past_gone` over shared tombstones is per delete, and its local tombstones leave out an entry its view brought back (N2) |
| `vault/files.rs` | `leave` takes trash or remove from `View.dead`; a keeper is live when it has no delete or is in `revived` |
| `vault/testkit.rs` probes | `change of bytes settles a delete`, `settled delete taken away while another hides the entry`, `delete of an entry brought back` |

### Crash windows

None is new. Each write above is the one transaction it was before, with key removals in
place of a register write. A crash before it leaves the deletes as they were; the next
after-change step decides again, and the repair task removes settled deletes again.

### Random runs

`World::poll` notes every delete each device holds, by key: `gone_seen` and
`trashed_gones` take each delete's `gone`, and a key taken away and written again is a new
delete. The excuse "shown after a permanent delete named its bytes (or limit 21)" became
"shown after a restore over a delete for good of its bytes": it holds only for an entry (or
its keeper) that a `Restore` op restored while the restoring device held a delete for good
of it naming those bytes. The generator is unchanged.

`attachment_two_deletes_one_before_the_change` keeps its op list and now asserts that
the entry stays deleted, with no excuse counted, and that d2's delete is settled and taken
away while d0's hides the entry. `attachment_change_back_before_its_live_write` now
reaches "change of bytes settles a delete". A run of 10,000 must also reach "settled
delete taken away while another hides the entry" and "delete of an entry brought back".

### Tests

`vault/tests/deletes.rs`, three devices from `plot_on` (`H0` on each) or `note_on`:

| Test | Checks |
|---|---|
| `kl21_two_deletes_each_winner` | Done when. A writes `H1`; B, with only `H0`, deletes (for good, then to the trash); C gets `H1` and deletes it for good. Both delivery orders, and seeds that put B's and C's client ids both ways round: hidden on all three, deleted for good, only C's key left |
| `kl21_a_delete_racing_a_written_resurrection` | Done when. C takes B's delete away; A, which has B's delete and not C's write, sees the entry back and deletes it. Both client-id orders: hidden, only A's key left |
| `kl21_a_change_back_racing_a_delete` | C, with A's `H1` and not B's delete, writes `H0` again, with C's resurrection written before or after: live with `H0` everywhere, no delete left |
| `kl21_a_delete_of_a_change_back_arriving_first_stands` | B1: A's `H1` reaches C, A's later `H0` reaches B, B deletes; C gets B's commit alone (a state diff would carry A's delete set, which takes `H1` away on C): shown, delete kept; then hidden everywhere. Fails with the first plan's "settled" |
| `a_delete_over_one_waiting_for_its_change_keeps_it` | E34d plus C's own delete: both kept; hidden whichever write wins, over seeds that give both |
| `a_trash_and_a_delete_for_good_at_once` | Both kept, deleted for good on both |
| `a_restore_racing_a_delete` | C's delete, unseen by A's restore, stands |
| `two_note_deletes_one_before_an_edit` | Done when, notes: hidden, only C's key left, both client-id orders |
| `a_note_delete_racing_its_resurrection` | Done when, notes: hidden, only A's key left, both client-id orders |

`model::view`: `a_delete_applies_to_its_version_and_settles_only_on_proven_descent` (B1's
property over 300 random version trees of depth at most 7, where no `seen` is cut, and a
chain cut at eight), `a_delete_of_a_change_back_not_here_yet_is_not_settled`,
`two_deletes_each_read_on_its_own`, `a_notes_deletes_each_read_on_its_own`; the two B1 tests
fail with the first plan's "settled" (checked). `model::vaultdoc`:
`a_removal_keeps_a_new_delete_of_the_same_client` (both orders, an equal value too),
`deletes_round_trip_and_a_bad_one_is_none` (a `del:` key not in the form `del_key`
writes, such as `del:09`, is not read), `a_format_2_delete_is_read_and_taken_away`.
`model::client`: `sv_of_reads_only_a_state_vector`.
At depth 8 with hashes that repeat, a `seen` of exactly eight that is not cut cannot be told
from one that is: that is the repeat rule 6 accepts, so the property stops at depth 7.

### Changes to other files

| File | Change |
|---|---|
| `docs/design/document-model.md` | Decision 11, the vault document's shape (`meta.format` 3, `state`, `del:<client>`), rules 4 and 5, The view's resurrection and repair paragraphs, the operations table, the deletion table and the paragraph after it, Attachments rule 6, E7 and E34a to E34d, Known limit 21 removed and Known limit 22 added, the P1-02c and P4-02 requirement rows, [Changes made by P1-02l](document-model.md#changes-made-by-p1-02l) and [Advisor review (P1-02l)](document-model.md#advisor-review-p1-02l) |
| `docs/design/core-api.md` | `resurrected`: repeats while a delete is not taken away, Known limit 25 included |
| `docs/plan/tasks-v1.md` | P1-02l's row: "Deletes, every `gone` kept", notes in its work and "Done when" (Q1). P4-02's row: an entry is a tombstone only while one of its deletes applies. The issue texts for #232 and #73 are prepared for the owner, not applied |

### Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p robsidian-core --lib
ROBSIDIAN_PROP_RUNS=10000 cargo test --release -p robsidian-core --lib random_runs_converge
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown
```

All pass, after the merge of main with P1-02i, P1-02k, P1-02m and P1-02n: 443 lib tests
pass and 4 are ignored. The 10,000 runs fail none and need no excuse but the narrowed one
(counted 76 times) and main's bytes removed outside (65); they reach a settled delete taken
away while another hides the entry 536 times, a delete of an entry brought back 20 times,
the resurrection of an attachment 641 times, 129 of them shown and not written back, and
an absent `state` 110 times, a folder's: a file's `state` is not replaced any more.

### Questions for the advisor

Answered by the review ([Advisor review (P1-02l)](document-model.md#advisor-review-p1-02l)):
1. Notes: fixed here as a stated row change, change 8 only.
2. Hash and `seen` for "applies"; the chain for "settled", made strict by B1.
3. Removal by key: sound.
4. The asymmetry of a delete and a restore: right.
5. For good wins when one applies.
6. A settled delete is taken away at once.
7. A format-2 delete read in place.
8. A `del:` value that does not decode is not a delete.
9. The narrowed excuse is enough.

## First paths in the vault document (P1-02s)

Row P1-02s ([#246](https://github.com/radumarias/robsidian/issues/246)). It needs P1-02i
and P1-02l, both merged.

> **Done when** (docs/plan/tasks-v1.md): Unit tests of two notes from one template under
> different names, one of them renamed, moved, under a folder renamed after it was made,
> or added by an earlier joiner after a rename, join as two notes; E32, E32a and E32c
> still match a note with its own renamed copy; a format-3 vault opens and joins; and
> Known limit 22 is gone from the note.

The design is [Changes made by P1-02s](document-model.md#changes-made-by-p1-02s). This
section was written for the advisor's review before the code and revised after it
([Advisor review (P1-02s)](document-model.md#advisor-review-p1-02s)): N1 to N7, and the
answers to the eight questions.

### The rule

A note entry with a non-null `genesis` carries `first`: the path it was created at, one
`Any::String`, inserted with the entry and never written again. Step 3 reads a note's first
path as its `first` when it decodes to a `VaultPath`, else by P1-02i's `first_path` from
the registers and the view. A pair with the same genesis, each the only one with it among
the unmatched notes of its side, is kept apart when both first paths are known and their
keys differ; otherwise it is matched, and step 3's registers run as before.

Step 5 inserts each unmatched local note with a genesis with `first` set to the local
note's first path as step 3 reads it, whatever its form (N4). Its `base` on `name` is 1
when the local `name` has `base` above 0; on `parent` when the local `parent` has; and,
only when no first path is known (so no `first` is written), on `parent` when neither has,
as P1-02i does.

### In the code

| Where | Change |
|---|---|
| `model/vaultdoc.rs` | `FORMAT` 4. `const FIRST: &str = "first"`. `FileRec.first: Option<VaultPath>`. `insert_file` writes `("first", Any::String)` when it is `Some`, with a debug assertion that it is only on a note with a genesis. `decode_file` reads it: absent, not a string, or not a valid `VaultPath` is `None`, and the entry still decodes. No setter. A test-only switch, `write_format_3(on)` for the current thread, makes `ensure_format` write 3 and `insert_file` leave `first` out, so that tests can make a format-3 vault |
| `model/join.rs` | `first_of(s, view, id)`: `rec.first`, else `first_path`. `created_apart` reads it on both sides. `first_for(l)`: `first_of` the local note for a note with a genesis, whatever its form (N4); step 5's `FileRec` takes it. `first_path_marks` marks the third case only when `first_for` is `None`. A join's note copy takes its own path |
| `vault/ops.rs` | `new_note_rows` sets `first` to `path` when the text has a genesis; `new_note_at` takes the path of the file it takes, a new argument (N3): `at` in `write_file`, `path` in an outside change (`vault/outside.rs`) |
| `vault/scan.rs` | `new_entry` sets `first` to the file's path for a note with a genesis |
| `vault/attachments.rs`, `ops::write_file`'s bytes entry, `model/view.rs` and `model/vaultdoc.rs` test helpers | `first: None` (no genesis) |

No change to the API, events, warnings, the index, persistence or the op log. `first` is
in no output that leaves the core.

### Crash windows

| Window | What happens |
|---|---|
| A create, before or after its commit | `first` is a field of the entry's one insert: present with the entry or absent with it |
| The join, before or after its commit | As P1-02i: the plan is pure, and step 5's `first` is in the plan's one vault update |
| A format-3 vault raised to 4 | The raise writes `meta.format` only. Entries made before it have no `first` and are read by the registers, before and after the raise |

### Tests

| Test | Checks |
|---|---|
| `model::join` `step_3_reads_first_paths` | Done when. Pairs from one template text, each with `first`, kept apart: the local note renamed, moved, under a folder renamed after it, renamed by a written repair; the shared one renamed by the view's repair (storage ignoring case), renamed, or added by an earlier joiner with a `base` 1 mark. Matched: E32, E32a, E32c with the folder renamed on either side, first paths equal by key, and N1's two template notes made at one path and renamed apart. One side without `first` (format 3): an unrenamed pair kept apart, a renamed note on either side matched |
| `model::join` `step_5_copies_the_first_path` | The entry step 5 adds has the local `first`; `base` 1 on `name` for a note renamed here, on `parent` for one moved here; none for one under a folder renamed after it; for format-3 notes, the first path from the registers when known, else none, with P1-02i's marks; an empty note, none |
| `model::vaultdoc` `first_round_trips_and_a_bad_one_is_none` | Written and read back; a number, `"../x.md"`, `""` and a removed key read as `None` with the entry decoded; under `write_format_3`, format 3 and no `first`, raised to 4 by `ensure_format` |
| `vault/tests/join.rs` `template_notes_stay_two_whatever_moved` | Done when. A has `Meeting Ana.md`, B `Meeting Bob.md`, one template text. Variants: B renamed its note to `Plan.md`; B moved it into `Archive/`; B's note in `Projects/`, renamed `Work` after the note was made; A renamed its note instead. B joins: no alias, no rule, B's id kept; both devices show both notes, each with its text |
| `vault/tests/join.rs` `a_template_note_an_earlier_joiner_renamed_stays_apart` | Done when. A has `Other.md`; B has `Meeting Ana.md` renamed `Plan.md` and joins; C has `Meeting Bob.md` and joins: no alias on either join, the shared entry's `first` is `Meeting Ana.md` with `base` 1 on its `name`, and all three show both notes |
| `vault/tests/join.rs` `first_stays_through_renames_moves_and_repairs` | N7, on a device: `first` unchanged after a rename, a move and a folder rename; two devices creating `x.md` with two texts, after the clash repair, both keep `x.md`; an import gets its path, an attachment and an empty note none |
| `vault/tests/join.rs` `a_format_3_vault_opens_and_joins` | Done when. One side's vault is made under `write_format_3`: format 3, no `first`, `Ideas.md` renamed `Ideas 2025.md`, and `Meeting Bob.md`. It is restarted by this core: read-write; an import raises `meta.format` to 4, gives the new note a `first` and leaves the old ones without. The other side holds `Ideas.md` and `Meeting Ana.md`. B joins: `Ideas` matched (E32 or E32a through the registers), the template notes kept apart. Both ways round |
| E32, E32a, E32c, `a_later_joiner_still_reads_the_first_joiners_rename`, `a_later_joiners_rename_is_kept_over_the_first_joiners_move` | Done when: pass. The first of them now checks that step 5 copies B's first path and marks only the `name` B renamed, and no register under the folder B renamed |
| `vault/tests/twins.rs` `a_new_vault_is_format_four` | `FORMAT` is 4 |
| `join_random_runs` | `Born` keeps each note's first path. The oracle: step 2 by exact path; else a note whose first text is unique among the unmatched notes of both sides is matched exactly when the two first paths are equal. The third device's shared side keeps each note's first path: A's own (also for a note B matched into it), B's for a note B added, a copy's path for a copy, so the `unsure` set is gone. The statistics count pairs kept apart, those of them with a rename on a side, and pairs matched through a rename; 64 runs must reach all three |

With `first` not read in step 3 (`first_of` taking only the registers), the two model
tests, the template and earlier-joiner device tests, `a_later_joiner_still_reads_the_first_joiners_rename`
and the 64 random joins fail.

### Changes to other files

| File | Change |
|---|---|
| `docs/design/document-model.md` | Decision 9; the first path in [Words used here](document-model.md#words-used-here); the vault document's shape (`meta.format` 4, the `first` key, the size at 10,000 notes), rule 5 and the meaning of `base`; [Matching](document-model.md#matching) steps 3 and 5; [Why step 3 compares first paths](document-model.md#why-step-3-compares-first-paths); E32b and E32c; Known limit 17's remainder; Known limit 22 removed with the convention and N1's case; Known limit 28; the P2-04, P1-02o, S-01, P4-01 and P4-02 requirement rows; [Changes made by P1-02s](document-model.md#changes-made-by-p1-02s) and [Advisor review (P1-02s)](document-model.md#advisor-review-p1-02s) |
| `docs/plan/tasks-v1.md`, `docs/plan/tasks-after-v1.md` | The advisor's Q8: first paths added to the work of S-01, P4-01 and P4-02; P1-02o's work names the key and its encoding. The issue texts for #130, #72, #73 and #242 are prepared for the owner, not applied |

### Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p robsidian-core --lib
ROBSIDIAN_PROP_RUNS=10000 cargo test --release -p robsidian-core --lib random_runs_converge
ROBSIDIAN_PROP_STRICT=1 ROBSIDIAN_PROP_RUNS=20000 ROBSIDIAN_PROP_START=0 cargo test --release -p robsidian-core --lib random_runs_converge
ROBSIDIAN_JOIN_RUNS=2000 cargo test --release -p robsidian-core --lib join_random_runs
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown
```

All pass: `cargo fmt --check`, clippy, `cargo test --lib` (450 passed, 4 ignored), the
10,000 random runs in release, the strict 20,000 from run 0 in release, the 2,000 random
joins in release (every rule; 412 pairs kept apart, 145 of them with a rename on a side;
93 matched through a rename; 491 runs with a third device, 3 of its notes matched through
a first path step 5 copied), and the wasm32 build of the core and core-wasm.

### Plan review (P1-02s)

The advisor's review of the plan, and what was done about each point, is the note's
[Advisor review (P1-02s)](document-model.md#advisor-review-p1-02s). The questions this
section asked were answered there: the plain path (Q1); only notes with a genesis, and
P1-02o told the key (Q2); step 5's marks as proposed (Q3); the carried rename as Known
limit 28 (Q4); no backfill (Q5); the twin merge out of this row (Q6); an undecodable
`first` as unknown (Q7); requirements on S-01, P4-01 and P4-02 (Q8).

## Absent names and parents (P1-02p)

Row P1-02p ([#243](https://github.com/radumarias/robsidian/issues/243)). It needs P1-02k,
merged.

> **Done when** (docs/plan/tasks-v1.md): A replay of the shrunk run of strict run 19564
> with its delete made a rename to `b.md` (now "doubled: J1v in a.md and b.md on d0") keeps
> the marker in one note, a unit test of a folder's absent `name` keeps the files under it
> at their paths, `ROBSIDIAN_PROP_STRICT=1` random runs 0 to 19,999 pass in release and
> reach an absent `name` or `parent`, and Known limit 24 is gone from the note.

The design is [Changes made by P1-02p](document-model.md#changes-made-by-p1-02p). This
section was written for the advisor's review before the code, and revised after it
([Advisor review (P1-02p)](document-model.md#advisor-review-p1-02p)) and after its review
of the code ([Advisor review 2 (P1-02p)](document-model.md#advisor-review-2-p1-02p)).

### The rule

When the vault document changes, its snapshot is read again. Where an entry's `name` or
`parent` key is absent, the register is the one this device read last for it:

1. its remembered register, kept since the key went absent, from memory or, after a
   restart, from private state;
2. else the register in the previous snapshot, which this read now remembers;
3. else none, and the entry is left out, as before.

A remembered register is decoded as a present one is, with its `base` raised to 1 when it
is 0. The registers remembered after the read replace the old ones; a key that holds a
value again is no longer remembered. When the map changed, the vault commit that carries
the change stores it too. A local write to the key (a rename, a move, a repair) gives it a
value, so it is dropped in that write's commit.

### In the code

| Where | Change |
|---|---|
| `model/vaultdoc.rs` | `Entry { File(FileId), Folder(FolderId) }`, `Field { Name, Parent }`, and `Remembered = BTreeMap<(Entry, Field), Any>`, each register as the document stores it. `remembered_bytes` and `remembered_of`: one `Any::Map` keyed `file:<id>:name` and the like, with `Any::encode`; each entry is decoded on its own, one that does not decode is skipped, and `remembered_of` says whether one was. `VaultDoc::snapshot_remembering(txn, last) -> (Snapshot, Remembered)`: `registers` reads an absent `name` or `parent` as `last(entry, field)`, with a probe "absent name or parent read as remembered", and `Regs::decode` raises its `base` to 1; with none, the entry goes to `Snapshot.left_out`, not `bad`. `snapshot(txn)` is it with no `last`, for the join's documents and the tests. `Snapshot::register_any(entry, field)` gives a register as stored (`name_any`, `parent_any`), the source of `last` from the previous snapshot. `deletes_of(map, txn)` reads the deletes and the `blob` alone, for `delete_file`, `restore_file` and `settle`, through `covered` and `settled`, which replace `FileRec::covered_by` and `settled_by`. `untouched_since` reads the entry as stored (`stored_file`) |
| `vault/model.rs` | `VaultDocState.remembered`. `Model::read_vault()` reads the snapshot after `change_vault` and `receive_vault`, with `last` taking the remembered registers first and then the previous snapshot, and returns their bytes when they changed; the commit carries them. `load_vault(env, stored, remembered)` reads the stored ones only. `reload` reads the document and the row in one `state.read`. `decode_remembered` warns once with `corrupt` (`Tracking.remembered_warned`) when the row holds an entry that does not decode, and says so to open. Tests only: `check_left_out`, after each read, at open and after a reload (the advisor's B1) |
| `vault/persist.rs` | `Commit.remembered: Option<Vec<u8>>`, set only on a commit of the vault document that changed them. `append_update` writes the `dm_meta` row `remembered`, or deletes it when there are none. `ReplaceDoc` of the vault document deletes it. `Row::SetRemembered(bytes)` writes it whole, or deletes it. `load` returns it, and `load_remembered(conn)` serves `reload` |
| `vault/open.rs`, `vault/join.rs` | The stored registers go to `load_vault`; after a join, none. When an entry of the row did not decode, open writes the row again without it, unless the vault is read-only, so the next open does not warn (review 2's F1) |
| `vault/testkit.rs` | `Device::remembered()`, in memory and in state. `Device::restart` checks, when the device had not crashed and memory was not ahead of state, that memory remembers what the stored document and row read back (the advisor's N5). The check polls its read once, so that no task runs, and loads the document with an env of its own, so that the run's random draws stay as they were |

No change to the view, the repairs, the API, events, the index or the op log. The one new
warning is the `corrupt` of a row with an entry that does not decode.

### Crash windows

| Window | What happens |
|---|---|
| A received update that makes a key absent, before or after its commit | The update and the map are one transaction: both stored or neither |
| A failed commit | `reload` loads the vault document and the map from state, in one read, which agree (tested both ways, the advisor's B2) |
| A local write to a remembered key | The write and the map without that key are one commit |
| A join | `ReplaceDoc` and the map's removal are one transaction |
| The rewrite at open | One row in one transaction. A crash before it leaves the old row, and the next open warns and writes it again |

### Random runs

`REACHED` gets the probe "core: absent name or parent read as remembered": a strict run of
20,000 must reach it. After the final sync, no device remembers a register, in memory or
in its `dm_meta` row: every write has arrived everywhere, so a remembered register left
then is a fault. A run also fails when `check_left_out` meets an entry left out with
nothing remembered whose file or folder the device holds (the advisor's B1); the probe
"absent name or parent, nothing remembered" counts those entries, as a statistic. The
generator is unchanged. On `main`, 400 strict runs met an absent file `name` or `parent`
in 12 reads of the snapshot and a folder's in 2 (counted with a probe added for the
purpose and taken out again).

Counted with the code (the advisor's N4): 2,000 strict runs, before the long run, read a
`name` or `parent` as remembered 109 times. The strict runs 0 to 19,999 pass in release,
with 1,299 such reads, and 153 reads of an entry left out with nothing remembered, none of
which had a file or folder here. The non-strict runs 0 to 9,999 pass too, with 656 reads
as remembered: `REACHED` holds in either mode.

A first version of the N5 check loaded the stored document with the run's env, which
draws a client id, so every later id and pick of a run with a restart changed. Strict run
19474 then took another course and failed: "lost: attachment bytes written on d1 (to
None) are in no file there". Its shrunk case fails on `main` too, and is a gap of the
oracle, not of this row: d1 creates `o/q.png` outside, a delivery to d1 crashes, and right
after the restart d1 deletes `o/q.png` for good. No poll runs between the restart and the
delete, so the oracle never learns the entry those bytes went to, and the delete for good
does not excuse them. The check now uses an env of its own, and the run takes its old
course.

### Tests

| Test | Checks |
|---|---|
| `vault/tests/random.rs` `absent_name_keeps_a_note_at_its_path` | Done when. The shrunk run of strict run 19564 with op 2 a rename of `a.md` (its third random word ends in `a1`, so that the name is `b.md`), strict: it passes, d0's create of `a.md` is refused, and the probe is reached. Run again with d0 restarted after the update arrives and before the create: it passes too. Both fail on `main` with "doubled: J1v in a.md and b.md on d0" (checked). With the row not stored, the restart run fails the same way, once the restart check of the advisor's N5 is off (that check fails it first). With remembering off, the B1 check fires in it too (checked) |
| `vault/tests/path_map.rs` `absent_folder_name_keeps_its_files` | Done when. A has `x/n.md` and `x/p.png`, sent to B (which shows the attachment with no file: nothing fetches its bytes in these tests). A renames `x` to `y`, and B gets A's export made against A's own state, which is A's delete set alone. On B, `x/n.md` and `x/p.png` keep their paths in the view, and the note its file; a create of `x/n.md` is refused, and a `write_file` of `x/n.md` goes to the note. The same after B restarts. Then B gets the rename: the folder moves to `y` with both entries, and B remembers nothing. It fails with remembering off (checked) |
| `vault/tests/path_map.rs` `absent_name_or_parent_keeps_an_entry_at_its_path` | The other registers, each with the delete set alone and a restart: a note renamed (its `name`), a note moved into a folder (its `parent`), a folder moved into another (its `parent`) |
| `vault/tests/path_map.rs` `a_remembered_note_is_not_merged_with_its_twin` | A creates `a.md` from a text, sends it to B and renames it `b.md`; B gets the delete set alone; C, which never saw A's note, creates `a.md` from the same text and sends it to B. On B the two clash and one is renamed, with no mark. After everything is exchanged: no mark, each text once, the devices agree. With `base` left at 0, B decides a merge and the mark's debug assertion fails (checked) |
| `vault/tests/path_map.rs` `remembered_registers_survive_a_crash` | A crash sweep over B's `apply_remote` of the delete set alone: after each crash point and a restart, B holds the old document with nothing remembered, or the new one with the register, never the new one without it, and the note keeps its path |
| `vault/tests/path_map.rs` `a_failed_commit_reloads_the_remembered_registers` | The advisor's B2, with no restart. The commit of the delete set fails: the key is present again and nothing is remembered; applying it again remembers it. The commit of the write fails: the registers come back from state with the document, and after a rescan the note is still at `a.md`. It fails with a `reload` that loads the document alone (checked) |
| `vault/tests/path_map.rs` `two_vault_items_in_one_call_leave_nothing_remembered` | The advisor's N2: the delete set alone and the write in one `apply_remote` call; nothing remembered, in memory or in state |
| `vault/tests/path_map.rs` `a_pending_rename_keeps_a_note_at_its_path` | The advisor's N3. After an unrelated vault write X, the rename made against A's state after X arrives whole: `yrs` 0.28 integrates a struct out of order when the items it depends on are here. With X an earlier rename of the same note, the second rename's struct waits for X's item while its delete set applies: the note keeps its path, also after a restart, until X arrives, and then nothing is remembered. After the unrelated X, the next send brings `p.md` and the devices agree, so the hole is still asked for (review 2's F2) |
| `vault/tests/path_map.rs` `undecodable_remembered_registers_are_rewritten_at_open` | Review 2's F1. B's row holds the register it remembers and an entry whose key does not decode; A's row is not a map. The first open of each warns and writes the row again, the second does not warn; B keeps its register and its note's path, and A's row is gone. It fails without the rewrite (checked) |
| `model/vaultdoc.rs` `absent_name_and_parent_read_as_remembered` | The pure rule, beside `absent_state_reads_as_live`: a file and a folder each renamed and moved, the delete set alone applied to a second document. `snapshot` leaves them out, in `left_out`, and puts nothing in `bad`. `snapshot_remembering` with the old registers gives each back with its value, `rev`, `by` and `rw`, `base` raised to 1 (a `base` above 0 stays), and returns the map, which reads the same alone; with only the parents, both are left out and the parents kept. Once the writes arrive: their registers, and an empty map |
| `model/vaultdoc.rs` `deletes_of_an_entry_with_an_absent_name` | On an entry whose `name` is absent: `settle` takes away the settled deletes, `delete_file` those it covers, `restore_file` every one |
| `model/vaultdoc.rs` `remembered_round_trips` | The map's bytes read back; no bytes are an empty map; bytes that do not decode read as an empty map, flagged; an entry whose key or register does not decode is skipped and the others kept, flagged |

### Changes to other files

| File | Change |
|---|---|
| `docs/design/document-model.md` | The remembered register in [Words used here](document-model.md#words-used-here); [Absent registers](document-model.md#absent-registers); the places table of [What is stored where](document-model.md#what-is-stored-where); Known limit 24 removed with the convention; P1-02c's and P4-08's requirement rows; [Changes made by P1-02p](document-model.md#changes-made-by-p1-02p); [Advisor review (P1-02p)](document-model.md#advisor-review-p1-02p) and [Advisor review 2 (P1-02p)](document-model.md#advisor-review-2-p1-02p) |

The row is not changed: it is built from the last snapshot, one of its two sources.

### Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p robsidian-core --lib
ROBSIDIAN_PROP_STRICT=1 ROBSIDIAN_PROP_RUNS=20000 ROBSIDIAN_PROP_START=0 cargo test --release -p robsidian-core --lib random_runs_converge
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown
```

### Questions for the advisor

The advisor agreed with all six; the answers are in the note's
[Advisor review (P1-02p)](document-model.md#advisor-review-p1-02p).

1. The last snapshot, kept in private state, rather than the path of the entry's file:
   agreed? The path survives a restart with no new record, but gives no `rev` or `base`
   and nothing for an entry with no file here.
2. A remembered register reads as touched by raising its `base` to 1, so that the twin
   merge and a first path read from the registers need no change. Or an explicit flag on
   the register?
3. A repair or a user's write of a remembered key is written as usual, and races the
   write that replaced it. Or should repairs to a remembered key wait for that write?
4. One `dm_meta` row rather than a table and a migration?
5. A join drops the remembered registers, since it replaces the document they were read
   from. A provisional vault receives no updates, so it holds none in practice.
6. An entry with an absent register and nothing remembered is left out, as before: it
   never showed here. Enough?

## Join matching: folders renamed before a join (P1-02o)

Row P1-02o ([#242](https://github.com/radumarias/robsidian/issues/242)). It needs P1-02i,
merged.

> **Done when** (docs/plan/tasks-v1.md): Unit tests of a folder renamed before the join,
> once on the creator and once on the joiner, holding a matched note, an attachment, a
> note with an empty first text and a note held as bytes, end with one folder at one name
> and each entry shown once; the join examples E27 to E33 (E32a to E32d included) still
> pass; and Known limit 23 is gone from the note.

The design is the note's [Matching](document-model.md#matching) steps 2, 4 and 6,
[Why step 4 pairs folders through notes](document-model.md#why-step-4-pairs-folders-through-notes),
E32c, E32e, Known limit 30 and
[Changes made by P1-02o](document-model.md#changes-made-by-p1-02o). This section was
written for the advisor's review before the code, and revised after it
([Plan review (P1-02o)](#plan-review-p1-02o)).

### The rule

`plan_join` in this order. Steps 2 and 3 do not read folders, so they move ahead of the
folder pairs that read their result.

1. **Folders by path** (step 4). As before: each visible local folder, shallowest first,
   to the visible shared folder at its path, exact and then by a key held by one
   unmatched folder on each side. Nothing is inserted yet (`folders_by_path`).
2. **Files** (steps 2 and 3). `match_files` as before.
3. **Votes** (`folders_by_notes`). For each pair step 3 made whose `first_of` is known on
   both sides, `folders_above` on each side: the visible folders above the note,
   innermost first, as far as the first path's depth. It starts at the folder the note's
   `parent` register names, when that register is `base` 0, and goes on through each
   folder's own `parent` register. Each level is the visible node its folder resolves to
   (`folder_into`). A level holds while the view shows the entry below it in that node,
   and while the folder's `name`, when `base` 0, equals the first path's segment at that
   depth by key. The walk goes past a folder only when the folder is its own node and its
   `parent` was not written since the note was made: on the joiner, `base` 0 or a `rev`
   below the note's `parent.rev`; on the shared side, `base` 0. The two lists are zipped;
   a level where either folder is matched already stops the note, and every other level
   is a vote.
4. **Pairs through notes.** A local folder `L` and a shared folder `S` are paired when the
   votes of `L` all name `S` and the votes for `S` all come from `L`. `L` goes into
   `noted` and into `plan.through`.
5. **Below a pair** (`folders_below`). From each folder in `plan.through`, its local
   child folders still unmatched against the children of the paired shared folder, by
   name (`children_of`, then `pair_by_path`, exact then by key, shared folders already
   matched left out). Each pair made goes into `plan.through` and is walked in turn.
6. **The rest** (`insert_folders`) are inserted with their own ids, their parent mapped
   through the pairs, with `base` 1 on a register the joiner wrote (the advisor's B2).
7. **Folder registers** (`folder_registers`). For each folder in `noted`, `name` and
   `parent` as `registers` treats a note's: where the local `base` is above 0 and the
   shared one is 0, write `[local value, R, shared rev, user]`, the parent being the local
   parent's folder in the plan. Pairs by path and below a pair write nothing.
8. **Step 2 again** (`match_below`). For each folder in `plan.through`, its visible local
   files in no pair against the visible shared files in no pair of the paired folder, by
   name. These pairs have no registers written, and go through `rules` or `bytes` like
   any.
9. **Step 6** (`tombstones`). A tombstone whose `parent` resolves, through the local
   folder merges, to a folder in `plan.through` is looked for by its name among the
   paired shared folder's files.

Then as before: step 3's registers, step 6, the rules and `bytes`, step 5, the copies and
the members.

A file or a tombstone outside `plan.through`, and a folder not below a pair through
notes, is matched exactly as before. So a join where no folder was renamed or moved on
one side plans what it planned before, except for B2's marks on a folder the joiner
renamed or moved and the shared vault lacks.

### In the code

| Where | Change |
|---|---|
| `model/join.rs` | `JoinPlan.through: BTreeSet<FolderId>`, the local folders paired through notes or below such a pair. `Planner.noted`. `folders` split into `folders_by_path`, `folders_by_notes(&pairs)`, `folders_below`, `insert_folders` and `folder_registers`. Free functions `folders_above(s, view, id, first, exact)` and `children_of(entries, folders, dir)`. `match_below(&pairs)` for step 2 again. `tombstones` reads `plan.through`. `plan_join` in the order above |
| `vault/join.rs` | `JoinReport.through`, the paths of `plan.through` in the joiner's view. After the commit, each pair in `plan.folders` moves the joiner's folder in `track.emitted` to the shared id, so the events diff reads it as a rename (the advisor's N7) |
| `model/join.rs` tests, `vault/tests/join.rs` | The tests below |

Its rows already re-key the joiner's folder record for every pair in `plan.folders`
(`DeleteFolder(l)`, `PutFolder(s, path)`), and files following the view rename that
folder on storage. No change to the vault document's format, persistence, the op log or
the API.

### Crash windows

| Window | What happens |
|---|---|
| The join, before its commit | Nothing is stored. The plan is pure: the join runs again from the same states and makes the same pairs |
| After the commit, before the joiner's folder is renamed on storage | The folder records were re-keyed in the commit. Files following the view rename the folder through the op log, and recovery at open finishes a rename cut off by a crash. `a_folder_renamed_before_the_join_crash_sweep` sweeps it |
| A folder rename or move on one side, between its commit and its move on storage | Its registers commit with its op-log rows before the folder moves, and recovery at open finishes the move, so the join reads the registers the storage will match |

### Tests

| Test | Checks |
|---|---|
| `model::join` `step_4_pairs_folders_through_notes` | One case at a time. Paired: renamed there (the shared name kept); renamed here (the local name written over the shared `rev`); renamed on both (the shared name kept); moved here into a folder both have (the shared `parent` written); moved there (kept); two levels; a folder above moved before the note was made, on the joiner (the level above paired). Not paired above: the same move on the shared side (B1 (c)); a folder above moved after the note was made, on the joiner, into a renamed folder; a folder above never renamed whose name is not the first path's (B1 (b)). Not paired: the note moved into the folder on each side; a format-3 note under a folder renamed after it; votes that disagree. Paths first: a shared folder made at the old name. Votes before names below a pair (N2). Below a pair by name. B3: a note whose `parent` names a merged folder, moved or made in place (the walk stops at the keeper), and two notes in the two halves of a merged shared folder (one pair) |
| `model::join` `step_2_runs_again_under_a_folder_paired_through_notes` | Under a pair through notes: an attachment with equal bytes, `Matched`; with other bytes, `Copied`, its copy in the shared folder; an empty note, R1; a note held as bytes with equal bytes, `Matched`; two notes with one first text, R0 each; a file in a subfolder below the pair, `Matched`; a local note the shared folder lacks, `Kept`, its `parent` the shared folder. The same files without the note that votes: all `Kept`, no folder paired |
| `model::join` `step_6_reads_the_path_in_the_plan` | A tombstone in a folder paired through notes trashes the shared note at its genesis, and leaves an edited one (N6) |
| `model::join` `a_folder_cycle_from_the_folder_registers_plans_stably` | N4: the planned registers hold a cycle, the view breaks it at the join's write, every note shows once, and the plan is the same twice |
| `model::join` `a_join_with_no_folder_renamed_plans_as_before` | N8: the plan of a fixed fixture with no folder renamed hashes as `main` planned it before P1-02p and P1-02o, with `left_out` and `through`, both empty, taken out of the text (review 2's R2) |
| `model::join` `folder_pairs_join_one_folder` | N1: the property test with known folder identities. `ROBSIDIAN_FOLDER_RUNS` (default 400) |
| `vault/tests/join.rs` `a_folder_renamed_before_the_join_is_one_folder` | Done when (E32e), N7 and N10. A and B import `Archive/keep.md` and `Projects` with `Ideas.md`, `plot.png`, `Empty.md` (empty), `Bin.md` (not UTF-8, held as bytes on both, checked), `t1.md` and `t2.md` (one text) and `Assets/logo.png`. Variants: A renames `Projects` to `Work`; B does; A moves it into `Archive`; B does. B joins: every B entry is an alias of A's, no copy, `Ideas.md`, `t1.md` and `t2.md` R0, `Empty.md` R1, `through` B's folder and its `Assets`; B's folder events are one `FolderRenamed` when A renamed or moved it, none when B did. After converging, both devices show each file once at the new place, `folders()` and the storage's `dirs()` hold no `Projects` at the old place, each file's bytes are at its new path, and a rescan and a restart change nothing |
| `vault/tests/join.rs` `a_folder_renamed_before_the_join_crash_sweep` | N10: a crash at every point of the join with A's rename and with B's move, on both backends |
| `vault/tests/join.rs` `a_later_joiners_folder_rename_keeps_the_first_joiners` | B2: three devices, the shared name stays the first joiner's |
| `vault/tests/join.rs` `e33_in_a_folder_renamed_on_one_side` | Q4: B deleted `Projects/Old.md`, A renamed `Projects` to `Work`: A's `Work/Old.md` at its genesis is trashed; edited, it stays |
| `vault/tests/join.rs` `e32c_a_folder_renamed_on_one_side_still_matches` | Rewritten (N9): one folder `Work` on both devices, either way round, on storage too |
| `vault/tests/join.rs` `a_later_joiner_still_reads_the_first_joiners_rename` | The folder variants now end at `Work/Ideas.md` with one folder `Work`, and C's `Projects` too when A had a `Work` of its own (Known limit 30) |
| E27 to E33, E32a, E32b, E32d, the mixed fixture's rescan and crash sweep, two joiners, the P1-02i and P1-02s tests | Unchanged, and pass |
| `join_random_runs` | Q6 and N8: `e/n6.md`, `e/a2.png` and a folder made at the old name, from a generator of their own; the model of the folder pair and of step 2 again in it; `through` checked against the model; one folder `f` after converging when paired and both folders otherwise, on the third device too. 64 runs must pair a folder through a note and leave one split |

### Changes to other files

| File | Change |
|---|---|
| `docs/design/document-model.md` | [Matching](document-model.md#matching) steps 2, 4 and 6; [Why step 4 pairs folders through notes](document-model.md#why-step-4-pairs-folders-through-notes); E32c and E32e; Known limit 23 removed with the convention; Known limit 30; the P1-02o requirement row; [Changes made by P1-02o](document-model.md#changes-made-by-p1-02o); [Advisor review (P1-02o)](document-model.md#advisor-review-p1-02o) |
| `docs/plan/tasks-v1.md` | Nothing: the row's work and check are as written |

### Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p robsidian-core --lib
ROBSIDIAN_FOLDER_RUNS=5000 cargo test --release -p robsidian-core --lib folder_pairs_join_one_folder
ROBSIDIAN_JOIN_RUNS=2000 cargo test --release -p robsidian-core --lib join_random_runs
ROBSIDIAN_PROP_STRICT=1 ROBSIDIAN_PROP_RUNS=20000 ROBSIDIAN_PROP_START=0 cargo test --release -p robsidian-core --lib random_runs_converge
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown
```

Results, on the tree merged with `main` after P1-02p and P1-02t: fmt and clippy are
clean; the lib tests pass (476, 4 ignored); `folder_pairs_join_one_folder` passes 5,000
runs in release; `join_random_runs` passes 2,000 runs in release, with 121 of B's joins
paired through a note, 347 split, and 491 third joins; the strict runs 0 to 19,999 pass
in release; the wasm32 build passes.

Each part taken out alone fails a test (checked). The name check (B1 (b)), the shared
side's bound (B1 (c)), the joiner's `rev` bound, the walk past a merged folder and the
agreement: `step_4_pairs_folders_through_notes`. The step below a pair: that test and
`step_2_runs_again_under_a_folder_paired_through_notes`. Step 2 again: the step 2 test,
and `join_random_runs` (seed 14). Step 6 by folder id: `step_6_reads_the_path_in_the_plan`.
The folder registers: the step 4 test and the cycle test. The registers written where
both sides changed them: the step 4 test and the property test. The votes: the device
tests, and `join_random_runs` (seed 0). B2's `name` mark:
`a_later_joiners_folder_rename_keeps_the_first_joiners`. B2's `parent` mark: the
property test (seed 10). The events map: `a_folder_renamed_before_the_join_is_one_folder`.
The property test fails with (b) and (c) both taken out (seed 4741), and not with either
alone, since each covers the other in its runs.

### Plan review (P1-02o)

The advisor's review of the plan, and what was done about each point, is the note's
[Advisor review (P1-02o)](document-model.md#advisor-review-p1-02o). The questions this
section asked were answered there: Known limit 30 for v1, with the wrong pair that
remains and the outside rename (Q1); every vote must agree, merged folders resolved
first (Q2); step 2 again matches notes of one name whatever their first paths (Q3); step
6 in this row, by folder id (Q4); the joiner's folder rename as a user rename with no
`rw` (Q5); the random joins extended, with a folder at the old name (Q6). The advisor's
second review, of the finished diff, found nothing blocking; its five points are the
table's "Review 2" row.

## Incremental vault view (P1-02f)

Row P1-02f ([#205](https://github.com/radumarias/robsidian/issues/205)), opened by the
P1-17 gate (B7). It needs P1-02e, merged.

> **Done when** (docs/plan/tasks-v1.md): `create_note` at 5,000 notes takes under 5 ms
> natively (40 ms now), and P1-02c's random runs pass with the view checked against a
> full recompute after every step.

This section was written before the code. The note's [The view](document-model.md#the-view)
is unchanged: the view is the same function of the vault document and this device's
facts. Only how it is computed changes.

### Where the time goes

P1-16b measured 40 ms a call at 5,000 notes. On this container,
`five_thousand_notes_created_one_by_one` gives 51.6 ms a call for notes 4,000 to 5,000.
Timers around each part, at 2,000 to 3,000 notes, give per call:

| Part | ms |
|---|---|
| `read_vault`: the whole snapshot decoded again from the vault document | 8.3 |
| `view::compute`: the whole view and its fixed point | 6.5 |
| Files following the view: every record and every view entry looked at | 1.6 |
| Events: every view entry diffed, `ops::entry` built for each | 1.4 |
| The index brought up to date (`Index::apply`) | 1.1 |
| Conflict copies (E34): every view entry looked at | 0.5 |
| Warnings (`report`), index pending, two clones of the view | 1.4 |
| `check_free`: every view entry looked at | 0.2 |
| The commit, and everything else | 0.4 |

Each part but the commit and the index grows with the vault. So the view alone being
incremental is not enough: every step after a change has to look at what changed only.

### The rule

Every step after a vault-document change works from what the change touched, and gives
exactly what a full recompute gives. The full recompute stays, unchanged, as the oracle.

1. **Touched entries.** Deep observers on the `files` and `folders` maps collect the key
   of every entry a transaction changed: a local write, a repair, a received update, and
   updates that were pending and integrate later. `read_vault` decodes only those entries
   again, with the same remembered-register rule (P1-02p): an untouched entry reads as it
   did, since none of its keys changed. `meta.format` is read every time. A document
   loaded whole (open, a reload after a failed commit, the join) is read whole.
2. **Facts.** `past_gone` is kept, per note and delete key. It is computed again only for
   a note whose entry was touched, whose document changed (any commit, reload, rekey or
   drop of it), whose written group changed, or whose `rw` ranges changed (an entry
   touched whose `rw` named it before or after, or a member of its group). A trashed
   note's document is not read otherwise.
3. **The view's parts.** The view is kept with what it was computed from:

   | Part | Reads | Kept as |
   |---|---|---|
   | Written groups | the marks of the files that carry one; which entries are here | the member-to-keeper map, from a union-find over the carriers only |
   | Deletes (each delete read on its own) | the entry's deletes and `blob`, its facts, whether it is a written member | per file with deletes: settled keys, applies or not, the mode |
   | Candidates | here, no delete that applies, not a written member | a set, and per folder the number of candidates directly in it |
   | Folder level | every folder entry; which folders hold a candidate | per folder: its node (merges followed), its chain, its prefix (the names above joined), whether it shows, its path; whether a cycle or a folder clash exists |
   | Sibling sets | the folder level; each candidate's parent and name | per set: its members by clash key, and the keys held by two or more |
   | A set's clashes | its members' names, `rev`, kind, genesis, `blob`, `base`; the written groups; the repair `rev` | only for a set with a clash: its repairs by pass, its renames, its merges decided and not written |
   | A file's path | its set, the set's prefix, its name or its rename | the view |
   | `merged_into` | written groups and every set's decided merges | a union-find over those marks only |

4. **What a change invalidates.**

   | Change | Invalidates |
   |---|---|
   | A file entry touched | its index rows (parent, name key, marks, `rw`), its deletes part and facts, its old and new sibling set, the candidate counts of its old and new parent |
   | A mark added, or an entry a mark names arriving | the written groups, computed again over the carriers. Every file whose keeper changed: its deletes part, candidacy and set. Written groups only grow; when a mark joins two groups whose keeper is another member, every member's keeper changes at once, so the whole group moves (a keeper switch). A mark whose entry has not arrived joins nothing; the carrier is indexed under the entry it names, so the entry's arrival invalidates the carrier |
   | A note's document changed | its facts; its deletes part when they changed |
   | `rw` ranges changed | the facts of the notes they name, and of those notes' keepers |
   | A folder entry touched, or a folder's candidate count going from 0 to 1 or back | the folder level, computed again over the folders only. Every folder whose node, chain or prefix changed invalidates the files directly in it; every folder whose showing changed invalidates the set it is a member of |
   | The repair `rev` (one more than the highest `rev`) | the sets whose clashes rename something |
   | A set invalidated | its members' clash keys. A set with no key held twice has no clash: its candidates show at their own names. Otherwise its clashes are computed again, over its members only. Its files whose path changed are invalidated |
   | A set's decided merges changed | `merged_into`, computed again. A merge decided and not written dissolves when a twin is renamed: the set no longer decides it, and the loser shows again. So the view's groups shrink, and only by merges that moved no text |

5. **Why a set alone gives the fixed point's result.** In the full fixed point, a pass
   resolves every set against the state at its start. A file's rename or merge changes
   only its own set: a rename takes a name free in the set, and a merge hides the loser
   while its keeper, in the same set and the same folder, still shows. So while no folder
   is repaired, each set reaches its own fixed point in the passes the full loop gives it,
   and its repairs are those the full loop makes in that set. Folder repairs (a cycle
   broken, two folders merged) change which set a file is in between passes, and a merge
   whose group keeper is not its clash keeper shows a member that was hidden. The
   incremental path does not model these.
6. **When the view is computed whole.** When the folder level finds a cycle or two
   visible folders that clash, when a set's merge has a group keeper other than its clash
   keeper, and at the step after either. Also the first time after the vault document is
   loaded whole. The parts of point 3 are kept up to date in these steps too, so the step
   after returns to the incremental path. These states last until the repair task writes
   the repair (0 to 2 seconds), or in a read-only vault until the user acts.
7. **The repairs** are put together in the order the full recompute makes them: the
   settled deletes by file, then each pass, by set.
8. **The steps after the view.** Each compute returns the ids whose view entries it may
   have changed (the delta). The ids are kept until the step's events go out.
   - Events, the `collisionRenamed` and `resurrected` warnings, and the index's pending
     files look at the delta only. The last events' view (`track.emitted`) is updated in
     place for the delta, and no longer cloned whole.
   - Files following the view, and E34's conflict copies, look at a set of pending ids:
     the delta, the touched entries, every record put or dropped, every note document
     stored, rekeyed or dropped, and every id still not at its target after the last
     run. Each step builds its list from them, in id order, with the same filter as
     before, so its list is the one a full scan gives.
   - `check_free`, `file_at` and `folder_at` read an index of the view by parent path and
     name key, kept with the delta.
9. **The oracle.** In debug and test builds, after every step, unless a test turns it off
   (the timing test does):
   - the snapshot and the remembered registers equal a whole read;
   - the facts equal a full computation, made without loading documents into memory and
     without drawing from `Env`;
   - the view and the repairs equal `view::compute`;
   - the events equal the full diff, and the last events' view equals the view;
   - every list of files following the view and of E34 equals the full scan's;
   - the view's index equals one built from the view.

   A mismatch panics, which fails the random run and lets the shrinker cut it down.

### In the code

| Where | Change |
|---|---|
| `model/incview.rs` (new, pure) | `Inc`: the indexes and parts of point 3, `absorb` (touched entries in), `set_facts`, `compute` (the view updated in place, the repairs, the delta), the folder level and the set fixed point. `ViewIndex` |
| `model/vaultdoc.rs` | `VaultDoc::observe` (the deep observers), `read_entries` (touched entries decoded again) |
| `model/view.rs` | `compute` and `groups` unchanged, the oracle. `free_name`, `merge_kind` and `order` shared with `incview` |
| `vault/model.rs` | `VaultDocState.inc`, `.index`, `.touched`. `read_vault` decodes touched entries and checks the whole read. The commit's hook marks changed note documents for the facts, and records and documents for files following the view |
| `vault/after.rs` | `compute_view` from `Inc`, the facts kept, the oracle. `twin_merges` reads the written groups from `Inc`. `after_change` passes the delta on |
| `vault/events.rs` | `diff` over the delta; the full diff stays for the oracle and for a whole compute |
| `vault/files.rs`, `vault/attachments.rs` | Lists built from the pending ids; the full lists for the oracle |
| `vault/indexing.rs` | `view_changed` over the delta |
| `vault/ops.rs` | `check_free` and `ensure_folders` through the index |

### Tests

| Test | Checks |
|---|---|
| `random_runs_converge` (P1-02c) | The oracle runs after every step. Strict, runs 0 to 19,999 |
| `join_random_runs`, `twin_groups_random_three_devices` and the rest of the lib tests | The same oracle, after every step |
| `model::incview` unit tests | Each row of point 4's table, one change at a time against `view::compute`: a note created, renamed, moved, trashed, restored; a folder created, renamed, moved, deleted with a live child; a clash and its repair written; a merge decided and dissolved by a rename; a mark naming an entry that arrives later; a keeper switch; a cycle and a folder clash (whole compute). Added with the code: `random_changes_match_a_full_recompute`, 400 runs of 40 random changes to a small vault, each checked with its delta and the view's index |
| `five_thousand_notes_created_one_by_one` | The timing, by thousands, with the oracle off. It asserts under 5 ms a call for the last thousand |

### Changes to other files

| File | Change |
|---|---|
| `docs/design/document-model.md` | A paragraph in [The view](document-model.md#the-view); [Changes made by P1-02f](document-model.md#changes-made-by-p1-02f) |
| `docs/design/performance.md` | The new `create_note` timings |
| `docs/plan/tasks-v1.md` | Nothing: the row's work and check are as written |

### Checks

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p robsidian-core --lib
cargo test --release -p robsidian-core --lib -- --test-threads=1 five_thousand_notes_created_one_by_one --nocapture
ROBSIDIAN_PROP_STRICT=1 ROBSIDIAN_PROP_RUNS=20000 ROBSIDIAN_PROP_START=0 cargo test --release -p robsidian-core --lib random_runs_converge
ROBSIDIAN_JOIN_RUNS=2000 cargo test --release -p robsidian-core --lib join_random_runs
cargo build -p robsidian-core -p robsidian-core-wasm --target wasm32-unknown-unknown
```

### Results

`five_thousand_notes_created_one_by_one`, release build, checks off. Time a call, by
thousands of notes. The container moved to another machine during the row, so both
columns were measured again on the new one: main (ef34179) once, this branch three
times.

| Notes | Before | After |
|---|---|---|
| 1 to 1,000 | 4.0 ms | 0.74 to 0.93 ms |
| 1,001 to 2,000 | 10.6 ms | 0.88 to 1.10 ms |
| 2,001 to 3,000 | 21.5 ms | 0.93 to 1.29 ms |
| 3,001 to 4,000 | 30.3 ms | 1.02 to 1.47 ms |
| 4,001 to 5,000 | 39.1 ms | 1.28 to 1.65 ms |

- The row asks for under 5 ms at 5,000 notes. The test asserts it.
- The cost still grows a little with the vault. A few steps outside the view still pass
  over every entry once a change, such as finding the highest `rev`.
- In the strict random runs, 947,262 computes were each checked against a full
  recompute. 41,289 of them (4.4 percent) were computed whole: 30,185 for a folder that
  needs a repair or a merge whose group keeper is not its clash keeper, 11,104 for the
  step after. Those states come from concurrent changes and last until the repair is
  written.
- The unit test `random_changes_match_a_full_recompute` found one bug before the code was
  committed. After a whole compute, the folders' delta was taken against the folder level
  and not against the view, so a folder whose path the whole compute had set could miss
  its event. The delta is now taken against the view.

| Check | Result |
|---|---|
| `cargo fmt --check` | passes |
| `cargo clippy --workspace --all-targets -- -D warnings` | passes |
| `cargo test -p robsidian-core --lib` | 484 passed, 4 ignored (measurements) |
| The timing test | passes, numbers above |
| Strict `random_runs_converge`, runs 0 to 19,999 | 20,000 runs in 340 s, none failed, every compute checked |
| `join_random_runs`, 2,000 runs | passes, 37 s |
| `wasm32-unknown-unknown` build of `robsidian-core` and `robsidian-core-wasm` | builds |
