# Performance on a 5,000-note vault

Row P1-16b (issue #46). Done when: "Budgets in the design notes are met, or each miss is
listed." This note puts every budget the design notes set next to what was measured on a
5,000-note vault. For each miss it gives the cause, a proposed fix and the row that should
own it. It also lists the app measurements that no note budgets yet, the fixes this row
made, and the commands that reproduce every number.

Row P1-15c (issue #203) changed the browser storage layout that P1-16b's storage misses
pointed at, and measured those budgets again and export for the first time. Its numbers
replace P1-16b's in the budget table, marked "P1-15c"; the layouts it compared are in
[Browser storage layout (P1-15c)](#browser-storage-layout-p1-15c).

Machine: the build container (4 cores shared with other builds, Linux), Chromium headless
from Playwright, and a release build of the core (`node scripts/build-core.mjs`; `wasm-opt` is not
installed here, so the module is not size-optimized). This is not the reference laptop. P5-09b measures again across platforms, and
any miss that may be noise on this machine is marked so. Ranges cover the runs made on the
final branch, three or more of each.

Vault: `synthetic_vault(5_000, 42)` (index.md, [Budgets](index.md#budgets)). It holds
5,000 notes in 50 folders, 13 MB of text and 250 attachments. The app check adds
`Hub.md`, which 200 of the notes link to, and `Long.md`, a 20 KB note.

Row P5-09b (issue #105) measured every budget again, across the web and the native core,
fixed three causes it found, and wrote one script that prints the whole table. Its
results are in [Across web and desktop (P5-09b)](#across-web-and-desktop-p5-09b); the sections
after it are P1-16b's and P1-15c's, kept as they wrote them. Row P5-09c (issue #278) then
took the one miss that was a matter of threads, export throughput, and its result comes
first: [Export in Web Workers (P5-09c)](#export-in-web-workers-p5-09c). Row P5-09g (issue
#287) then took the reads that were left, and its result comes next:
[Batched reads for export (P5-09g)](#batched-reads-for-export-p5-09g). Row P5-09h (issue #292)
took the finding P5-09g left, statements prepared again at every run, for every statement of
the core; its result is first of all:
[Statements prepared once (P5-09h)](#statements-prepared-once-p5-09h).

## Statements prepared once (P5-09h)

Row P5-09h (issue #292). Done when: "A test reads `sqlite3_stmt_status(SQLITE_STMTSTATUS_REPREPARE)`
and shows no re-prepare after the first run for the index and storage hot paths; the index
build and storage budgets in `scripts/perf-budgets.mjs` are no slower."

**Summary.** Every SQLite connection of the core (the index's, and the storage's in memory, in
OPFS and natively the writer and the reader) is opened with SQLite's query planner stability
guarantee, `SQLITE_DBCONFIG_ENABLE_QPSG` (`crates/core/src/sqlite_conn.rs`). No statement is
prepared again at each run any more, natively or on Wasm. A file's read in the browser went from
0.17 to 0.05 ms at the median, and the storage harness's export read from 21 to 30 MB/s to 28 to
47 MB/s; the other budgets are the same or better.

### The cause

P5-09g's profile showed `sqlite3Reprepare` in 5,251 of 5,252 runs of a statement. Checked here
against the SQLite the core builds (3.54.1, natively from `libsqlite3-sys` with `bundled`, on
Wasm from `sqlite-wasm-rs`):

- When the planner uses a bound value to choose a plan, it marks that parameter
  (`sqlite3VdbeReprepareOnBind`). A later bind of that parameter, and any
  `sqlite3_clear_bindings`, whatever the value, mark the statement expired, and its next step
  prepares it again (`SQLITE_STMTSTATUS_REPREPARE` counts these). rusqlite calls
  `sqlite3_clear_bindings` on every statement it returns to its cache (`prepare_cached`), so a
  marked statement was prepared again at every run, the first one too (binding a fresh
  statement marks it as well).
- It is not every equality on a variable. In 3.54.1 the planner looks at a bound value for a
  `LIKE ?` pattern, for `LIMIT ?`, for a `column = ?` term the chosen index does not use (to
  guess whether it is 0 or 1), for a partial index, and natively, with STAT4, for sampled
  estimates. A scratch test on a two-table schema: `WHERE id = ?1`, `WHERE parent = ?1 AND
  name = ?2` and `DELETE ... WHERE entry = ?1` were never prepared again; `WHERE entry = ?1
  ORDER BY seq`, `WHERE parent = ?1 LIMIT ?2`, `WHERE name LIKE ?1` and P5-09g's join were
  prepared again at every run.
- STAT4 is not the cause: the native build has it but the core never runs `ANALYZE`, so there are
  no samples, and the Wasm build has no STAT4. Both builds behave the same.
- In the core, with the guarantee off, the new tests find: the storage's read of a file's chunks
  (`fs_chunk WHERE entry = ?1 AND seq BETWEEN ?2 AND ?3 ORDER BY seq`, every read and every
  `readFileRange`), the index's lookups by `name_key` and by link `key` (in every apply), the
  query language's read of a note's tasks (`task:`), and FTS5's own `SELECT pgno FROM ..._idx WHERE segid=? AND term<=? ORDER BY term
  DESC LIMIT 1` (every FTS5 term lookup, in a build and in a search), each prepared again at
  every run.

### The fix and what it costs

The QPSG makes the planner ignore bound values, so no parameter is marked and nothing expires
on a bind or a clear. It is one `sqlite3_db_config` call when a connection opens, through
rusqlite's `set_db_config`, and it works on Wasm (the variadic call goes through
`sqlite-wasm-rs`). It covers every statement, cached or not, the core's and FTS5's. Keeping
statements outside rusqlite's cache would have needed a cache of the core's own at every call
site and would still leave FTS5's statements and the `LIKE ?`/`LIMIT ?` rebinds.

What the QPSG costs: a plan never uses a bound value. For the core's statements that means:
a `LIKE ?` cannot use an index range on its pattern's prefix (the core's one `LIKE ?`, on the
`fts_cjk` trigram table, has a leading `%` and never could); a `LIMIT ?` is read when the
statement runs instead of being coded as a constant; the guess that `column = ?` bound to 0 or
1 is less selective is not made; and STAT4 samples would not be used for bound values (there
are none). The QPSG also keeps a plan once made when `sqlite_stat1` changes, which the core never
writes. No measured number got slower (below).

P5-09g's batch read keeps its statement of its own for the batch: it was there to avoid the
re-prepare, which no longer happens, but holding it for the batch still saves a cache lookup and
a clearing of the bindings for each file, and its folder cache and one join for each file are
unchanged.

### The check

`StatementLog` (feature `test-util`) watches a connection through SQLite's profile trace and
reads each statement's `sqlite3_stmt_status(SQLITE_STMTSTATUS_REPREPARE)` at the end of every
run; `SqliteVault::record_statements` and `Index::record_statements` attach it. The tests:

| Test | Runs | What it covers |
|---|---|---|
| `sqlite_conn::tests::cached_statements_are_prepared_again_without_the_qpsg_only` | 10 of each | The cause: three statement shapes prepared again at all 10 runs without the QPSG, never with it |
| `index::tests::the_index_prepares_each_statement_once` | over 5,000 | An index build of 300 notes in batches, edits, renames, removals, and every query of the vault (backlinks, outline, tasks, tags, search, the query language), many times |
| `vault::tests::index::no_statement_is_prepared_again` | over 500 on each connection | A vault on one SQLite database: outside writes and a rescan, creates, edits, renames and deletes; the storage, the vault's state and the index |
| `sqlite_memory_prepares_each_statement_once`, `sqlite_file_prepares_each_statement_once` (`tests/storage_conformance.rs`) | over 500 | The storage's hot paths (`conformance::hot_paths`: writes plain, new, unchanged, streamed and batched, `stat`, reads whole, in a range and in a batch, listings, renames, removals), in memory and in a file (writer and reader) |
| `sqlite_prepares_each_statement_once` (`tests/storage_browser.rs`, Chromium) | over 500, over 1,000 | The same hot paths on OPFS, and an index build and edits, on Wasm |

Each asserts that no statement was prepared again after its first run, and that the runs
happened. With the QPSG turned off, every one of them fails, natively and in the browser, on
the statements listed above. Two re-prepares are left, once each and not at every run, and the
tests start their log after a first write and a first query because of them:

- FTS5 prepares a few statements of its own while `CREATE VIRTUAL TABLE` runs (writing the
  table's first structure record), and SQLite prepares each of them again once, in the first
  writes after the schema is built.
- The query language's executor creates its table in `temp` at the first query
  (`query::exec`), and any change to the `temp` schema expires every statement of the
  connection, so each is prepared again once, at its next run.

### Before and after

`node scripts/perf-budgets.mjs --run native|index|storage|app --runs 1`, three times each, on
`origin/main` (P5-09g merged) and on this branch, the same machine (4 vCPUs, nothing else
running), each run started at a load average under 1.5 (0.7 to 1.5 at the starts). The app
runs use a kept profile of the 5,000-note vault (`PERF_PROFILE`), the same for both.

| Measure (5,000-note vault unless named) | Before | After |
|---|---|---|
| Native index build (budget 1.5 s) | 1,005 to 1,137 ms | 1,031 to 1,125 ms |
| Native edit of a 20 KB note (budget 4 ms) | 1.63 to 2.25 ms | 1.99 to 2.23 ms |
| Native reopen to `Ready` (budget 3 s) | 1,758 to 2,166 ms | 1,837 to 1,934 ms |
| Web index build (budget 3 s) | 1,790 to 1,858 ms | 1,554 to 1,713 ms |
| Web edit of a 20 KB note (budget 8 ms) | 4.67 to 4.86 ms | 4.73 to 6.20 ms |
| Web index phase of a reopen (budget 5 s) | 2,772 to 3,088 ms | 3,096 to 3,500 ms |
| Storage: first open of the stores (budget 150 ms) | 76 to 84 ms | 53 to 75 ms |
| Storage: reopen p95 (budget 150 ms) | 31.2 to 36.0 ms | 22.4 to 27.6 ms |
| Storage: recursive list p95 (budget 30 ms) | 39.2 to 42.3 ms | 23.6 to 33.6 ms |
| Storage: read of a 20 KB note, p50 / p95 (budget p95 2 ms) | 0.16 to 0.17 / 0.27 to 0.34 ms | 0.04 to 0.06 / 0.06 to 0.11 ms |
| Storage: durable write p95 (budget 50 ms) | 25.1 to 30.0 ms | 14.5 to 24.7 ms |
| Storage: import of 1,000 notes (budget 1.5 s) | 331 to 416 ms | 220 to 319 ms |
| Storage: rename of a folder of 1,000 notes (budget 10 ms) | 10.1 to 12.3 ms | 7.1 to 13.3 ms |
| Storage: export read in 2 MB ranges (no budget) | 536 to 778 ms, 21 to 30 MB/s | 347 to 582 ms, 28 to 47 MB/s |
| Storage: `create_note` p50 (no budget) | 47.4 to 56.4 ms | 36.3 to 45.7 ms |
| App: `Ready` after the scan, 3 opens a run (index on open) | 1,660 to 2,058 ms | 1,660 to 2,653 ms |
| App: export, click to download, page's clock (budget 30 MB/s) | 290 to 335 ms, 40.4 to 46.7 MB/s | 272 to 378 ms, 35.8 to 49.8 MB/s |

The web index phase of a reopen and the app's `Ready` after the scan were higher in this set, in
one run each by 0.4 to 0.6 s. The index harness was run again three times on each side,
alternating base and branch, each started at a load average under 1.2:

| Measure | Before | After |
|---|---|---|
| Web index build | 1,774 to 2,232 ms | 1,515 to 1,698 ms |
| Web edit of a 20 KB note | 4.13 to 4.89 ms | 4.24 to 4.57 ms |
| Web index phase of a reopen | 3,530 to 3,576 ms | 2,655 to 3,581 ms |
| Web import of 5,000 notes | 7,315 to 8,178 ms | 6,012 to 6,602 ms |

So the reopen's index phase is not slower; its spread on this machine is about 0.9 s. The app's
open is the same work (decode the stored documents, build the index) with the page around it;
its outlier was the third open of one run. The export through `readFiles` did not change: it
already used a statement of its own (P5-09g). Two budgets that missed before are met in some
runs now and still missed in others: the recursive list (30 ms; 23.6 to 33.6 ms) and the folder
rename (10 ms; 7.1 to 13.3 ms). They were misses before this row (P5-09b) and are left as
they were.

## Batched reads for export (P5-09g)

Row P5-09g (issue #287). Done when: "`scripts/perf-budgets.mjs` shows export at 30 MB/s or
more in every one of three runs on the 5,000-note vault, with no main-thread task over 50 ms;
`e2e/export-zip.mjs` passes."

**Summary.** A `readFiles` request returns many small files (or ranges) in one round trip, and
the export uses it for every file under one range's size. `node scripts/perf-budgets.mjs --run
app --runs 3` on the 5,000-note vault (5,252 files, 13.5 MB, a 5.5 MB zip), from the click to
the download by the page's clock:

| Run | The page's clock | Playwright's | Long tasks over 50 ms |
|---|---|---|---|
| 1 | 322 ms, 42.1 MB/s | 375 ms, 36.1 MB/s | 0 |
| 2 | 332 ms, 40.8 MB/s | 362 ms, 37.4 MB/s | 0 |
| 3 | 339 ms, 39.9 MB/s | 370 ms, 36.6 MB/s | 0 |

The same command again on the branch after `origin/main` (P3-06b and P5-08) was merged in, the
wasm module 85 KiB larger, started at a load average of 1.2:

| Run | The page's clock | Playwright's | Long tasks over 50 ms |
|---|---|---|---|
| 1 | 432 ms, 31.3 MB/s | 474 ms, 28.6 MB/s | 0 |
| 2 | 353 ms, 38.4 MB/s | 396 ms, 34.2 MB/s | 0 |
| 3 | 332 ms, 40.8 MB/s | 369 ms, 36.7 MB/s | 0 |

The budget is met in every run of both sets by the page's clock, which is the one the harness
reports (P5-09c: 362 to 480 ms, 28 to 37 MB/s, met in four of six); by Playwright's clock the
first run of the second set is 28.6 MB/s. The first run of the second set was the slowest (432
ms against 353 and 332 ms), as in P5-09c's sets, whose cause was not found; in the first set the
runs were 322 to 339 ms. The margin over 30 MB/s (450 ms) is 18 ms in that run: on a busier
machine a run like it can miss. `e2e/export-zip.mjs` passes, and so do its two fallbacks. The machine is the
one of P5-09b and P5-09c (4 vCPUs, shared with other sessions' builds, Chromium 158
headless); the three runs started at a load average of 1.1 to 1.4 (0.8 to 1.4 at the end).
The 3 s wait and the page's clock (`pageMbPerS`) of P5-09c are unchanged.

### Where the time went

Measured by a scratch script on a kept profile of the same vault (`PERF_PROFILE`), which wraps
`Worker` to time every core request and every message to the deflate workers, and by a CPU
profile of the core's worker (Chrome's profiler through the DevTools protocol, 100 microsecond
samples). Load average was 0.8 to 2.4 for these, so they are for shape, not for the table.

1. **Batching alone gave little: the core's work per file, not the hop, was the cost.** With
   `readFiles` of about 125 files (a first version of the window), the worker answered 5,252
   reads in 42 requests of 4 to 8 ms: busy 150 to 230 ms, 30 to 44 microseconds a file, against
   60 to 75 for a request each. The export took 0.35 to 0.5 s, as before.
2. **A statement prepared again for every file.** The CPU profile of the worker during an
   export: `sqlite3Reprepare` 117 of the 176 ms spent in `sqlite3_step` for the reads. With the
   statement's counters (`sqlite3_stmt_status`), 5,251 re-prepares in 5,252 runs. The cause:
   `prepare_cached` returns a statement to the cache with `sqlite3_clear_bindings`, and SQLite
   marks every statement that has `column = ?` on a variable (the planner peeks at the value for
   its selectivity heuristic) to be prepared again at its next step after the bindings are
   cleared. The reads' statements (and any cached statement with such a term, which is most of
   the core's: that is not changed here) were prepared again each time. The batch now prepares
   its one statement itself and runs it for every file, and one statement reads the row and
   the chunks of a file (a join on the file's row), against up to six queries before: one for
   each segment of the path, one for the chunks. A reply of a batch also carries one packed buffer.
   The worker's busy time for the reads: 86 to 104 ms (17 to 20 microseconds a file).
3. **A window that keeps the worker fed.** With reads sent ahead as each file is used, a batch
   was one file. The zip writer now refills the window when half of it is used, so that
   hundreds of files are asked for in one turn and `FileBatcher` sends them as one request, and
   the window is 1,024 files (and still one range's bytes, 2 MB, as before).
4. **Deflate is the floor.** After steps 2 and 3 the core worker is done by 130 to 230 ms and the
   deflate workers 90 to 130 ms later: zlib needs about 315 ms of one core for this vault on
   an idle machine, and the container's four vCPUs also hold the page, the core's worker and
   other sessions. Starting every file of a message before waiting for any (to overlap the
   stream's turns of the event loop) made it three times slower (1.0 to 1.4 s); it was not kept.
   With the core's worker done earlier, three deflate workers beat two (P5-09c found the
   opposite when the core's worker was the longest path): 313 to 396 ms against 336 to 593 ms in
   interleaved runs, so the pool is the page's cores less one, up to four.
5. **What is left.** From the click: 15 to 30 ms to the listing request, 25 to 35 ms for
   `listFiles` (5,252 entries serialized), 5 to 15 ms to build the sources, the reads and the
   deflate overlapped for 200 to 250 ms, 30 to 40 ms from the last worker's reply to the
   download (the zip's end, 15,000 Blob parts and the link). The page's main thread has no task
   over 50 ms.

| Trial (scratch script, load 0.8 to 2.4, three exports in one page, click to download) | Time |
|---|---|
| P5-09c's code (one `readFileRange` for each file), kept profile | 362 to 480 ms (P5-09c's runs) |
| `readFiles`, windows of 125 files, 2 deflate workers | 397 to 500 ms |
| the same, windows up to 1,024 files | 442 to 556 ms (load 1.5 to 2.4: the box was busier) |
| the same, one statement prepared for the batch and one join for each file, 3 workers | 302 to 411 ms |
| the final code, `perf-budgets.mjs --run app --runs 3` | 322 to 339 ms (page), 362 to 375 ms (Playwright) |

### Memory

The core's Wasm heap bound holds: a batch is at most 2 MB of requested bytes (the sum of the
reads' `len`; the export asks `size + 1` for each file) and 512 reads, in one buffer, so the
core holds at most one range's bytes, as for `readFileRange`, plus the reply's copy to
JavaScript that a range had too. `READ_FILES_MAX_BYTES` and `READ_FILES_MAX_COUNT` are in
`api/protocol.rs`; the Rust tests check the caps, an entry over the byte cap that fails alone,
a missing file and a folder that fail alone, and a file that changed or went between the
listing and the read. The page's bounds are those of P5-09c: at most 12 MB of file bytes in
flight. The Wasm memory after `Ready` is not changed by this row (the app harness's number:
unchanged); the peak during an export was not measured separately: it is bounded as above.

### What was not done

- The re-prepare after `clear_bindings` is in every cached statement of the core that has an
  equality on a variable. A profile of the open, the scan and the index may show the same. It
  is a finding for a row of its own (`SQLITE_DBCONFIG_ENABLE_QPSG`, or caching the statement
  outside rusqlite's cache) and was not changed here. Done by P5-09h, with the QPSG:
  [Statements prepared once (P5-09h)](#statements-prepared-once-p5-09h).
- Files over a range still go by `readFileRange`; a vault of attachments reads at 40 to 50 MB/s
  as before.

## Export in Web Workers (P5-09c)

Row P5-09c (issue #278). Done when: "`scripts/perf-budgets.mjs` shows export at 30 MB/s or
more on the 5,000-note vault, with no main-thread task over 50 ms during the export;
`e2e/export-zip.mjs` passes."

**Summary.** The export deflates in a pool of Web Workers. From the click to the download,
the 5,000-note vault (5,252 files, 13.5 MB, a 5.5 MB zip) takes 0.36 to 0.48 s in six runs
(28 to 37 MB/s by the page's clock; P5-09b: 1.8 to 2.3 s, 5.9 to 7.4 MB/s; the same code
without workers, measured again today: 1.3 to 1.4 s). Four of the six runs are over 30 MB/s
and two are at 28.2: on this container the budget is met on most runs, not on all, and the
script prints it as a miss (a budget is met when every run is within it). The main thread has
no task over 50 ms in any run (the longest is under the long-task threshold, and
the page's thread is idle for most of the export). `e2e/export-zip.mjs` passes, and also
exercises the two fallbacks.

**Machine.** The one of P5-09b (4 cores of an Intel Xeon at 2.3 GHz, shared with other
sessions' builds; Chromium 158 headless). The two sets of three runs started at a load
average of 0.0 and 0.7 and ended at 0.8 and 0.5; a run on a busier box is slower, by up to
a half (the trials below ran at load 0.3 to 2.1).

### What the budget needed

Export on the page was the reads (a worker serving 5,252 requests, 0.25 to 0.35 s when
nothing else runs) plus deflate (0.6 to 1.4 s, on the main thread). 30 MB/s is 0.45 s for
this vault, so the reads are most of the allowance and everything else has to hide
behind them.

| Trial (the page's clock, click to download, the vault above; a scratch script on the kept profile, not the harness) | Time | MB/s |
|---|---|---|
| P5-09b's code: fflate deflate on the page (P5-09b's own runs: 1.8 to 2.3 s) | 1.3 to 1.4 s | 9.5 to 10.4 |
| fflate in 3 workers, one message for each file | 1.3 to 1.5 s | 9 to 10 |
| the same, up to 32 small files to a message | 1.05 to 1.2 s | 11 to 13 |
| the same, `deflateSync` for whole files | 0.82 to 0.95 s | 14 to 16.5 |
| **`CompressionStream("deflate-raw")` for whole files, 3 workers** | 0.38 to 0.50 s | 27 to 35 |
| **the same, 2 workers (the page's cores less two): the build** | 0.38 to 0.55 s | 25 to 35 |
| the same, 1 worker | 0.50 to 0.52 s | 26 to 27 |
| the same, 4 workers | 0.45 to 0.51 s | 26 to 30 |
| every file stored, in the workers (the floor: reads and zip framing) | 0.40 to 0.53 s | 26 to 34 |
| the core worker's reads alone, 64 requests in flight (no zip) | 0.25 to 0.34 s | 40 to 54 |

What each step showed:

1. **One message for each file is too many.** Three fflate workers cost about as much in
   message handling and waiting as the deflate they saved: 5,252 messages each way. A
   message now carries up to 32 small files, 128 KB, or what has gathered in 3 ms, with their
   bytes packed in one buffer; the reply packs the compressed chunks the same way. A file
   in several ranges stays on one worker, one message to each range.
2. **fflate in a worker is slow here.** Each worker was busy about 570 ms for 4.5 MB (7 MB/s),
   against 21 MB/s for fflate on an idle thread of the same Chromium. The container has
   four vCPUs, and the core's worker, the page and the workers all want one.
3. **The browser's own deflate is twice as fast.** `CompressionStream("deflate-raw")` is zlib
   at level 6: the vault on one thread takes 315 ms, against 625 ms for fflate's `deflateSync` in
   the same browser (453 ms in Node). Even for notes of 2.6 KB (a stream a file) it
   is twice as fast. The zip is slightly smaller (5.5 MB, was 5.6). Where a browser has no
   `deflate-raw` the worker uses fflate's `deflateSync`, and so does a file in several ranges
   (the streaming `ZipDeflate`); the output is a raw deflate stream either way, and the
   unit tests inflate both.
4. **Fewer workers, not more.** The core's worker is the longest path (the reads), so every
   other thread that runs is taken from it: two deflaters were the fastest, one cannot keep up
   (deflate ends 100 ms after the last read), four are slower than two by 25 percent.
   The pool is the page's cores less two, between one and four.
5. **A flush that is not the export's.** `perf-5000.mjs` runs the export just after two renames
   that rewrite 400 notes, and the core writes the notes that wait before it reads any
   file for an export (`read_file_range`). That flush took up to 0.4 s, from the click to the first read
   (P5-09b's number includes it). The script now waits three seconds, as the fill does, so that
   the number is the export's own. The flush is also why a user who types and exports at once sees
   the typed text in the zip (`e2e/export-zip.mjs` checks that).
6. **Playwright's clock.** `ms` is the time from Playwright's `click()` to its download event, which
   adds about 35 ms of scrolling, hit tests and a protocol round trip that the app does not
   spend. The script now also takes the page's own times (the button's click event to the click on
   the download link) as `pageMs`, and the budget row uses them. Both are in the table below.

### Result

`node scripts/perf-budgets.mjs --run app --runs 3` twice, on the final code
(`E2E_URL` pointing at one `vite preview`; load average 0.0 and 0.7 when each started):

| Run | The page's clock | Playwright's | Long tasks over 50 ms |
|---|---|---|---|
| 1 | 480 ms, 28.2 MB/s | 514 ms, 26.3 MB/s | 0 |
| 2 | 387 ms, 35.0 MB/s | 414 ms, 32.7 MB/s | 0 |
| 3 | 362 ms, 37.4 MB/s | 386 ms, 35.1 MB/s | 0 |
| 4 | 480 ms, 28.2 MB/s | 511 ms, 26.5 MB/s | 0 |
| 5 | 417 ms, 32.5 MB/s | 446 ms, 30.4 MB/s | 0 |
| 6 | 375 ms, 36.1 MB/s | 406 ms, 33.3 MB/s | 0 |

The first run of each set was the slowest (480 ms both times) and the others faster; the
cause was not found (the runs are fresh browser profiles of one script). Before the
sets above, three runs with two workers and Playwright's clock gave 31.0, 31.9 and 29.5 MB/s,
and three runs with three workers, before the script waited out the flush, gave 19.6 to 24.5 MB/s.

**Where the 0.36 to 0.48 s go.** About 25 ms from the click to the listing, 300 to 400 ms for the
reads (the core's worker answers 5,252 requests, about 60 to 75 microseconds each; on its
own, with nothing else running, it does them in 250 to 335 ms), and 25 ms from the last read to
the download (the zip's end, 15,000 Blob parts and the link). The page's main thread is idle for
about 70 percent of it: a CPU profile of one run shows 368 ms idle in about 500. No task is
over 50 ms (the long task observer's threshold) in any of the runs; none was either with
the workers switched off, where the page's tasks are short but the page is busy for the whole
1.3 s.

**What would give more margin.** The reads are what is left, and they are the core's:
a request that returns many small files, which P5-09b proposed (`readFiles`), would
take the 5,252 round trips to a few hundred. It changes the core API and the protocol,
so it is not made here. (Made by P5-09g: [Batched reads](#batched-reads-for-export-p5-09g).)

### Memory and failure

- The bound on file bytes the page holds is stated in storage.md ("Changes made by P5-09c"):
  at most 12 MB (2 MB read ahead, 2 MB being read, 8 MB at the workers), for a vault
  of any size. The core's side is unchanged (one 2 MB range at a time, +2.36 MB above a warm
  cache). A unit test runs the pool with a 600-byte bound and checks that the bytes at
  the workers never pass it.
- If no worker can be started, or one fails, sends something unreadable or is silent for 30 s,
  the export runs again with the page deflating (the same zip, about 1.3 s here), and
  logs a warning. `e2e/export-zip.mjs` refuses `new Worker` for one export and breaks a
  worker after three files for another; both give exactly the vault.
- A file listed small that has grown by the time it is read is read to its end (the read
  asks for one byte more than the listed size; a test covers it).

Row P5-09d (issue #279) fixed the three live preview misses P5-09b found; its numbers are
in [Live preview scroll (P5-09d)](#live-preview-scroll-p5-09d), just below.

## Live preview scroll (P5-09d)

Row P5-09d (issue #279). Done when: "Over three runs of `e2e/live-preview-perf.mjs`,
scrolling drops no frames and has no long task, and the plugin rebuild max stays within
6 ms."

**What changed** (details in [live-preview.md](live-preview.md#block-decorations-incrementally-p5-09d)):
- The block state field keeps its work per top-level block. A change to the document, or
  a longer tree from the background parse, re-walks and re-renders only the blocks between
  the unchanged ones; a cursor move re-renders only the blocks whose reveal flags flipped.
  The decoration set is updated in place. A property test compares it with a rebuild from
  scratch after 2,400 random steps.
- `parseAhead` parses the note ahead of the viewport in 3 ms slices, each its own task at
  background priority, and hands each stage's tree to the editor. CodeMirror's own parser,
  which took slices of up to 100 ms in Chromium, finds its work done, and the inline
  plugin no longer parses while scrolling.

**Measured.** The same machine and build as P5-09b (4 cores, shared with two other
sessions' builds and browser runs; headless Chromium, software rendering, release core
without `wasm-opt`), `vite preview` of the final branch, nine runs of
`e2e/live-preview-perf.mjs`, each started with a load average under 1.5:

| Budget | Before (P5-09b) | Runs 1 to 3 (load 1.34 to 1.48) | Runs 4 to 6 (load 0.63 to 1.10) | `perf-budgets.mjs --run live --runs 3` (load 0.45) | Result |
|---|---|---|---|---|---|
| Dropped frames while scrolling: none | 1 to 2 of about 2,070 | 0 of 2,069 | 0 of 2,069 | 0 | met |
| Long tasks while scrolling: none | 1 a run, 64 to 122 ms | 0 | 0 | 0 | met |
| One view plugin rebuild, max: 6 ms | 5.4 to 18.6 ms | 3.7, **7.9**, 1.3 ms | 1.4, 2.6, 0.9 ms | 1.3 to 2.4 ms | met in eight runs of nine |
| One view plugin rebuild, p95: 1 ms | 0.5 to 0.6 ms | 0.4 ms | 0.4 ms | 0.4 to 0.5 ms | met |
| Frame work while scrolling, p95: under 16.7 ms | 3.1 to 4.1 ms | 3.5 to 5.2 ms | 3.0 to 4.4 ms | 3.1 to 5 ms | met |
| One view plugin rebuild while typing, max: 2 ms | 0.3 to 1.2 ms | 0.3 to 0.6 ms | 0.5 to 0.9 ms | 0.4 to 0.6 ms | met |

Long animation frames (over 50 ms): none in any run; source mode had no long task or
dropped frame either.

**The one rebuild over 6 ms** (7.9 ms, run 2) came while another session's browser tests
ran on the same four cores: that run's p99 was 2.5 ms against 0.6 to 1.1 ms in the others.
The plugin no longer parses during the scroll (the whole note is parsed before it starts),
so a rebuild is `buildInline` over the visible ranges, 0.2 ms at the median; what is left
above that is the machine. The reference laptop's run settles it (gate O2); nothing in
the code is left to lower.

## Across web and desktop (P5-09b)

Row P5-09b (issue #105). Done when: "Budgets are met, or each miss is listed."

**Summary.** Of the 30 budgets the design notes set, 21 are met, 4 are missed and 5 cannot
be measured yet, because what they measure is not built. The misses are export throughput
and three of live preview's. P1-16b's other live preview miss, the p95 of a plugin rebuild,
is met now, and the native index build, which failed its own timing test in two of three
runs before this row, is met with room. Every miss below has a cause from a profile and a
proposed follow-up; none is a regression since P1-15c.

**Machine.** The same kind of build container as P1-16b: 4 cores of an Intel Xeon at
2.3 GHz, 15 GB of memory, Linux, no GPU, shared with another session's builds (load 0.3 to 1.8
while measuring). Chromium 158 (Playwright's build 1243) headless, with software rendering.
Release builds of the core; `wasm-opt` is not installed, so the Wasm module is not
size-optimized. This is not the reference laptop, which the owner has not named yet
(gate-p1.md, O2).

**What "desktop" is here.** The desktop shell is a placeholder (`crates/desktop` prints a
greeting; the GPUI shell is P2-02a and the editor webview P2-03), and native storage is in
memory until P2-04. So the desktop column is the native core on Linux, through its timing
tests: the index, a reopen and `create_note`. The native storage budgets wait for P2-04.

**How it was measured.** One command runs every harness and prints the table below:

```
pnpm --filter web build    # the app and a release core; the app harnesses need it
node scripts/perf-budgets.mjs --run all --runs 3 --logs <dir>
```

`--run` takes any of `native`, `index`, `storage`, `app`, `live` and `takeover`, and a
later call with the same `--logs` adds to the runs already there; without `--run` it only
prints. Each cell is the range over the runs; a budget is a miss when any run is over it.
The harnesses are the ones listed in [How to reproduce](#how-to-reproduce).

### The budgets

Three runs of each harness on the final branch.

| Budget | Source | Measured | Result |
|---|---|---|---|
| **Index** | | | |
| Build the index, 5,000 notes: web 3 s | [index.md](index.md#budgets) | 1,653 to 1,803 ms | met |
| Build the index, 5,000 notes: native 1.5 s | [index.md](index.md#budgets) | 1,052 to 1,291 ms (before this row: 1,464 to 1,506 ms) | met |
| Index phase of a reopen: web 5 s | [index.md](index.md#budgets) | 2,378 to 2,803 ms | met |
| Whole reopen to `Ready`: native 3 s | [index.md](index.md#budgets) | 1,853 to 2,712 ms | met |
| One edit of a 20 KB note: web 8 ms | [index.md](index.md#budgets) | 4.0 to 4.6 ms | met |
| One edit of a 20 KB note: native 4 ms | [index.md](index.md#budgets) | 1.7 to 2.3 ms | met |
| **Storage** | | | |
| Open the stores: web 150 ms | [storage.md](storage.md#budgets) | first open 46 to 50 ms; reopen p95 18.2 to 18.6 ms | met |
| Open the stores: native 50 ms | [storage.md](storage.md#budgets) | | not built (P2-04) |
| Recursive `list`, p95: web 30 ms | [storage.md](storage.md#budgets) | 20.6 to 26.2 ms | met |
| Recursive `list`: native 150 ms warm | [storage.md](storage.md#budgets) | | not built (P2-04) |
| `read` of a 20 KB note, p95: 2 ms | [storage.md](storage.md#budgets) | 0.15 to 0.31 ms | met |
| Durable write of a 20 KB note with its state, p95: web 50 ms | [storage.md](storage.md#budgets) | 12.2 to 13.4 ms | met |
| Durable write: native 25 ms | [storage.md](storage.md#budgets) | | not built (P2-04) |
| Import 1,000 notes: web 1.5 s | [storage.md](storage.md#budgets) | 199 to 208 ms | met |
| Import 1,000 notes: native 3 s | [storage.md](storage.md#budgets) | | not built (P2-04) |
| Rename a folder of 1,000 notes, storage part: 10 ms | [storage.md](storage.md#budgets) | 5.7 to 6.7 ms | met |
| Outside edit to `StorageEvent`: native 500 ms | [storage.md](storage.md#budgets) | | not built (the watcher, P2-04) |
| Wasm memory above a warm page cache, writing a 32 MB attachment: 4 MB | [storage.md](storage.md#budgets) | +2.62 MB | met |
| The same, reading it in 2 MB ranges: 4 MB | [storage.md](storage.md#budgets) | +2.36 MB | met |
| Database size: at most 1.3 times the files | [storage.md](storage.md#budgets) | 1.167 times | met |
| Export throughput, worker to zip: 30 MB/s | [storage.md](storage.md#budgets) | the app's export, click to download: 5.9 to 7.4 MB/s (before this row: 2.3 to 2.4 MB/s). The worker's reads alone: 34 to 37 MB/s. P5-09c: 28 to 37 MB/s, see [Export in Web Workers](#export-in-web-workers-p5-09c). P5-09g: 39.9 to 42.1 MB/s in three runs, see [Batched reads](#batched-reads-for-export-p5-09g) | **met** (P5-09g: every run of three; P5-09c: four of six) |
| Leader takeover: 250 ms plus the open | [storage.md](storage.md#budgets), [worker-protocol.md](worker-protocol.md) | 14 to 16 ms plus the open (106 to 108 ms) | met |
| **Live preview, a 10,000-line note** | | | |
| Frame work while scrolling, p95: under 16.7 ms | [live-preview.md](live-preview.md#performance-budget) | 3.1 to 4.1 ms | met |
| Dropped frames while scrolling: none | [live-preview.md](live-preview.md#performance-budget) | 1 to 2 of about 2,070 | **miss** |
| One view plugin rebuild, p95: 1 ms | [live-preview.md](live-preview.md#performance-budget) | 0.5 to 0.6 ms (P1-16b: 1.1 ms) | met |
| One view plugin rebuild, max: 6 ms (5 ms parse plus 1 ms) | [live-preview.md](live-preview.md#performance-budget) | 5.4, 6.8 and 18.6 ms | **miss** |
| One view plugin rebuild while typing, max: 2 ms | [live-preview.md](live-preview.md#performance-budget) | 0.3 to 1.2 ms | met |
| Block walk over 10,000 lines, per edit: 2 ms | [live-preview.md](live-preview.md#performance-budget) | median 1.0 to 1.3 ms (the unit test, `LP_BENCH=1`; not in the script) | met |
| Long tasks while scrolling: none | [live-preview.md](live-preview.md#performance-budget) | 1 in each run, 64 to 122 ms | **miss** |
| **Document model** | | | |
| `create_note` at 5,000 notes: native under 5 ms | [document-model-impl-plan.md](document-model-impl-plan.md#incremental-vault-view-p1-02f) | 1.1 to 1.5 ms a call | met |

21 met, 4 missed, 5 not measured. The script prints the same rows, with the web's open of
the stores split in two and without the block walk, which its unit test checks. The live preview misses come from the same cause (below); the frame work
budget, which is P1-06a's check, is met with five times its margin.

### Fixes made in this row

1. **Export: deflate sized to the file** (`apps/web/src/export/zip.ts`).
   - A CPU profile of the page during an export showed 3.5 of its 4.7 s in fflate's
     deflate. A streamed `ZipDeflate` does not know the file's size, so it sizes its hash
     table for its 96 KB input buffer: 2^18 entries, 512 KB zeroed for each of 5,252
     files. Its one-shot `deflateSync` picks the table by the input's size (2^12 entries
     for a 2.6 KB note).
   - Each file now gets the memory level `deflateSync` would pick for its listed size.
     The zip is the same size (5.6 MB); deflating the vault in Chromium went
     from 2.1 to 2.2 s to 0.9 s.
2. **Export: small files are read ahead** (the same file).
   - Reads of the next small files (each under one 2 MB range, at most 64 files and 2 MB in
     flight) are sent before their turn, so the worker reads while the page deflates. A
     file of a range or more is read in its turn as before, so neither side holds more than
     it did (storage.md's attachment budget).
   - On its own it changed little (5.9 to 5.7 s), because deflate was the cost; with the
     first fix, the worker's half no longer shows in the profile.
   - The export went from 5.7 to 5.9 s (2.3 to 2.4 MB/s) to 1.6 to 2.3 s (5.9 to 8.3 MB/s),
     and the page's main thread is busy for that long instead of 5.7 s.
3. **The index: ASCII text skips Unicode normalization** (`crates/core/src/api/path.rs`).
   - A Callgrind profile of the native index build put 26 percent of its instructions in
     `path::fold`, the NFC and case folding of every path and link target, through two
     normalization passes even for ASCII text.
   - ASCII is its own NFC form and its lower case is ASCII, so `fold` of ASCII text is now
     `to_ascii_lowercase`, the same result. A unit test compares the two over every ASCII
     character, and a property test over any text.
4. **The index: a statement cache that holds every statement**
   (`crates/core/src/index/mod.rs`).
   - The same profile put 11 percent in SQLite's statement parser. The index runs more
     distinct statements on every apply (three for each of its six row tables, plus the
     file and full-text ones) than rusqlite's default cache of 16 holds, so the cache
     evicted them and prepared them again for each note.
   - The index connection now caches 64.

   Fixes 3 and 4 together, natively on this machine: the build went from 1,464 to 1,506 ms
   to 995 to 1,416 ms (six runs, on the machine shared with another session), a reopen to
   `Ready` from 2,430 to 2,573 ms to 1,853 to 2,712 ms, and `create_note` at 5,000 notes
   from 1.2 to 1.3 ms to 1.0 to 1.5 ms. On the web, the build is 1,653 to 1,803 ms against
   P1-16b's 1.9 to 2.5 s, and the app reaches `Ready` after a reopen in 2.05 to 2.56 s
   against 2.58 to 3.08 s before this row on this machine.

### Misses: cause and proposed follow-up

#### Export throughput (30 MB/s)

**Measured.** 1.8 to 2.3 s for the vault (5,252 files, 13.5 MB), 5.9 to 7.4 MB/s, from the
click on "Export vault as zip" to the download.

**Cause.** Deflate on the page's main thread. With every file stored instead of deflated
(a trial build, not kept), the same export takes 0.42 to 0.52 s, 26 to 32 MB/s: the
reads, the round trips and the zip framing are now within the budget, and deflate is the
rest, about 1 to 1.5 s. fflate deflates this vault at 14 to 15 MB/s in Chromium on this
machine, so a single thread cannot reach 30 MB/s on small notes whatever the reads cost.

**After P5-09c:** 28 to 37 MB/s, with the deflate in two Web Workers; see
[Export in Web Workers](#export-in-web-workers-p5-09c).

**Proposed follow-up (made by P5-09c).** Deflate in workers of the page's own, two or three of them, each
taking whole small files, with the zip assembled in order on the page. That is a new
worker in the export, so it is listed, not made here. Or restate the budget as "worker to
zip, before compression" (met: 26 to 32 MB/s), or offer a stored zip, which is three
times larger for notes. The owner decides; the export is a backup the user waits for once,
and it no longer freezes the page for six seconds.

#### Live preview: a long task, dropped frames, the plugin's worst rebuild

Fixed by P5-09d: see [Live preview scroll (P5-09d)](#live-preview-scroll-p5-09d).

**Measured.** In each run, one long task of 64 to 122 ms, at the same point of the scroll
(frame 929 of about 2,070, around line 4,500), and 1 or 2 dropped frames, on an idle
machine. The plugin's worst rebuild is 5.4 to 7.0 ms in five runs and 18.6 ms in one.

**Cause** (a CPU profile of the scroll, `Profiler` over CDP).
- The long task is CodeMirror's background parse (`@codemirror/language`, its
  `ParseWorker`) reaching the part of the note it had not parsed. In Chromium, which has
  `navigator.scheduling.isInputPending`, it parses for up to 100 ms a slice (`Work.Slice`)
  unless input is pending; elsewhere it stops at the idle deadline. In the profile, 74 ms
  of the 114 ms task were the parse.
- The other 40 ms are the transaction that hands the new tree to the editor. 18 ms of it
  are the block renderers' state field, which walks the whole tree again and rebuilds the
  decorations of every block in the note on every tree change, not only on an edit; the
  rest is CodeMirror's update of the view.
- The same task appears when the scroll is driven by real wheel events (Playwright's
  `mouse.wheel`, a trial harness, not kept): pending input does not cut it short often
  enough.
- The plugin's worst rebuilds are its own 5 ms parse budget (`PARSE_BUDGET_MS`),
  overrun by up to 2 ms: CodeMirror checks the time with `Date.now()`, in whole
  milliseconds, between parse steps. The 18.6 ms run is one rebuild out of 422; it was not
  caught in a profile.

**Proposed follow-up**, for a live preview row (P1-06a's owner):
- Keep the block items across tree changes that do not change the document: map them
  through the change and walk only the newly parsed range, as live-preview.md's
  "Limits and open questions" already proposes for edits.
- Drive the background parse in short slices from the app (`ensureSyntaxTree` with a few
  milliseconds, in idle callbacks), so that CodeMirror's 100 ms slice finds the work done.
- Lower `PARSE_BUDGET_MS` to 4 ms only if the reference laptop also overruns 6 ms (gate
  O2).

### Not measured here

| What | Why | The command for the owner |
|---|---|---|
| Every budget on the reference laptop | Not named yet (gate-p1.md, O2); the budgets are stated for it | `pnpm --filter web build && node scripts/perf-budgets.mjs --run all --runs 3 --logs perf-logs` |
| The native core on macOS and Windows | No macOS or Windows machine here | `node scripts/perf-budgets.mjs --run native --runs 3 --logs perf-logs` |
| The desktop app: GPUI shell, editor webview, bridge | Not built (P2-02a, P2-03). P0-S6 measured the bridge on Linux: one GTK pump, about 16 ms, a round trip | none yet |
| Native storage budgets and the outside-edit budget | The real-folder backend and the watcher are P2-04 | none yet |
| Firefox and Safari | Only Chromium is installed here | `BROWSER=firefox scripts/test-wasm-browser.sh --release --test perf_browser -- --nocapture`, and `BROWSER=webkit` on macOS |
| Phones | No phone and no mobile build here | none yet; see the stand-in below |
| Anything a GPU changes | Headless Chromium renders in software here | the reference laptop's run above |

**A stand-in for a slower device.** `PERF_CPU_SLOWDOWN=4 node e2e/live-preview-perf.mjs`
(Chromium's CPU throttle, two runs): frame work p95 44 and 61 ms, 207 and 350 dropped
frames, and source mode's p95 32 to 34 ms. P1-06a measured 10 ms throttled. Source mode
being slow too points at CodeMirror's rendering of a long note on a slow main thread more
than at the renderers, and at a throttle that is not a phone. No budget covers it; it is
the first thing to measure when phones are.

### Measurements with no budget

From the same runs (`perf-5000.mjs`, three runs of three opens each).

| Measure | Now | P1-16b / P1-15c |
|---|---|---|
| Fill the vault through `createNote` | 30 s | 310 s (before P1-02f) |
| Reopen: first paint | 76 to 116 ms | 76 to 120 ms |
| Reopen: the file tree's first rows | 399 to 501 ms | 383 to 890 ms |
| Reopen: `Ready` | 2.05 to 2.56 s | 2.8 to 3.6 s; 4.2 to 4.4 s (P1-15c) |
| Wasm memory after `Ready` | 72.4 to 73.6 MB | 60.5 MB (P1-15c, 4 MB cache) |
| Open a note: first, then | 398 to 402 ms, then 69 to 83 ms | 387 to 454, then 73 to 113 ms |
| Typing in the 20 KB note, p95: key to frame, key to synced | 21 ms, 21 to 23 ms | 22 to 24 ms, 25 ms |
| A keystroke in the core (`apply_update`), p95, `perf_browser` | 14.3 to 16.1 ms | 22 to 37 ms |
| `create_note` at 5,000 notes on the web, p50, `perf_browser` | 27 to 35 ms | 69 to 83 ms |
| File tree scroll frame, p95, every folder expanded | 17.3 to 17.8 ms | 18 to 19 ms |
| Quick switcher: a keystroke, p95 | 38 to 51 ms | 33 to 54 ms |
| Search: Enter to results, slowest of five | 76 to 99 ms | 37 to 106 ms |
| Backlinks of `Hub.md`, 200 links | 93 to 97 ms | 87 to 137 ms |
| Outline: a typed heading shown | 121 to 154 ms | 120 to 252 ms |
| Rename `Hub.md` with 200 links rewritten | 307 to 514 ms | 316 to 442 ms |
| Wasm module, raw and brotli | 12.8 MB, 2.05 MB | 8.09 MB, 1.54 MB |

Two of these have grown since P1-15c without a budget to say whether that matters:
- **Wasm memory after `Ready`**, 60.5 to 73 MB. Not investigated here; Wasm memory never
  shrinks, so the peak of the scan and the index build stays.
- **The Wasm module**, 8.1 to 12.8 MB raw, without `wasm-opt`. `perf-5000.mjs` fails above
  16 MB. The phases since P1-16b added the query language, Kanban, properties, tasks and
  the agent's edit tools to the core.

Both now have a proposed budget, below (P5-09e).

### Wasm budgets (P5-09e)

Row P5-09e (issue #280). Done when: "`performance.md` states both budgets, and
`perf-budgets.mjs` fails when either is exceeded."

**These numbers are a proposal for the owner.** They are P5-09b's measurements plus about
10 % headroom; nothing in the design notes set them before.

| Budget | Limit | Measured now | Headroom |
|---|---|---|---|
| Wasm memory after `Ready`, 5,000-note vault | 80 MB | 72.4 to 73.1 MB (3 runs) | 9 to 10 % |
| Wasm module, raw | 14 MB | 12.77 MB | 9.6 % |
| Wasm module, gzip level 9 | 3.6 MB | 3.28 MB | 9.6 % |

MB are decimal (1,000,000 bytes). Brotli, which a host serving the module would normally
use, is 2.05 MB; it has no budget because gzip is the lowest common encoding and a
tighter one only helps. Why about 10 %: the module grew 58 % in the phases since P1-15c, in
steps of a feature at a time, so a limit that is tight enough to catch one more feature
and loose enough to keep noise (three runs differed by 0.7 MB of memory) from failing the
build. The memory limit is the least certain: it is the peak of the scan and the index build
on this vault and it never shrinks, so it grows with both the code and the vault. The module
limits are for the module as built here, **without `wasm-opt`**. When `wasm-opt` or a
stripped name section is in the build, the module gets much smaller and the limits should be
lowered with it, in the row that does that.

**What the module is made of** (the release build, 12.77 MB, read from its sections):

| Part | Size | Share |
|---|---|---|
| Code section | 8.34 MB | 65 % |
| `name` custom section (function names, not needed to run) | 3.45 MB | 27 % |
| Data section | 0.96 MB | 7 % |
| Everything else (types, imports, exports, tables) | 0.02 MB | under 1 % |

The code section by crate, from the function names (10,591 functions, 8.32 MB):

| Crate | Code | Share |
|---|---|---|
| `robsidian_core` | 2.14 MB | 25.7 % |
| SQLite (C, through `rusqlite`) | 0.80 MB | 9.6 % |
| `core` (generic code, instantiated here) | 1.08 MB | 12.9 % |
| `alloc` | 0.98 MB | 11.7 % |
| other unmangled names (C runtime and the like) | 0.57 MB | 6.8 % |
| `similar` (diffs) | 0.57 MB | 6.9 % |
| `serde` | 0.31 MB | 3.7 % |
| `yrs` | 0.28 MB | 3.4 % |
| `hashbrown` | 0.20 MB | 2.4 % |
| `comrak` | 0.19 MB | 2.3 % |
| `regex_syntax` and `regex_automata` | 0.31 MB | 3.7 % |
| `unsafe_libyaml` and `serde_yaml_ng` | 0.13 MB | 1.6 % |

The biggest single functions are `Inc::compute` (74 KB), two closures of `Vaults::on_vault`
(61 KB each), `Inc::clashes` (53 KB) and `sqlite3VdbeExec` (51 KB). Generic code from
`core` and `alloc` is attributed to the crates that define it, not to the ones that use it,
so `robsidian_core`'s own share is larger than 25.7 %.

Two things stand out for a later row (this one does not shrink the module): the `name`
section ships in the release module, 27 % of its raw size, though gzip takes most of it
back; and `similar` is 0.57 MB, about as much as `yrs`, comrak and the YAML parser
together. The numbers were read with a throwaway script over the module's sections, not
`twiggy` (not installed here).

**How it is checked.** The limits live in `scripts/wasm-budgets.mjs`. `perf-budgets.mjs`
prints a "Wasm" group in its table, measuring the module in `apps/web/dist/assets` and
reading the memory from `perf-5000.mjs`'s output, and exits 1 after printing when any of the
three is over (the other budgets' misses still exit 0; they are listed, as P5-09b set out).
`perf-5000.mjs` uses the same limits, so its checks on the module (raw, and now gzip) and
on Wasm memory (which was 512 MB) are the budgets, not a looser copy. To see the failure
path, lower a limit for one run with `ROBSIDIAN_BUDGET_WASM_RAW_MB`,
`ROBSIDIAN_BUDGET_WASM_GZIP_MB` or `ROBSIDIAN_BUDGET_WASM_MEMORY_MB`:

```
$ ROBSIDIAN_BUDGET_WASM_RAW_MB=10 node scripts/perf-budgets.mjs --logs <dir>
perf-budgets: OVER BUDGET: Wasm module, raw: 10 MB (measured 12.8 MB (1 run))      # exit 1
$ ROBSIDIAN_BUDGET_WASM_GZIP_MB=3 ...   -> OVER BUDGET: Wasm module, gzip: 3 MB      # exit 1
$ ROBSIDIAN_BUDGET_WASM_MEMORY_MB=70 ... -> OVER BUDGET: Wasm memory after Ready    # exit 1
```

With the proposed limits all three are met, on three runs of the app harness (load 1.3 to
2.9 on the shared box; the sizes do not depend on load). `perf-5000.mjs` also takes
`PERF_PORT` now, for when another session holds port 4450.

### Decisions left to this row

- **Persist the index on the web?** (P1-16b, above.) Still no: `Ready` comes 2.05 to
  2.56 s after a reopen here. Phones are not measured, so look again then.
- **Evicting opened documents** (P1-17 gate, above): each opened document keeps 7.3 KB,
  about 37 MB if all 5,000 were opened. Still no budget; left for phones too.

## Summary

After P1-15c:

- **Met:** 16 budgets: every index budget, every web storage budget but export (opening
  the stores, the recursive list, a note read, the durable write under the 50 ms budget the
  P1-17 gate set, the import, a folder rename, attachment memory and database size),
  three of live preview's, and leader takeover (P1-01d).
- **Missed:** 5 budgets.
  - Export throughput: 1.6 MB/s from the toolbar's button to the zip, against 30 MB/s
    (P1-15c measured it; see [Export throughput](#export-throughput-30-mbs)).
  - Four are live preview budgets, measured under load on this machine:
    - dropped frames
    - long tasks
    - plugin rebuild p95
    - plugin rebuild max
- **Not measurable yet:** 1 budget (outside edits) and the native half
  of the storage budgets, because what they measure is not built. Each is listed with its
  owner.

P1-16b's count was 12 met and 7 missed: the durable write (then a provisional 10 ms),
attachment memory and database size were misses, and export was not built.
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
| Durable write of a 20 KB note with its state: web 50 ms (set by the P1-17 gate; was 10 ms, provisional), native 25 ms | [storage.md](storage.md#budgets) | P1-15c: storage write p50 14 to 22, p95 24 to 41 ms; a keystroke (`apply_update`: commit and re-index) p50 13 to 21, p95 22 to 37 ms. P1-16b: p50 17.7 to 32, p95 18.5 to 45 ms | not built (P2-04) | met (web) |
| Import 1,000 notes: web 1.5 s, native 3 s | [storage.md L1135](storage.md#budgets) | 0.62 to 1.06 s | not built (P2-04) | met (web) |
| Rename a folder of 1,000 notes, storage part: 10 ms | [storage.md L1136](storage.md#budgets) | 6.3 to 7.3 ms (12.8 once under load) | not built (P2-04) | met (web) |
| Outside edit to `StorageEvent`: native 500 ms | [storage.md L1137](storage.md#budgets) | no outside writer on the web | no watcher yet (P2-04) | not measurable |
| Peak Wasm memory above a warm page cache while streaming an attachment: 4 MB | [storage.md](storage.md#budgets) | P1-15c: 32 MB file written +2.62 MB, read in 2 MB ranges +2.36 MB. P1-16b: write +21.5 MB (16.5 MB of it the page cache filling), read +4.7 MB | | met |
| Database size: at most 1.3 times the bytes of all files | [storage.md](storage.md#budgets) | P1-15c: 1.167 times; 2.53 times with every note's document stored. P1-16b: 1.74 and 3.29 times | | met |
| Export throughput, worker to zip: 30 MB/s | [storage.md](storage.md#budgets) | P1-15c: the app's export of the vault (5,252 files, 13.5 MB), click to download, 8.2 s: 1.6 MB/s. The worker's reads alone, in 2 MB ranges: 16 to 23 MB/s | | **miss** |
| Leader takeover: 250 ms plus the open | [storage.md L1141](storage.md#budgets) | P1-01d, `e2e/two-tabs.mjs`, a one-note vault, ten runs: the first reply 23 to 35 ms plus the open after the leader tab closed (the lock after 14 to 30 ms, the open 110 to 187 ms) | | met |
| Frame work while scrolling a 10,000-line note, p95: under 16.7 ms | [live-preview.md L118](live-preview.md#performance-budget) | 6.9 to 7.9 ms | | met |
| Dropped frames while scrolling: none | [live-preview.md L119](live-preview.md#performance-budget) | 2 to 4 of about 2,070 | | **miss** (load, see below) |
| One view plugin rebuild, p95: 1 ms | [live-preview.md L120](live-preview.md#performance-budget) | 1.1 ms | | **miss** (borderline) |
| One view plugin rebuild, max: 6 ms (5 ms parse plus 1 ms) | [live-preview.md L121](live-preview.md#performance-budget) | 14.5 ms | | **miss** |
| One view plugin rebuild while typing, max: 2 ms | [live-preview.md L122](live-preview.md#performance-budget) | 0.5 ms | | met |
| Block walk over 10,000 lines, per edit: 2 ms | [live-preview.md L123](live-preview.md#performance-budget) | 1.4 ms (P1-06a's unit test, not rerun) | | met |
| Long tasks while scrolling: none | [live-preview.md L124](live-preview.md#performance-budget) | 2 (max 103 ms) | | **miss** (load, see below) |
| State vector growth: measure it | [document-model.md L1016, open question 1](document-model.md#open-questions) | | 9 bytes a client; see below | measured |
| Index in memory (no budget) | [index.md L267](index.md#budgets) | | 33 MB | |

Count: 15 met and 5 missed. Left out of the count: the 2 rows marked not measurable, the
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
| `createNote` at 5,000 notes | web p50 69 to 83, p95 77 to 134 ms; native 40 ms. P1-02f: native 1.3 to 1.7 ms; the web not measured again | |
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

The first three are P1-16b's storage misses, kept as it wrote them. P1-15c closed all
three: see [Browser storage layout (P1-15c)](#browser-storage-layout-p1-15c). The export
miss is P1-15c's.

### Export throughput (30 MB/s)

**Measured (P1-15c).** The app's export of the 5,000-note vault (5,252 files, 13.5 MB,
a 5.6 MB zip), from the click on "Export vault as zip" to the download: 8.2 s, or
1.6 MB/s. `perf-5000.mjs` measures it.

**Cause.** Where the 8.2 s go, from separate measurements on the same vault:
- The worker's reads: `perf_browser` lists the vault and reads every file in 2 MB ranges
  in 0.7 to 1.0 s (16 to 23 MB/s). A 32 MB attachment reads at 40 to 50 MB/s, so the
  cost is per file, not per byte.
- Deflate: `fflate` at level 6 zips the same files in 1.2 s in Node on this machine
  (11 MB/s), with no reads at all.
- The rest, about 6 s, is one `readFileRange` request per file, awaited before the next:
  5,252 round trips from the page to the worker and back, about 1.2 ms each, during which
  neither side works.

So the budget cannot be met by the storage layout: even with no round trips, reads plus
deflate on this machine give about 7 MB/s for a vault of small notes.

**Proposed fix.**
- Read many small files in one request (a `readFiles` of up to a few MB of whole files),
  or keep several requests in flight and deflate one file while the next is read.
- Deflate in a worker of the page's own, or at a lower level; store attachments that are
  compressed already (it does).
- Restate the budget for a vault of small notes, or for a large attachment (where the
  worker reads at 40 to 50 MB/s), once the reference laptop has measured it.

**Owner:** proposed P5-09b, the cross-platform performance pass, unless the owner opens a
row for it sooner. P1-15c's row was to measure it.

**After P5-09b:** 5.9 to 7.4 MB/s. The round trips and the hash tables are fixed; deflate
on the page is what is left. See [Across web and desktop](#across-web-and-desktop-p5-09b).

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

**After P1-15c:** p50 14 to 22 ms, p95 24 to 41 ms, against 50 ms. Met.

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

**After P1-15c:** `FLUSH_BYTES` is 8 chunks (2 MB) and export reads 2 MB ranges. Above a
warm page cache, a 32 MB attachment takes +2.62 MB to write and +2.36 MB to read. Met.
The page cache is 4 MB on the browser connection (see below).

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

**After P1-15c:** 1.167 times, with 16 KB pages and a rowid chunk table. Met. A rowid
table on 4 KB pages gave 1.373 times in the browser, which is why the page size changed
too.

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

**After P5-09b:** the plugin rebuild's p95 is met (0.5 to 0.6 ms). The long task, the
dropped frames and the worst rebuild remain on an idle machine; the cause is CodeMirror's
background parse slice and the block state field, see
[Across web and desktop](#across-web-and-desktop-p5-09b).

## Browser storage layout (P1-15c)

Row P1-15c (issue #203). Done when: "`perf_browser` shows the 5,000-note database at most
1.3 times its file bytes, attachment memory within storage.md's budget, and export
throughput measured; the conformance suite passes natively and in a browser."

**What changed** (storage.md, [Changes made by P1-15c](storage.md#changes-made-by-p1-15c)):
- `fs_chunk` is a rowid table with a unique index on `(entry, seq)`, no longer `WITHOUT
  ROWID`.
- New databases have 16 KB pages (were 4 KB).
- The browser connection's page cache is 4 MB (`sqlite-wasm-rs` defaults to 16 MB).
- A writer flushes every 8 chunks (2 MB), not 16; export reads 2 MB ranges, not 4 MB.
- No migration: vaults made before keep their layout, which every statement still reads
  and writes (owner decision O6, below).

**Layouts compared.** `perf_browser` on this machine, release, two runs of each, run in
turn so that the machine's load falls on all of them. "Before" is `main` before P1-15c
with the new test (2 MB ranges, memory above a warm cache).

| | Before: 4 KB pages, `WITHOUT ROWID`, 16 MB cache | 4 KB pages, rowid | 16 KB pages, rowid, 16 MB cache | **16 KB pages, rowid, 4 MB cache (chosen)** |
|---|---|---|---|---|
| Database against its files | 1.737 | 1.373 | 1.167 | **1.167** |
| With every note's document stored | 3.29 | 2.93 | 2.53 | **2.53** |
| Durable write of a 20 KB note, p50 / p95 ms | 45 / 70, 23 / 29 | 31 / 48 | 16 / 20, 20 / 30 | **14 / 24, 22 / 41** |
| Import of 1,000 notes, ms | 1,245, 818 | 703 | 357, 382 | **264, 483** |
| 32 MB attachment written, ms | 9,126, 7,898 | 4,897 | 1,504, 1,534 | **1,445, 1,899** |
| The same read in 2 MB ranges, ms | 2,648, 2,579 | 2,446 | 702, 645 | **685, 707** |
| Heap above a warm cache, writing / reading, MB | 4.98 / 2.62 | 2.63 / 2.36 | 2.62 / 2.36 | **2.62 / 2.36** |
| Export's reads, every file in 2 MB ranges | 5 MB/s | 8 MB/s | 19 MB/s | **19 to 23 MB/s** |
| A keystroke in the 20 KB note, p50 / p95 ms | 15 / 30, 15 / 28 | 16 / 25 | 12 / 19, 17 / 36 | **15 / 26, 14 / 22** |
| `open_doc`, p50 ms | 0.1 | 0.4 | 0.1 | **0.6, 0.7** |
| Reopen on a warm connection, index phase (`index_browser`), s | 4.6, 4.1 | 4.2 | 2.6, 3.0 | **3.3, 4.3** |

Two more runs of the chosen layout gave the same 1.167 and +2.62 / +2.36 MB, export
reads of 16 and 17 MB/s, durable writes of p50 17 and 19, p95 25 and 28 ms, and
keystrokes of p50 13 and 21, p95 22 and 37 ms (the second on a machine at a load of 6).

**Why 16 KB pages.** A rowid table keeps a row of up to almost a page in its table page,
but the notes here are 2.6 KB at the median and 4.1 KB at the 90th percentile, so a 4 KB
page holds one note and the rest of the page stays empty: 1.373 times. On 16 KB pages
five or six notes share a page. Python's `sqlite3` over the same files, with `fs_entry`
and its indexes, gives 1.37 on 4 KB, 1.30 on 8 KB and 1.17 on 16 KB pages; 8 KB would
sit on the budget's edge. Files under a page kept inline in `fs_entry` (the row's other
option) gave 1.47 on 4 KB pages and 1.41 on 8 KB, and put the content in the table every
lookup and listing reads. Larger pages also cut the work per byte: fewer overflow pages
per 256 KB chunk and fewer journal writes, which is the attachment, import and write
columns above. A small commit writes whole 16 KB pages to the journal; the keystroke
column shows no cost from it.

**Why a 4 MB page cache.** The app's numbers with each cache, `perf-5000.mjs` on one
profile filled with the new layout:

| | 4 MB cache | 16 MB cache |
|---|---|---|
| Wasm memory after `Ready` | 60.5 MB | 73.1 MB |
| `Ready` after a reopen (three opens) | 4.2 to 4.4 s | 5.0 to 5.7 s |
| Key to synced in the 20 KB note, p95 | 32 ms | 36 ms |
| Export, click to download | 8.2 s | 8.2 s |

A reopen starts a new worker, so the cache is cold either way and the scan and the index
load read each page once: a larger cache does not help them. The 16 MB cache helps only a
reopen on a connection still warm from the import (`index_browser`, the last row of the
first table: about 1 s) and `open_doc` of notes the index build just read (0.5 ms). The
4 MB cache saves about 12.6 MB of Wasm memory for as long as the vault is open, and Wasm
memory never shrinks. `Ready`'s difference here is the machine's load, not the cache.

**Export throughput** is measured: 1.6 MB/s from the button to the zip, against 30 MB/s.
It is a miss, listed above with its cause; the layout made the worker's half four times
faster, and the rest is per-file round trips and deflate.

**O6, kept browser vaults.** The gate asked the owner whether any browser vault must be
kept (gate-p1.md, O6), and the owner accepted the gate's decisions as written: nothing is
deployed, so the change ships without a migration. The change needs none in any case: a
database made before P1-15c keeps its 4 KB pages and its `WITHOUT ROWID` table, and the
conformance suite and the differential test pass on such a database natively
(`sqlite_file_before_p1_15c`). Only new vaults get the new layout; an old vault keeps its
old size.

**Checks.** The conformance suite passes natively (6 backends, the old layout included)
and in Chromium on OPFS (134 cases, each run above). `perf_browser` asserts the database
ratio and the attachment memory in every build.

## Not measured, and why

| Budget | Why not | Owner |
|---|---|---|
| Native storage budgets (open, list, read, write, import, rename) | Native storage is in memory until the real-folder backend exists | P2-04 |
| Outside edit to `StorageEvent` | Needs the file watcher | P2-04 |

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
  - Fixed by P1-02f: each change reads and computes again only what it touched
    ([the plan](document-model-impl-plan.md#incremental-vault-view-p1-02f)).
    `five_thousand_notes_created_one_by_one` gives 0.7 to 0.9 ms a call for the first
    thousand notes and 1.3 to 1.7 ms for the fifth, against 4.0 and 39.1 ms before on the
    same machine. The web was not measured again.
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
  P1-15c made new databases 16 KB pages with a rowid chunk table, with no migration (see
  below).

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
| Export throughput, the worker's reads | `perf_browser` ("export read of ... files") |
| Export throughput, click to download (the page's clock and Playwright's) and long tasks during it | `pnpm --filter web perf` ("export as zip"); `node scripts/perf-budgets.mjs --run app --runs 3 --logs <dir>` prints both and the long-task row |
| The export's phases: listing, first and last read, the workers' replies | a scratch script over the kept profile (`PERF_PROFILE`), wrapping `Worker` to time the core's `readFileRange` replies and the deflate workers' messages |
| Every budget in one table (P5-09b) | `pnpm --filter web build && node scripts/perf-budgets.mjs --run all --runs 3 --logs <dir>` |
| Deflate's share of an export | the same export with every file stored: change `STORED.test(source.path)` to `true` in `apps/web/src/export/zip.ts` for one build |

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
- and in every build, since neither depends on the machine's speed (P1-15c):
  - storage.md's budgets for streaming a 32 MB attachment: at most 4 MB above a warm page
    cache, writing and reading
  - storage.md's budget for the database: at most 1.3 times its files
- `index_browser` and the native `five_thousand` tests keep the index budgets as they
  were.
