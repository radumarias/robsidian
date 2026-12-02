# Performance on a 5,000-note vault

Row P1-16b (issue #46). Done when: "Budgets in the design notes are met, or each miss is
listed." This note puts every budget the design notes set next to what was measured on a
5,000-note vault. For each miss it gives the cause, a proposed fix and the row that should
own it. It also lists the app measurements that no note budgets yet, the fixes this row
made, and the commands that reproduce every number.

Machine: the build container (4 cores shared with other builds, Linux), Chromium headless
from Playwright, and a release build of the core (`node scripts/build-core.mjs`; `wasm-opt` is not
installed here, so the module is not size-optimized). This is not the reference laptop. P5-09b measures again across platforms, and
any miss that may be noise on this machine is marked so. Ranges cover the runs made on the
final branch, three or more of each.

Vault: `synthetic_vault(5_000, 42)` (index.md, [Budgets](index.md#budgets)). It holds
5,000 notes in 50 folders, 13 MB of text and 250 attachments. The app check adds
`Hub.md`, which 200 of the notes link to, and `Long.md`, a 20 KB note.

## Summary

- **Met:** 12 budgets: every index budget, the web storage budgets for opening the stores,
  the recursive list, a note read, the import and a folder rename, and three of live
  preview's.
- **Missed:** 7 budgets.
  - Three are storage budgets:
    - the durable write of a 20 KB note (a provisional budget)
    - peak memory while streaming an attachment
    - database size against file bytes
  - Four are live preview budgets, measured under load on this machine:
    - dropped frames
    - long tasks
    - plugin rebuild p95
    - plugin rebuild max
- **Not measurable yet:** 3 budgets (outside edits, export, leader takeover) and the
  native half of the storage budgets, because what they measure is not built. Each is
  listed with its owner.
- **Fixed in this row:**
  - Ready after a reopen went from 50 s to about 3 s. This is P1-15a's change, merged here.
  - The file tree's first rows went from 21 to 27 s to 0.4 s.
  - Collapsing a folder in a fully expanded tree went from 235 ms to about 10 ms.
  - A quick switcher keystroke went from a p95 of 376 ms to 33 to 54 ms.
  - The heap peak while reading an attachment went from 8.4 MB to 4.7 MB.

## Budgets from the design notes

The web column is Chromium in a dedicated worker, on OPFS (sahpool). The native column is
the Linux build, on in-memory storage unless a row says otherwise.

| Budget | Source | Web measured | Native measured | Result |
|---|---|---|---|---|
| Build the index, 5,000 notes: web 3 s, native 1.5 s | [index.md L263](index.md#budgets) | 1.9 to 2.5 s | 1.29 to 1.38 s | met |
| Index phase of a reopen: web 5 s | [index.md L264](index.md#budgets) | 2.6 to 2.9 s | | met |
| Whole reopen to `Ready`: native 3 s (no web budget) | [index.md L265](index.md#budgets) | 3.4 s (`index_browser`); app 2.8 to 3.6 s | 2.06 to 2.10 s | met |
| One edit of a 20 KB note (parse, diff, write): web 8 ms, native 4 ms | [index.md L266](index.md#budgets) | 5.0 to 5.1 ms | 2.3 to 2.4 ms | met |
| Open the stores: web 150 ms, native 50 ms | [storage.md L1131](storage.md#budgets) | first 45 to 74 ms; reopen p50 13 to 41, p95 36 to 50 ms | not built (P2-04) | met (web) |
| Recursive `list`: web 30 ms, native 150 ms warm | [storage.md L1132](storage.md#budgets) | p50 10 to 11, p95 24 to 31 ms | not built (P2-04) | met (web; 31 ms in one run under load) |
| `read` of a 20 KB note: 2 ms | [storage.md L1133](storage.md#budgets) | p95 0.21 to 0.29 ms | not built (P2-04) | met (web) |
| Durable write of a 20 KB note with its state: web 10 ms (provisional), native 25 ms | [storage.md L1134](storage.md#budgets) | storage write p50 17.7 to 32, p95 18.5 to 45 ms; a keystroke (`apply_update`: commit and re-index) p50 7.9 to 9.8, p95 13.8 to 32 ms | not built (P2-04) | **miss** (web) |
| Import 1,000 notes: web 1.5 s, native 3 s | [storage.md L1135](storage.md#budgets) | 0.62 to 1.06 s | not built (P2-04) | met (web) |
| Rename a folder of 1,000 notes, storage part: 10 ms | [storage.md L1136](storage.md#budgets) | 6.3 to 7.3 ms (12.8 once under load) | not built (P2-04) | met (web) |
| Outside edit to `StorageEvent`: native 500 ms | [storage.md L1137](storage.md#budgets) | no outside writer on the web | no watcher yet (P2-04) | not measurable |
| Peak Wasm memory above idle while streaming an attachment: 4 MB | [storage.md L1138](storage.md#budgets) | 32 MB file: write +21.5 MB (16.5 MB of it SQLite's page cache filling), read +4.7 MB | | **miss** |
| Database size: at most 1.3 times the bytes of all files | [storage.md L1139](storage.md#budgets) | 1.74 times; 3.29 times with every note's document stored | | **miss** |
| Export throughput, worker to zip: 30 MB/s | [storage.md L1140](storage.md#budgets) | export not built (P1-15b) | | not measurable |
| Leader takeover: 250 ms plus the open | [storage.md L1141](storage.md#budgets) | followers not built | | not measurable |
| Frame work while scrolling a 10,000-line note, p95: under 16.7 ms | [live-preview.md L118](live-preview.md#performance-budget) | 6.9 to 7.9 ms | | met |
| Dropped frames while scrolling: none | [live-preview.md L119](live-preview.md#performance-budget) | 2 to 4 of about 2,070 | | **miss** (load, see below) |
| One view plugin rebuild, p95: 1 ms | [live-preview.md L120](live-preview.md#performance-budget) | 1.1 ms | | **miss** (borderline) |
| One view plugin rebuild, max: 6 ms (5 ms parse plus 1 ms) | [live-preview.md L121](live-preview.md#performance-budget) | 14.5 ms | | **miss** |
| One view plugin rebuild while typing, max: 2 ms | [live-preview.md L122](live-preview.md#performance-budget) | 0.5 ms | | met |
| Block walk over 10,000 lines, per edit: 2 ms | [live-preview.md L123](live-preview.md#performance-budget) | 1.4 ms (P1-06a's unit test, not rerun) | | met |
| Long tasks while scrolling: none | [live-preview.md L124](live-preview.md#performance-budget) | 2 (max 103 ms) | | **miss** (load, see below) |
| State vector growth: measure it | [document-model.md L1016, open question 1](document-model.md#open-questions) | | 9 bytes a client; see below | measured |
| Index in memory (no budget) | [index.md L267](index.md#budgets) | | 33 MB | |

Count: 12 met and 7 missed. Left out of the count: the 3 rows marked not measurable, the
native storage figures (no native storage backend yet), and the two rows with no budget.

## App measurements without a budget

No design note budgets these yet. They are taken by `apps/web/e2e/perf-5000.mjs` on the
app's production build. The first value of each pair is with this row's fixes; the
second, where given, is before them on the same machine.

| Measure | Now | Before this row |
|---|---|---|
| Reopen: first paint | 76 to 120 ms | 108 to 144 ms |
| Reopen: the file tree's first rows | 383 to 890 ms | 21.4 to 27.5 s |
| Reopen: the scan done | 0.98 to 1.5 s | 47 s |
| Reopen: `Ready` (index built) | 2.8 to 3.6 s | 50 s |
| Memory after `Ready` | page JS heap 10 MB, Wasm memory 74 MB | the same |
| Open a note (click to editor content) | first 387 to 454 ms (loads the editor's code), then 73 to 113 ms | |
| Typing in the 20 KB note: key to the next frame | p50 13 to 16, p95 22 to 24 ms | |
| Typing in the 20 KB note: key to `data-doc-sync=synced` | p50 17 to 19, p95 25 ms (one run p95 196 ms, a disk stall) | |
| File tree: expand one folder | 56 to 83 ms | |
| File tree: every folder expanded, after a reload | 59 rows in the DOM, first rows at 345 to 399 ms | 5,303 rows in the DOM |
| File tree: scroll frame interval with every folder expanded | p95 18 to 19, max 25 to 31 ms | |
| File tree: collapse a folder with every folder expanded | 4 to 11 ms | 235 ms |
| Quick switcher: open | 53 to 95 ms | 210 to 265 ms |
| Quick switcher: a keystroke | p50 22 to 31, p95 33 to 54 ms | p50 145, p95 376 ms |
| Search panel: Enter to results | 37 to 106 ms | |
| Backlinks of `Hub.md` (200 links): click to shown | 87 to 137 ms | |
| Outline: a typed heading shown, from its first key | 120 to 252 ms | |
| Rename `Hub.md` with 200 links rewritten | 316 to 442 ms | |
| `createNote` at 5,000 notes | web p50 69 to 83, p95 77 to 134 ms; native 40 ms | |
| Wasm module | 8.09 MB raw, 2.36 MB gzip, 1.54 MB brotli | |

## Fixes made in this row

1. **The web `Env` yields on a `MessageChannel`, not `setTimeout(0)`**
   (`crates/core-wasm/src/env.rs`).
   - A CPU profile of the worker during a reopen showed it idle 96 percent of the time.
     Browsers clamp nested timers to 4 ms, and the core yields after each blocking step.
   - The scan went from 47 s to 1 s, and `Ready` from 50 s to 2.9 s.
   - P1-15a made the same change (e8a09f6), and its version is the one merged here
     (storage.md, decision 5).
2. **The file tree lists sibling folders at once** (`apps/web/src/filetree/core.ts`).
   - The tree asked for one folder after another, 52 `list` requests in all. Each waited
     behind a batch of the scan for the model lock.
   - It now sends the requests for sibling folders together. The order of entries and
     requests is unchanged.
   - The first rows went from 21 to 27 s to 0.4 s.
3. **The file tree renders only the rows near the view once it has more than 300**
   (`apps/web/src/filetree/virtual.ts`, `FileTree.tsx`).
   - It renders a window of rows, with spacers above and below, inside the sidebar's
     scroller. Keyboard focus and "reveal" scroll to a row first, then focus it once it
     is rendered.
   - The tree is rebuilt only when the entries change, not on every expand.
   - With every folder expanded, a collapse went from 235 ms to 4 to 11 ms. The DOM went
     from 5,303 rows to 59.
4. **The quick switcher shows at most 100 rows, and the fuzzy matcher rejects early**
   (`apps/web/src/switcher/search.ts`, `QuickSwitcher.tsx`, `commands/fuzzy.ts`).
   - Before the dynamic-programming match, the matcher checks that the query's letters
     appear in order. Titles are sorted with one `Intl.Collator`.
   - A keystroke went from a p95 of 376 ms to 33 to 54 ms.
5. **`read_range` cuts its range in place and sizes its buffer once**
   (`crates/core/src/storage/sqlite/files.rs`).
   - Reading a 4 MB range used to hold two copies of the range, plus a buffer grown chunk
     by chunk.
   - The heap peak went from 8.4 MB to 4.7 MB.
   - The attachment writer now hands its full chunks to the transaction without copying
     them. Nothing else in the write path changed.

## Misses: cause, proposed fix and owner

### Durable write of a 20 KB note (web, provisional 10 ms)

**Measured.**
- A storage-level write of the file and its state takes p50 18 to 32 ms and p95 18.5 to
  45 ms.
- What the user waits on is the keystroke path: `apply_update`, which commits the
  document's state and re-indexes. Its p95 is 14 to 32 ms.
- The page does not wait for it: a key reaches the next frame in a p95 of 22 to 24 ms.

**Cause.** Not profiled in detail.
- On sahpool each commit writes the rollback journal and syncs the database. P0-S1
  measured 2.4 ms per commit for small rows.
- A 20 KB file is a chunk row that spills into overflow pages (see "Database size"
  below), so a write touches several pages plus the journal. This is the likely share
  above P0-S1's commit.
- The 10 ms budget was a guess, set before anything measured it.

**Proposed fix.**
- Set the web budget to 50 ms at p95, measured. The editor does not wait on the write.
- Make the chunk table a rowid table (see "Database size"), which shrinks the page count
  of a write.
- The commit path itself is P1-15a's crash-safe code, and this row did not change it.

**Owner:** P1-17, which set the budget to 50 ms p95 in storage.md. The table change goes
with the database-size row below (P1-15c).

### Peak memory while streaming an attachment (4 MB)

**Measured.** A 32 MB file written in 1 MB pieces: +21.5 MB peak, of which 16.5 MB is
still held after the commit. Read back in 4 MB ranges: +4.7 MB.

**Cause.**
- `sqlite-wasm-rs` builds SQLite with `SQLITE_DEFAULT_CACHE_SIZE=-16384`, a page cache of
  up to 16 MB.
- The test's write was the first to fill that cache, so the 16.5 MB held afterwards is
  the cache, not the file. It does not grow with the file's size.
- What the writer holds on its own is its flush buffer, `FLUSH_BYTES` (16 chunks of
  256 KB), plus the incoming piece: about 5 MB.
- A read holds its 4 MB range plus SQLite's row buffer.

**Proposed fix.**
- Restate the budget as memory above a warm page cache, which this row measured at 5 MB
  for writes and 4.7 MB for reads.
- Halve `FLUSH_BYTES` to 8 chunks.
- Read ranges of at most 2 MB in P1-15b's export.
- Separately, decide the page cache size for the browser:
  - 16 MB is about a fifth of the Wasm memory the app uses at `Ready` (74 MB);
  - `PRAGMA cache_size = -4096` would cap it at 4 MB;
  - the cost of a smaller cache to the scan and the index load must be measured first.

**Owner:**
- P1-15b, for the read ranges.
- P1-17, for the budget wording (done: storage.md measures above a warm page cache), and
  P1-15c for the cache size and `FLUSH_BYTES`.

### Database size against file bytes (1.3 times)

**Measured.**
- 28.1 MB of database for 16.2 MB of files: 1.74 times. The freelist is not counted.
- 53.3 MB, or 3.29 times, once the vault has stored every note's document. The budget
  speaks of files, so the miss is the 1.74.

**Cause.**
- `fs_chunk` is a `WITHOUT ROWID` table. Its rows are stored like index entries, which
  keep at most about 1,000 bytes of a row in the B-tree page on 4 KB pages; the rest goes
  to overflow pages.
- A note of 2.6 KB, the average here, therefore takes a whole 4 KB overflow page of its
  own, mostly empty.
- SQLite's documentation advises `WITHOUT ROWID` only for rows under about a twentieth of
  a page.
- Checked with Python's `sqlite3` on the same vault, for the chunk table alone:

| Page size | `WITHOUT ROWID` | rowid table |
|---|---|---|
| 4 KB | 1.69 times | 1.33 times |
| 8 KB | 2.60 times | 1.26 times |

**Proposed fix.**
- Make `fs_chunk` a rowid table with a unique index on `(entry, seq)`, or keep files under
  a page inline in their `fs_entry` row.
- Both need a schema migration of existing browser vaults, which is why it is not done
  here.
- With a rowid table and 4 KB pages, the chunk table lands at 1.33 times. That is just
  over the budget once `fs_entry` is added, so the budget should be checked again then.
- Document state (the 3.29 figure) is not file bytes. It is about 5 KB per note on
  average and is not budgeted.

**Owner:** P1-15c, opened by P1-17. It touches the schema P1-15a persists.

### Live preview: dropped frames, long tasks, plugin rebuilds

**Measured** on the 10,000-line note, while other builds ran on the same 4 cores:
- 2 to 4 dropped frames of about 2,070;
- 2 long tasks, the longest 103 ms;
- plugin rebuild p95 1.1 ms and max 14.5 ms.

P1-06a measured none, none, 0.2 to 0.4 ms and 6 to 8 ms with the same script. Source
mode, measured in the same run, had no dropped frames or long tasks.

**Cause.** Not established. The frame work's p95 (6.9 to 7.9 ms) is 2 to 4 times
P1-06a's, which points at the shared machine more than at the code.

**Proposed fix.** Measure again on the reference laptop before changing anything. If the
max rebuild stays above 6 ms there, lower the parse budget, which is 5 ms now.

**Owner:** P5-09b, the cross-platform performance pass.

## Not measured, and why

| Budget | Why not | Owner |
|---|---|---|
| Native storage budgets (open, list, read, write, import, rename) | Native storage is in memory until the real-folder backend exists | P2-04 |
| Outside edit to `StorageEvent` | Needs the file watcher | P2-04 |
| Export throughput | Export is not built (P1-15b built it after this row was planned) | P1-15c |
| Leader takeover | Followers and forwarding are not built in the app | P1-01d, opened by P1-17 |

## The document model's questions

- **State vector growth** (document-model.md, open question 1).
  - Setup: 2,000 editor sessions on one note, with a restart before each, and an outside
    edit every tenth session (`vault::tests::sessions::state_vector_growth_over_many_sessions`).
  - Result: 2,201 clients in the state vector, a 19.7 KB state vector, and a 50 KB
    document for 4.5 KB of text.
  - Cost: `open_doc` then takes 2.4 ms and a keystroke (`apply_update`) 0.45 ms. That is
    about 9 bytes a client, as the note expected.
  - At one session a day, a note reaches that in five years. Nothing to change before
    sync (P4) adds more clients; the test asserts at most about 12 bytes a client.
- **Lazy documents and memory.**
  - The index build decodes documents without keeping them.
  - `open_doc` takes p50 0.1 ms and p95 0.6 ms on the web, and each opened document stays
    in memory, 7.3 KB on average (500 opened).
  - Nothing evicts them, so opening all 5,000 notes would hold about 37 MB. That is not a
    budget today. The P1-17 gate left it to P5-09b, when phones are measured.
- **`create_note` costs grow with the vault.**
  - Measured: 3.4 ms at 1,000 notes and 40 ms at 5,000 natively; 69 to 83 ms on the web.
  - Cause: every change recomputes the vault's whole view. A Callgrind profile split the
    time as `view::compute` 50 percent, `VaultDoc::snapshot` 12, `new_note_rows` 14 and
    `Index::apply` 11.
  - Consequence: filling a 5,000-note vault through the app took 310 s.
  - No budget covers it. It is the document model's code, which this row was told not to
    change.
  - Proposed: update the view incrementally from the change's own paths. Owner: P1-02f,
    opened by P1-17.
- **The model lock during a rename with link rewriting.** Renaming `Hub.md` with 200 links
  rewritten takes 316 to 442 ms. That is under a second, but other requests wait for that
  long.

## Decisions this row was asked for

- **Persist the index on the web?** (index.md) No, for now. `Ready` comes 2.8 to 3.6 s
  after a reopen on this machine, with the index rebuilt. Look again when phones are
  measured (P5-09b).
- **Path-to-id cache in `SqliteStorage`** (storage.md, decision 3). Not needed. The
  recursive `list` and a folder rename meet their budgets without it.
- **`page_size = 8192`.** Not tried in the app, because it needs a migration. With the
  current `WITHOUT ROWID` table it would make the database larger (2.60 times; see above).

## How to reproduce

| Measurement | Command |
|---|---|
| The synthetic vault on disk | `cargo run --release -p robsidian-core --example synthetic_vault -- <dir> [notes=5000] [seed=42]` |
| Index budgets, native | `cargo test --release -p robsidian-core --lib -- --test-threads=1 five_thousand --nocapture` |
| `create_note` cost by vault size, native (`PERF_NOTES` sets the count) | the same command; the test is `five_thousand_notes_created_one_by_one` |
| State vector growth, native | `cargo test --release -p robsidian-core --lib -- state_vector_growth --nocapture` |
| Index budgets, web | `scripts/test-wasm-browser.sh --release --test index_browser -- --nocapture` |
| Storage budgets, documents, keystroke and `create_note`, web | `scripts/test-wasm-browser.sh --release --test perf_browser -- --nocapture` |
| App measurements and the regression check | `pnpm --filter web perf` (builds, then runs `apps/web/e2e/perf-5000.mjs`) |
| The same, keeping the seeded profile for later runs | `cd apps/web && pnpm build && PERF_PROFILE=/tmp/robsidian-perf node e2e/perf-5000.mjs` |
| Live preview budgets | `cd apps/web && pnpm build && node e2e/live-preview-perf.mjs` |
| Database size by table layout | `perf_browser` reports it; the page-size table above came from a Python `sqlite3` script over the synthetic vault, inserting each file in 256 KB chunks |

`perf-5000.mjs` fills the vault through the app's own `createNote`, which takes about five
minutes at today's `create_note` cost. With `PERF_PROFILE` the fill happens once.
`PERF_TRACE=1` prints the requests made before `Ready` and how long each waited.
`PERF_JSON=<file>` writes the results.

## The automated check

- `apps/web/e2e/perf-5000.mjs` fails only on a clear regression. Its `LIMITS`:
  - `Ready` 60 s
  - first paint 3 s
  - the tree's first rows 10 s
  - opening a note 2 s
  - a keystroke p95: 100 ms to the frame, 500 ms to synced
  - switcher: 2 s to open, 300 ms p95 per key
  - search 2 s
  - backlinks and outline 3 s each
  - rename 30 s
  - tree scroll p95 50 ms
  - Wasm memory 512 MB, page heap 256 MB, Wasm module 16 MB
- It is kept out of `pnpm e2e` because the first fill takes minutes. Run it with
  `pnpm --filter web perf`.
- The browser test `perf_browser` asserts, in release builds only:
  - opening the stores under 1 s
  - a read under 20 ms
  - a write under 100 ms
  - a folder rename under 100 ms
  - streaming peaks under 64 MB for writes and 16 MB for reads
  - a database under 2 times its files
- `index_browser` and the native `five_thousand` tests keep the index budgets as they
  were.
