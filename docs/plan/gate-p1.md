# Phase 1 gate (P1-17)

Row P1-17 (issue #47). Done when: "The owner passes the gate."

This file checks every Phase 1 row against its "Done when", lists the bugs and gaps the
gate found, and lists the plan changes it makes. The checks were run on `main` (1427f4c, then 4af11cb, which
changes only the plan) plus this branch's commits, on the 4-core build container.

## Checks run here

| Check | Result |
|---|---|
| `cargo fmt --check` | passes |
| `cargo clippy --workspace --all-targets -- -D warnings` | passes |
| `cargo test --workspace` | 566 passed, 0 failed, 7 ignored (core: 330 unit tests with 6 ignored, 223 storage conformance cases on 5 backends, 2 Markdown fixture tests; 4 in the other crates; 7 doc tests with 1 ignored) |
| `cargo test -p robsidian-core-wasm --target wasm32-unknown-unknown` (Node) | 11 passed |
| `scripts/test-wasm-browser.sh` (storage conformance in a dedicated worker on OPFS, Chromium) | 134 passed |
| `pnpm typecheck`, `pnpm lint` (apps/web) | pass |
| `pnpm test` (vitest) | 499 passed in 43 files |
| `pnpm e2e` (Chromium, release Wasm) | all 20 scripts pass |
| `file-tree.mjs` after the fix below | 10 of 10 runs pass, and 6 of 6 with six busy loops on four cores |
| P1-02c's random runs, release, `ROBSIDIAN_PROP_RUNS=10000` | runs 0 to 9,999 pass (136 s), and again with `ROBSIDIAN_PROP_STRICT=1` (128 s) |
| The two Known-limit tests, un-ignored | both fail as recorded (`three_twins_decided_apart_double`, `twin_mark_overwritten_by_a_restore_doubles`) |
| `dropped_write_future`, 500 runs of the conformance binary filtered to it (5 backends each) | 0 failures |
| Native index budgets, release, one thread | build 1.61 to 1.76 s against 1.5 s (6 runs); a 21 KB edit 2.5 to 3.3 ms of 4 ms; reopen 2.24 s of 3 s. P1-16b's merge commit (ec2e32b) gives 1.68 to 1.76 s on this container too, so the miss is the machine, not a regression (B18) |

CI on `main`: run 46918123039 (ec2e32b) is green, every job. Its e2e job took 10 minutes,
about five of them in the 5,000-note perf run, which should not be in the chain (bug B2).

## Row by row

"Met" means the gate saw the check pass, in this run or in CI, against the code on `main`.
PRs #168 to #185 say only "the row's own check was run by its session and passed"; for
those rows the evidence is the test named here, run by the gate.

| Row | PR | Done when | Result | Evidence |
|---|---|---|---|---|
| P1-01a | #168 | Note merged and consistent with E-07a | Met as far as it can be | `docs/design/storage.md` sets the shape for E-07a ("Proposed shape for E-07a"). E-07a has not started; its own check ("consistent with P1-01a") closes this from the other side |
| P1-01b | #173 | One conformance test suite passes natively and in a browser | Met | 223 native cases (memory like Linux, macOS and browser; SQLite in memory and in a file); 134 browser cases on OPFS in Chromium |
| P1-01c | #186 | The web app opens a vault in OPFS, creates, edits, renames and deletes notes through the core, and they survive a reload | Met | `e2e/vault.mjs` PASS; 7 tests in `crates/core/src/protocol/vault_tests.rs` |
| P1-02a | #169 | Note merged, with a worked example for each case | Met | `docs/design/document-model.md`, E1 to E41 |
| P1-02b | #189 | A unit test passes for each example the note assigns to P1-02b: E1 to E13, E17 (merged half), E18 to E26, E26a | Met | Tests `e01` to `e26a` in `crates/core/src/vault/tests/` all pass. Joins moved to P1-02d (#161) |
| P1-02c | #201 | 10,000 random runs converge with no lost and no doubled text | Met for runs 0 to 9,999, with two known design limits | Runs 0 to 9,999 pass here, also in strict mode. Runs 10,000 to 19,999 fail 4 times on Known limits 8 and 9 (PR #201); the owner closed the row with them recorded, and P1-02e (#195) fixes them. CI runs 48 runs |
| P1-03 | #185 | Importing the fixture vault changes no bytes; every link resolves as it does in Obsidian | Met against expectations written by hand | `links::tests::import::importing_the_fixture_vault_changes_no_bytes`; `links::tests::fixture` checks all 155 links against `fixtures/vaults/expected-links.json`, which was written from Obsidian's rules. Obsidian itself was not run (owner check O3) |
| P1-04a | #188 | A 5,000-note vault indexes within the budget the note sets; an edit updates only its own rows | Met where it was measured | Native build 1.2 to 1.38 s of 1.5 s in P1-04a and P1-16b, 1.61 to 1.76 s on this container for both today's code and P1-16b's (B18); web 1.9 to 2.5 s of 3 s (performance.md); `index::tests::an_edit_writes_only_its_own_rows` |
| P1-04b | #190 | Backlink, tag and heading queries match the fixture's expected results | Met | `links::tests::queries` against `fixtures/vaults/expected-queries.json` on three backends |
| P1-05a | #187 | Two tabs editing one note converge; undo never removes the other tab's text | Met for two editor sessions; not for two browser tabs | `e2e/editor-sessions.mjs`: two panes in one page, each its own core session, converge, and undo removes only its own text. A second browser tab is refused ("open elsewhere") because followers are not built: new row P1-01d |
| P1-05b | #175 | Editor tests pass | Met | `e2e/editor.mjs` PASS; editor unit tests in vitest |
| P1-06a | #177 | A 10,000-line note scrolls smoothly on the reference laptop | Not checked on the reference laptop | Container numbers meet the frame budget (p95 6.9 to 7.9 ms of 16.7); four sub-budgets missed under load (performance.md, owner P5-09b). live-preview.md says the row is signed off by running `e2e/live-preview-perf.mjs` on the reference laptop, which no note defines (owner check O2) |
| P1-06b | #179 | Visual snapshot tests pass | Met | `e2e/live-preview-snapshots.mjs`: "visual snapshot tests pass" |
| P1-06c | #197 | Snapshot tests pass; autocomplete lists notes, headings and aliases | Met | Four link scenes, 0 pixels differ; `e2e/live-preview-links.mjs` passes; 12 Rust tests for `resolveLinks` and `suggestLinks` |
| P1-06d | #180 | Snapshot tests pass | Met | `e2e/live-preview-blocks.mjs` PASS |
| P1-06e | #181 | Snapshot tests pass for inline and block math and three diagram types | Met | `e2e/livepreview-math-mermaid.mjs`: math, flowchart, sequence, class and state, 0 pixels differ |
| P1-06f | #182 | Editing a cell keeps the Markdown table valid | Met | `e2e/live-preview-tables.mjs` checks the table after every step |
| P1-07 | #170 | Layout state survives a reload | Met | `e2e/layout-persist.mjs` PASS |
| P1-08a | #191 | Property test: no link breaks after random renames and moves | Met on one device | `vault::tests::relink_prop` (256 cases) and `links::tests::rewrite_prop` (2,000 cases). The journal and L3 for concurrent renames (E37, E38) are not built: new row P1-08c |
| P1-08b | #183 | End-to-end test passes | Met | `e2e/file-tree.mjs` PASS; its CI flake is fixed here (B1) |
| P1-09 | #176 | End-to-end test passes | Met | `e2e/bookmarks-projects.mjs` PASS |
| P1-10 | #193 | Panels match the fixture's expected results | Met | `e2e/index-panels.mjs` passes |
| P1-11 | #184 | Every command is reachable from the palette | Met | `src/commands/commands.test.ts`, "every command is reachable from the palette", walks the whole registry; `e2e/command-palette.mjs` passes |
| P1-12 | #192 | Results match the fixture's expected results | Met | `e2e/search-panel.mjs`: 23 fixture queries match |
| P1-13 | #196 | A daily note is created from a template with the date filled in | Met | `e2e/daily-notes.mjs` PASS |
| P1-14 | #178 | A dropped file opens, edits and saves | Met | `e2e/single-file.mjs` passes (BOM and CRLF kept) |
| P1-15a | #198 | Killing the tab mid-write loses at most the last keystrokes | Met | `e2e/vault-kill.mjs`: 17 kills here, nothing acknowledged was lost; 106 kills in the PR |
| P1-15b | #199 | The exported zip opens as a vault in Obsidian | Met as far as it can be without Obsidian | `e2e/export-zip.mjs`: the zip unpacks to exactly the vault. Obsidian was not run (owner check O3). The export throughput budget is not measured: P1-15c |
| P1-16a | #194 | The suite runs in CI | Met | The `e2e` job in `.github/workflows/ci.yml`, green on `main` |
| P1-16b | #200 | Budgets in the design notes are met, or each miss is listed | Met | `docs/design/performance.md`: 12 met, 7 missed, each with a cause and an owner. The gate places the owners below |

P1-02d (#161) and P1-02e (#195) are Phase 1 work in the Phase 4 table; they are not
part of this gate.

## Bugs and gaps

Severity: **high** loses or corrupts data or blocks a later phase; **medium** a wrong
result or a missed budget a user notices; **low** cost, tooling or wording.

| # | Severity | What | Evidence | Owner |
|---|---|---|---|---|
| B1 | medium (CI) | `file-tree.mjs` timed out at "Escape cancels a rename" on P1-06c's run 46910693119 (attempt 1). Cause: when a rename or the delete dialog closed, the tree returned focus to the row on the next animation frame and nothing cancelled it. When F2 opened the next rename before that frame ran, the frame focused the row, the new input's blur committed it unchanged, and the input was gone. Delaying only that frame by 20 ms reproduced the CI failure; 60 ms hit the same race at "Rename New folder" | `apps/web/src/filetree/FileTree.tsx:108` before the fix | **Fixed here** (84c9f49): the frame is cancelled when a rename or dialog opens, reads the focused path when it runs, and takes focus only from the body. `file-tree.mjs` gains a check that opens a rename before the last one's frame: 3 of 3 fail without the fix, all pass with it |
| B2 | low (CI) | The merge of main into P1-16b (f0ce0f0) appended `perf-5000.mjs` to the `e2e` chain and dropped the `perf` and `e2e:snapshots:update` scripts. Every CI e2e job since builds the synthetic vault and fills 5,000 notes; the commands in performance.md, live-preview.md and e2e/README.md did not exist | `apps/web/package.json`; run 46918123039 e2e log, 15:50:56 to 15:55:39 | **Fixed here** (6863ff0) |
| B3 | low (tooling) | `build-core.mjs` looked for the module in `target/` even when `CARGO_TARGET_DIR` is set | `apps/web/scripts/build-core.mjs:63` before the fix | **Fixed here** (3d87be4) |
| B4 | high (before sync) | Known limit 8: three or more twins decided apart on devices that know different twins double the loser's text | `three_twins_decided_apart_double` fails when un-ignored (`random.rs:2467`) | P1-02e (#195), in the plan already |
| B5 | high (before sync) | Known limit 9: a twin's `merged` mark overwritten by a concurrent restore doubles text | `twin_mark_overwritten_by_a_restore_doubles` fails when un-ignored (`random.rs:2507`) | P1-02e (#195) |
| B6 | high (before sync) | The link-rewrite journal and L3 (E37, E38) are not built. A real gap: after two concurrent renames that both rewrote one link, the link reads `[[BarBaz]]`; after a clash repair moves a renamed note, its rewritten links point at the other note. Both need two devices, so nothing goes wrong before sync. P1-08a writes the `rw` ranges L3 needs, so no format change is needed | document-model.md L1 to L4, E37, E38 and "As built (P1-08a)"; link-resolution.md "Not done here"; no journal in `crates/core/src` | New row **P1-08c**, before P4-08 |
| B7 | medium (blocks P4-14) | `create_note` costs O(vault): every vault-document change recomputes the whole view (`view::compute` 50 %, `VaultDoc::snapshot` 12 %, `new_note_rows` 14 %, `Index::apply` 11 %), and also loads the document of every trashed note (`past_gone`). 3.4 ms at 1,000 notes, 40 ms at 5,000 natively, 69 to 83 ms on the web. Remote changes take the same path, so a first sync of 10,000 notes (P4-14) would be quadratic | performance.md "`create_note` costs grow with the vault"; `crates/core/src/vault/after.rs:28` | New row **P1-02f**, before P4-14 |
| B8 | medium | Database 1.74 times the file bytes (budget 1.3): `fs_chunk` is a `WITHOUT ROWID` table, so a 2.6 KB note takes a 4 KB overflow page. A rowid table gives 1.33 | performance.md "Database size"; `crates/core/src/storage/sqlite/db.rs:422` | New row **P1-15c** |
| B9 | medium | Durable write of a 20 KB note on the web: p95 18.5 to 45 ms against a provisional 10 ms, a guess made before any measurement. The editor does not wait on it (key to frame p95 22 to 24 ms) | performance.md | Budget set to 50 ms p95 in storage.md (this gate); the page count of a write drops with P1-15c |
| B10 | low | Peak memory while streaming an attachment (4 MB): the 16.5 MB held after a 32 MB write is SQLite's page cache, which does not grow with the file; the writer itself holds about 5 MB (`FLUSH_BYTES` 16 chunks) and a read 4.7 MB (export reads 4 MB ranges, `apps/web/src/export/zip.ts:13`) | performance.md | Budget restated as "above a warm page cache" in storage.md (this gate); `FLUSH_BYTES`, export ranges and the cache size go to P1-15c |
| B11 | low | Export throughput (30 MB/s) and leader takeover (250 ms plus the open) were never measured: export was built after P1-16b planned, and followers are not built | performance.md "Not measured" | P1-15c measures export; P1-01d builds and measures takeover |
| B12 | medium | A second browser tab on an open vault is refused ("open elsewhere"); followers forwarding to the leader are not built. P1-05a's "two tabs" was checked as two panes for that reason | storage.md, "Changes made by P1-01c", item 2, `e2e/vault.mjs`, `e2e/editor-sessions.mjs` header | New row **P1-01d** |
| B13 | low | Four live-preview sub-budgets missed in the container under load (2 to 4 dropped frames, 2 long tasks, rebuild p95 1.1 ms and max 14.5 ms); P1-06a measured none in the same script | performance.md | P5-09b, after O2 |
| B14 | low | Loaded note documents are never evicted: about 7.3 KB each, so 37 MB if all 5,000 are opened | performance.md "Lazy documents and memory" | P5-09b, when phones are measured; no row now |
| B15 | low | `perf-5000.mjs` waits about 60 s between the search and backlinks steps (likely a locator that is not there waiting for its timeout) | run 46918123039 e2e log, 15:54:27 to 15:55:27 | P5-09b, which reruns the script |
| B16 | low (process) | PRs #168 to #185 do not quote their check's output, only "run by its session and passed". CLAUDE.md asks each PR to show the check passing | the PR bodies | Owner: hold later PRs to the rule; this gate re-ran every check |
| B17 | low (process) | P1-01a and P1-02a need P0-07, which has not run; Phase 1 went ahead on the spikes that were done (P0-S1, P0-S4) | tasks-v1.md | Owner decision O5 |
| B18 | low | The native index build budget (1.5 s for 5,000 notes) has little margin: 1.2 to 1.38 s on the containers P1-04a and P1-16b used, 1.61 to 1.76 s on this one, for the same code. The budget is stated for the reference laptop, which nobody has run | `index::tests::five_thousand_notes_index_within_the_budget`, release | P5-09b, after O2 |

`dropped_write_future` (the storage conformance flake): fixed by P1-15a in f7a5715 ("Make
a dropped SQLite write decide before the drop returns", `storage/sqlite/db.rs:193`). Zero
failures in 500 runs here; the PR measured 13 of 200 before and 0 of 1,000 after.

## Plan changes in this pull request

New rows (each needs an issue with the same labels; the orchestrator opens them):

| ID | Table | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|---|
| P1-08c | Phase 4 | Link-rewrite journal and L3 fixes (E37, E38) | Opus | xhigh | - | P1-08a | Unit tests for E37 and E38 pass on the two-device harness, and a random test of concurrent renames on two devices leaves no link holding two names |
| P1-02f | Phase 4 | Incremental vault view: a change updates the view from its own paths, and trashed notes are not reloaded on every change | Opus | xhigh | - | P1-02e | `create_note` at 5,000 notes takes under 5 ms natively, and P1-02c's random runs pass with the view checked against a full recompute after every step |
| P1-15c | Phase 2 | Browser storage layout: `fs_chunk` as a rowid table (or small files inline), the page cache size, `FLUSH_BYTES` halved, export ranges of 2 MB, with a migration if the owner keeps existing browser vaults | Opus | high | - | P1-16b | `perf_browser` shows the 5,000-note database at most 1.3 times its file bytes, attachment memory within the storage.md budget, and export throughput measured; the conformance suite passes natively and in a browser |
| P1-01d | Phase 5 | Second tab as a follower: requests forwarded to the leader over BroadcastChannel, leader takeover, as storage.md and the core API's Epochs rule describe | Opus | high | - | P1-01c | Two browser tabs edit one note in one OPFS vault and converge; when the leader tab closes, the other serves requests within 250 ms plus the open |

Why these models (README rule): P1-08c and P1-02f change the CRDT document model, where a
bug is silent and shows late (Opus xhigh); the design for both is already written and
advised, so no Fable. P1-15c changes a persisted schema and P1-01d crosses the worker,
storage and core epochs (Opus high); raise P1-15c to xhigh if it must migrate kept vaults.

Changed rows (Needs only; work and checks unchanged):

- P4-08 Needs: adds P1-08c (L3 must exist before renames reach other devices).
- P4-14 Needs: adds P1-02f (a first sync applies every note's creation).

Design notes:

- `docs/design/storage.md` budgets: the web durable write becomes 50 ms p95, measured
  (was 10 ms, provisional); attachment memory is measured above a warm page cache.
- `docs/design/performance.md`, `document-model.md`, `link-resolution.md`: the owners
  "P1-17, to open a row" now name P1-08c, P1-02f, P1-15c and P1-01d.

Code (one commit each): B1, B2 and B3 above.

## For the owner

Decisions only you can take:

- **O1. Pass the gate or not.** Recommendation below.
- **O2. The reference laptop.** P1-06a is signed off by running
  `pnpm --filter web build && node e2e/live-preview-perf.mjs` on it, and storage.md's
  budgets are stated for it. Name the machine and run the script there.
- **O3. Obsidian itself.** Open `fixtures/vaults/sample` and a zip exported by the app in
  Obsidian, and check that links resolve as `expected-links.json` says (P1-03, P1-15b).
  No session can run Obsidian.
- **O4. Budgets.** Accept the 50 ms web write budget and the "above a warm page cache"
  memory wording, or set others.
- **O5. Phase 0.** P0-07 has not run, P0-S2, S3, S5, S6 and S7b are parked, and P0-06
  waits on your Cloudflare token. Phase 2 cannot start without P0-S6 (P2-01 needs it),
  Phase 3 without P0-S2 and P0-S3 (P3-01), and Phase 4 without P0-S5 (P4-01). Decide which
  spikes to unpark first, and whether P0-07 runs before Phase 2.
- **O6. P1-15c and kept browser vaults.** Nothing is deployed yet (P0-06), so the schema
  change can ship without a migration if no browser vault needs keeping. Say whether any
  does.
- **O7. P1-01d before v1?** A web user opening a second tab on the same vault is refused
  today. It sits in Phase 5; move it earlier if you want it sooner.

Recommendation: **pass the gate.** Every Phase 1 row meets its check except P1-06a,
which waits only on O2; P1-03 and P1-15b are met against everything short of running
Obsidian (O3); and P1-05a is met for two editor sessions in one page, with real browser
tabs left to P1-01d (O7). The gaps the gate found either matter only once sync exists
(B4 to B7, each with a row before P4-08 or P4-14), or are budgets and follow-ups with
owners. The two CI defects found (B1, B2) are fixed in this pull request.
