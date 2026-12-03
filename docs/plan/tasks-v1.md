# Tasks to v1: phases 0 to 5

Read [README.md](README.md) first for the columns, the run rules and the fixed decisions.

Crate and package names below are the planned ones. Re-check the current version of each
before pinning it.

## Phase 0: foundations and spikes (3 to 4 weeks)

Goal: a workspace that builds everywhere, a deployed shell, and a written answer to
every open technical question before real code depends on it.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [P0-01](https://github.com/radumarias/robsidian/issues/1) | Cargo workspace (`crates/core`, `core-wasm`, `core-ffi`, `sync-worker`, `desktop`), `apps/web` with React, Vite and TypeScript, pinned toolchain, fmt and clippy config | Sonnet | medium | - | - | `cargo build` and the web build pass on a clean clone |
| [P0-02](https://github.com/radumarias/robsidian/issues/2) | CI: fmt, clippy, native tests, `wasm32-unknown-unknown` build, web build, caching | Sonnet | medium | - | P0-01 | CI is green on a pull request and fails on a seeded clippy warning |
| [P0-03a](https://github.com/radumarias/robsidian/issues/3) | Design note `docs/design/core-api.md`: public surface of `robsidian-core` (vault, note ids, storage, errors), an async model that works single-threaded on Wasm and multi-threaded natively, and what crosses the Wasm and UniFFI boundaries | Opus | high | advise | P0-01 | Note merged; it lists every type that crosses a boundary |
| [P0-03b](https://github.com/radumarias/robsidian/issues/4) | Core skeleton from the note: types, error enum, storage trait stub, feature flags | Opus | high | - | P0-03a | Builds for native and wasm32; doc tests pass |
| [P0-04](https://github.com/radumarias/robsidian/issues/5) | Markdown baseline in the core: `comrak` with wikilinks, embeds, tags, frontmatter, callouts and task items, giving one metadata struct per note | Sonnet | high | - | P0-03b | Snapshot tests pass on a sample Obsidian vault kept as a fixture |
| [P0-05a](https://github.com/radumarias/robsidian/issues/6) | Worker protocol: typed request and response messages between UI and core, used by the Web Worker now and by the desktop bridge later | Opus | high | - | P0-03b | Protocol doc and types merged; a round-trip test passes |
| [P0-05b](https://github.com/radumarias/robsidian/issues/7) | `core-wasm` facade with `wasm-bindgen`, the core running in a Web Worker, a React shell that parses a pasted note | Sonnet | high | - | P0-05a, P0-04 | The shell shows parsed metadata for a pasted note |
| [P0-06](https://github.com/radumarias/robsidian/issues/8) | Deploy the shell to Cloudflare Workers static assets, with a preview per pull request | Sonnet | medium | - | P0-05b; owner: Cloudflare account and token | A pull request gets a working preview URL |

### Spikes

Each spike is throwaway code on its own branch. Its output is `docs/spikes/<id>.md`:
what was run, the numbers, and a go or no-go.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [P0-S1](https://github.com/radumarias/robsidian/issues/9) | Browser persistence: SQLite in OPFS inside the worker (`sqlite-wasm-rs`), handling of the one-tab lock, reload without a rebuild | Opus | high | - | P0-05b | Finding written; data survives a reload in Chrome, Safari and Firefox, or the gap is named |
| [P0-S2](https://github.com/radumarias/robsidian/issues/10) | Agent in the browser: Rig compiled to Wasm driving the 2B model through WebLLM, one vault tool, the event log in browser SQLite | Opus | high | - | P0-05b | Finding with tokens per second, memory use and tool-call success on two machines |
| [P0-S3](https://github.com/radumarias/robsidian/issues/11) | llama.cpp in the core through `llama-cpp-2`, behind a draft `ModelBackend`: desktop GPU, an Android arm64 build, grammar-constrained JSON | Opus | high | - | P0-03b | Finding with speeds and build steps; constrained output is valid JSON in 100 of 100 runs |
| [P0-S4](https://github.com/radumarias/robsidian/issues/12) | Yjs relay: `yjs` and `y-codemirror.next` in the editor, `yrs` in the core, encrypted updates through a `workers-rs` Durable Object with WebSocket hibernation | Opus | high | - | P0-05b | Two browsers converge after offline edits; the object holds only ciphertext |
| [P0-S5](https://github.com/radumarias/robsidian/issues/13) | Keys in the Wasm core: X-Wing wrap and unwrap of a vault key, ML-DSA-65 sign and verify, rencfs stream encrypt and decrypt | Opus | high | advise | P0-03b, E-03 | Finding written; round trips pass in a browser; anything rencfs blocks is named |
| [P0-S6](https://github.com/radumarias/robsidian/issues/14) | Editor in `gpui-webview`: load the web editor bundle offline, a message bridge to Rust, and a check of focus, IME, clipboard and overlays on macOS, Windows and Linux X11 | Opus | high | - | P0-05b | Finding with a table of what works per platform |
| [P0-S7a](https://github.com/radumarias/robsidian/issues/15) | Eval set for small models: 50 to 100 cases of typed decisions, field extraction and tool calls, built from sample notes | Opus | medium | - | - | Cases and expected answers merged |
| [P0-S7b](https://github.com/radumarias/robsidian/issues/16) | Benchmark harness, and runs of the candidate models on real devices | Sonnet | high | - | P0-S7a, P0-S2, P0-S3 | Finding with accuracy and speed per model and device; a default model per device class is proposed |
| [P0-07](https://github.com/radumarias/robsidian/issues/17) | Gate: read every finding, update the design notes and this plan, list the changes for the owner | Opus | high | advise | all of P0 | Plan update merged; the owner passes the gate |

## Phase 1: web MVP (7 to 9 weeks)

Goal: a usable notes app in the browser, compatible with an existing Obsidian vault,
with the CRDT under the editor from the first day.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [P1-01a](https://github.com/radumarias/robsidian/issues/18) | Design note `docs/design/storage.md`: the storage trait shared in shape with rencfs issue #111 (files, atomic writes, listing, watching, capability flags), and the browser backend the P0-S1 finding supports | Opus | high | advise | P0-07 | Note merged and consistent with E-07a |
| [P1-01b](https://github.com/radumarias/robsidian/issues/19) | Storage trait, memory backend, browser backend | Opus | high | - | P1-01a | One conformance test suite passes natively and in a browser |
| [P1-01c](https://github.com/radumarias/robsidian/issues/160) | Wire the browser vault through the worker: vault registry, openVault with the Web Lock opening sequence, and the tree, read and write requests | Opus | high | - | P1-01b, P1-02b, P0-05b | The web app opens a vault in OPFS, creates, edits, renames and deletes notes through the core, and they survive a reload |
| [P1-02a](https://github.com/radumarias/robsidian/issues/20) | Design note `docs/design/document-model.md`: a stable id per note, the path map keyed by note id so that concurrent renames settle on one winner, one Yjs document per note holding its Markdown as shared text, how a change made to a `.md` file outside the app is diffed in as an edit, and the genesis rule that sync will rely on (a note's history starts with a content-addressed first insert; the first device to attach uploads its history; a later device merges when the genesis matches, diffs its text in only when the shared text is its base, and otherwise keeps a conflict copy) | Opus | xhigh | advise | P0-07 | Note merged, with a worked example for each case |
| [P1-02b](https://github.com/radumarias/robsidian/issues/21) | Document model in the core with `yrs`: the pure model with the view and its repairs; rename, delete and folder operations; scan and import; attachments as entries; outside changes; writing files through the op log; crash tests; a minimal replica seam and a two-device harness; the genesis vectors in Rust and `yjs`; every version-2 table | Opus | xhigh | advise | P1-02a, P1-01b | A unit test passes for each example the note assigns to P1-02b: E1 to E13, E17 (merged half), E18 to E26, E26a |
| [P1-02c](https://github.com/radumarias/robsidian/issues/22) | Property tests: random sequences of edits, renames, imports and outside changes across several replicas | Opus | high | - | P1-02b | 10,000 random runs converge with no lost and no doubled text |
| [P1-03](https://github.com/radumarias/robsidian/issues/23) | Open an existing Obsidian vault unchanged: files, wikilinks, embeds, properties, tags, aliases, attachments | Sonnet | high | - | P1-02b | Importing the fixture vault changes no bytes; every link resolves as it does in Obsidian |
| [P1-04a](https://github.com/radumarias/robsidian/issues/24) | Index design and core: in-memory SQLite with FTS5 for notes, links, backlinks, tags, aliases, headings and tasks, updated on each edit without a rebuild | Opus | high | - | P0-04, P1-02b | A 5,000-note vault indexes within the budget the note sets; an edit updates only its own rows |
| [P1-04b](https://github.com/radumarias/robsidian/issues/25) | Query functions and tests on the index | Sonnet | high | - | P1-04a | Backlink, tag and heading queries match the fixture's expected results |
| [P1-05a](https://github.com/radumarias/robsidian/issues/26) | Editor binding: CodeMirror 6 bound to a note's Yjs document, the open and close lifecycle, undo scoped to the local user | Opus | high | - | P1-02b | Two tabs editing one note converge; undo never removes the other tab's text |
| [P1-05b](https://github.com/radumarias/robsidian/issues/27) | Editor base: Markdown syntax, keymap, selections, paste handling | Sonnet | high | - | P1-05a | Editor tests pass |
| [P1-06a](https://github.com/radumarias/robsidian/issues/28) | Live Preview framework: decoration and widget architecture, the rule for revealing syntax under the cursor, rendering only what is in view | Opus | high | - | P1-05b | A 10,000-line note scrolls smoothly on the reference laptop |
| [P1-06b](https://github.com/radumarias/robsidian/issues/29) | Inline syntax: headings, emphasis, links, lists, quotes, task checkboxes | Sonnet | high | - | P1-06a | Visual snapshot tests pass |
| [P1-06c](https://github.com/radumarias/robsidian/issues/30) | Wikilinks and embeds, with autocomplete | Sonnet | high | - | P1-06a, P1-04b | Snapshot tests pass; autocomplete lists notes, headings and aliases |
| [P1-06d](https://github.com/radumarias/robsidian/issues/31) | Code blocks with highlighting, and callouts | Sonnet | medium | - | P1-06a | Snapshot tests pass |
| [P1-06e](https://github.com/radumarias/robsidian/issues/32) | LaTeX with KaTeX, Mermaid with Pele | Sonnet | medium | - | P1-06a | Snapshot tests pass for inline and block math and three diagram types |
| [P1-06f](https://github.com/radumarias/robsidian/issues/33) | Tables | Sonnet | high | - | P1-06a | Editing a cell keeps the Markdown table valid |
| [P1-07](https://github.com/radumarias/robsidian/issues/34) | App shell: sidebar, tabs, split panes, themes, settings store | Sonnet | medium | - | P0-05b | Layout state survives a reload |
| [P1-08a](https://github.com/radumarias/robsidian/issues/35) | Link rewriting in the core when a note is renamed or moved (rename and move themselves are P1-02b's) | Opus | high | - | P1-04a | Property test: no link breaks after random renames and moves |
| [P1-08b](https://github.com/radumarias/robsidian/issues/36) | File tree: create, rename, move, delete, drag and drop | Sonnet | medium | - | P1-08a, P1-07 | End-to-end test passes |
| [P1-09](https://github.com/radumarias/robsidian/issues/37) | Projects, favourites, bookmarks | Sonnet | medium | - | P1-07 | End-to-end test passes |
| [P1-10](https://github.com/radumarias/robsidian/issues/38) | Tags, aliases, backlinks and outline panels | Sonnet | medium | - | P1-04b, P1-07 | Panels match the fixture's expected results |
| [P1-11](https://github.com/radumarias/robsidian/issues/39) | Quick switcher and command palette | Sonnet | medium | - | P1-04b, P1-07 | Every command is reachable from the palette |
| [P1-12](https://github.com/radumarias/robsidian/issues/40) | Search panel on full-text search (the query language is P5-01) | Sonnet | medium | - | P1-04b | Results match the fixture's expected results |
| [P1-13](https://github.com/radumarias/robsidian/issues/41) | Daily notes and templates | Sonnet | medium | - | P1-08a | A daily note is created from a template with the date filled in |
| [P1-14](https://github.com/radumarias/robsidian/issues/42) | Open a single `.md` file without a vault | Sonnet | medium | - | P1-05b | A dropped file opens, edits and saves |
| [P1-15a](https://github.com/radumarias/robsidian/issues/43) | Persist the vault in the browser as the P0-S1 finding allows, with crash-safe writes and an index rebuild on load | Opus | high | - | P1-01b, P0-S1 | Killing the tab mid-write loses at most the last keystrokes |
| [P1-15b](https://github.com/radumarias/robsidian/issues/44) | Export and backup as a zip | Sonnet | medium | - | P1-15a | The exported zip opens as a vault in Obsidian |
| [P1-16a](https://github.com/radumarias/robsidian/issues/45) | End-to-end tests with Playwright: create, edit, link, rename, search | Sonnet | medium | - | P1-12 | The suite runs in CI |
| [P1-16b](https://github.com/radumarias/robsidian/issues/46) | Performance pass on a 5,000-note vault | Opus | high | - | P1-16a | Budgets in the design notes are met, or each miss is listed |
| [P1-17](https://github.com/radumarias/robsidian/issues/47) | Gate: check every row's result, write the bug list, update the plan | Opus | high | - | all of P1 | The owner passes the gate |
| [P1-18](https://github.com/radumarias/robsidian/issues/209) | Temporary passkey and recovery-phrase lock for the web app, browser only (WebAuthn PRF and a 24-word phrase wrap a random vault key with WebCrypto); notes stay unencrypted at rest until Phase 4, whose P4-05a and P4-05b replace its insides | Opus | high | advise | P0-06 | On the deployed site, a vault created in Chrome with a passkey opens only after the passkey or the recovery phrase, and both unwrap the same vault key (checked by an e2e test with a virtual authenticator) |

## Phase 2: desktop v0 (4 to 6 weeks)

Goal: the same editor on real folders, inside a GPUI shell.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [P2-01](https://github.com/radumarias/robsidian/issues/48) | Design note `docs/design/desktop.md`: the GPUI process and the editor webview, the bridge on the P0-05a protocol, where the Yjs documents live, and keyboard, menu and overlay rules per platform from the P0-S6 finding | Opus | high | advise | P1-17, P0-S6 | Note merged |
| [P2-02a](https://github.com/radumarias/robsidian/issues/49) | GPUI shell scaffold with `gpui-component`: window, layout, theme, and one panel built as the pattern for the rest | Opus | high | - | P2-01 | The app starts on macOS, Windows and Linux |
| [P2-02b](https://github.com/radumarias/robsidian/issues/50) | The other panels on that pattern: file tree, tabs, panes, backlinks, outline, status bar | Sonnet | high | - | P2-02a | Each panel shows the same data as the web app for the fixture vault |
| [P2-03](https://github.com/radumarias/robsidian/issues/51) | Editor pane: the bundle served offline to `gpui-webview`, the bridge to the native core, and the webview's Yjs document kept in step with `yrs` in the core | Opus | high | - | P2-02a | An edit in the pane reaches the file; a change to the file reaches the pane |
| [P2-04](https://github.com/radumarias/robsidian/issues/52) | Real-folder storage backend and file watcher (`notify`), with outside edits merged by the P1-02 rules | Opus | high | - | P2-03 | Editing an open note in another editor loses nothing |
| [P2-05](https://github.com/radumarias/robsidian/issues/53) | On-disk index with `rusqlite`, same schema as P1-04 | Sonnet | high | - | P2-04 | A restart does not rebuild the index |
| [P2-06](https://github.com/radumarias/robsidian/issues/54) | Command palette, quick switcher and search in GPUI | Sonnet | high | - | P2-02b, P2-05 | Every command is reachable from the palette |
| [P1-15c](https://github.com/radumarias/robsidian/issues/203) | Browser storage layout, from P1-16b and the P1-17 gate: `fs_chunk` as a rowid table (or files under a page kept inline), the SQLite page cache size, `FLUSH_BYTES` halved, export ranges of 2 MB, with a migration only if the owner keeps existing browser vaults | Opus | high | - | P1-16b | `perf_browser` shows the 5,000-note database at most 1.3 times its file bytes, attachment memory within storage.md's budget, and export throughput measured; the conformance suite passes natively and in a browser |
| [P2-07](https://github.com/radumarias/robsidian/issues/55) | Packaging in CI for macOS, Windows and Linux | Sonnet | medium | - | P2-03; owner: signing certificates | Installers build on every tag |
| [P2-08](https://github.com/radumarias/robsidian/issues/56) | Gate | Opus | high | - | all of P2 | The owner passes the gate |

## Phase 3: agent v1 (7 to 9 weeks)

Goal: an agent that runs on the device, proposes edits as diffs and survives a crash.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [P3-01](https://github.com/radumarias/robsidian/issues/57) | Design note `docs/design/model-backend.md`: the `ModelBackend` trait (streaming, tool calls, constrained output, cancel), model files (download, hash check, load, unload, memory limits), and the adapter that makes a backend a Rig model | Opus | high | advise | P0-07, P0-S2, P0-S3 | Note merged |
| [P3-02](https://github.com/radumarias/robsidian/issues/58) | WebLLM backend on the web: download with progress, cache, worker, bridge into the Wasm core | Opus | high | - | P3-01 | The P0-S7 eval runs through the backend in a browser |
| [P3-03](https://github.com/radumarias/robsidian/issues/59) | llama.cpp backend on desktop: `llama-cpp-2`, GPU choice, model download with checksum, grammar-constrained output | Opus | high | - | P3-01 | The P0-S7 eval runs through the backend on macOS, Windows and Linux |
| [P3-04](https://github.com/radumarias/robsidian/issues/60) | AI opt-in and model manager: off by default, switched on for a vault at creation or later in settings, a device check, AI kept off on weak devices | Sonnet | medium | - | P3-02 or P3-03 | A new vault has AI off; no model file is fetched until it is switched on |
| [P3-05a](https://github.com/radumarias/robsidian/issues/61) | Typed-decision router: questions with typed answers (yes or no, pick one, score) answered by the local model with constrained output; backends are pluggable so another local decision model can be added later | Opus | high | - | P3-01 | Every answer parses into its type; a second backend can be registered in a test |
| [P3-05b](https://github.com/radumarias/robsidian/issues/62) | Router evals wired to the P0-S7 set, with a pass mark per device class | Sonnet | high | - | P3-05a | CI reports accuracy per question type |
| [P3-06a](https://github.com/radumarias/robsidian/issues/63) | Tool boundary design and `vault.propose_edit`: the change is applied to a copy of the note's Yjs document and returned as a diff, never written | Opus | high | advise | P1-02b | A proposed edit leaves the note untouched until it is accepted |
| [P3-06b](https://github.com/radumarias/robsidian/issues/64) | The other tools with schemas and idempotency keys: search, read, move, tag, link, create note | Sonnet | high | - | P3-06a | Each tool has a schema test and a replay test |
| [P3-07](https://github.com/radumarias/robsidian/issues/65) | Agent loop in the core: Rig with rig-durable, log storage in the browser and natively, resume after a reload or crash | Opus | xhigh | - | D-09, P3-02, P3-03, P3-06a | A run killed at any step resumes and no tool runs twice |
| [P3-08a](https://github.com/radumarias/robsidian/issues/66) | Agent safety design and enforcement: clipped pages, PDFs and shared notes are marked untrusted, remote images never load on their own, anything that leaves the device needs approval | Opus | xhigh | advise | P3-07 | Each rule has an enforcement point in code and a test |
| [P3-08b](https://github.com/radumarias/robsidian/issues/67) | Prompt-injection test suite against those rules | Opus | high | - | P3-08a | The suite runs in CI and every case holds |
| [P3-09](https://github.com/radumarias/robsidian/issues/68) | Diff review: accept, accept part, reject | Sonnet | high | - | P3-06a | Accepting part of a diff writes only that part |
| [P3-10](https://github.com/radumarias/robsidian/issues/69) | Chat side panel, ask about a selection, command palette entries | Sonnet | medium | - | P3-07 | End-to-end test passes on web and desktop |
| [P3-11](https://github.com/radumarias/robsidian/issues/70) | Semantic search: a small embedding model on the same runtimes, a vector index in the core | Opus | high | - | P3-02, P3-03 | Search finds a note by meaning in the fixture vault |
| [P3-12](https://github.com/radumarias/robsidian/issues/71) | Gate: scripted agent tasks on web and desktop; the default model per device class is set | Opus | high | - | all of P3 | The owner passes the gate |

## Phase 4: end-to-end encrypted sync (7 to 8 weeks)

Goal: devices sync through a server that can read nothing. The two specs come first and
nothing is built before they are reviewed.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [P4-01](https://github.com/radumarias/robsidian/issues/72) | Spec `docs/design/keys.md`: threat model (server, network, stolen device, record now and decrypt later), key hierarchy, unlock paths (passkey PRF, Argon2id passphrase, recovery phrase), X-Wing wrapping per device, Ed25519 with ML-DSA-65 identities, enrolment, rotation and revocation, what the server stores and what metadata it can see | Fable | high | - | P0-S5 | Spec merged, with a table of every key and who can read it |
| [P4-02](https://github.com/radumarias/robsidian/issues/73) | Spec `docs/design/sync.md`: the encrypted update log per vault, ordering, snapshots and compaction without server decryption, catch-up, signed chain heads, rollback and fork detection, the genesis rule, blobs, per-note objects for shared notes, failure cases. Twin groups (P1-02e): every member's document held while its keeper is live and kept until applied everywhere, no entry in a mark purged, and a merge's vault update uploaded no later than its note updates and applied before them | Fable | high | - | P4-01, P0-S4, P1-02a, P1-02e | Spec merged, with a state machine and message tables |
| [P4-03](https://github.com/radumarias/robsidian/issues/74) | Independent review of both specs: look for attacks, ambiguity and missing cases. Fable answers each finding | Opus | xhigh | - | P4-02 | Findings file merged; every finding is closed, or accepted by the owner |
| [P4-04](https://github.com/radumarias/robsidian/issues/75) | Crypto module in the core per the keys spec: AEAD through rencfs, X-Wing wrap, hybrid signatures, key derivation, zeroize, known-answer tests | Opus | xhigh | advise | P4-03, E-04 | Known-answer tests pass natively and in Wasm |
| [P4-05a](https://github.com/radumarias/robsidian/issues/76) | Passkey unlock with the WebAuthn PRF extension on the web | Opus | high | advise | P4-04 | A vault unlocks with a passkey in Chrome and Safari |
| [P4-05b](https://github.com/radumarias/robsidian/issues/77) | Passphrase (Argon2id) and recovery phrase unlock | Opus | high | - | P4-04 | Each path unlocks the same vault key |
| [P4-06a](https://github.com/radumarias/robsidian/issues/78) | Sync Worker design: API, sessions, D1 schema for accounts, device public keys and wrapped keys, rate limits | Opus | high | - | P4-03 | Design merged; no column can hold plaintext |
| [P4-06b](https://github.com/radumarias/robsidian/issues/79) | Worker routes and D1 migrations in `workers-rs` | Sonnet | high | - | P4-06a | Route tests pass against a local Worker |
| [P4-07](https://github.com/radumarias/robsidian/issues/80) | Vault Durable Object: append-only encrypted log in its SQLite, WebSocket relay with hibernation, snapshot acceptance and compaction as the spec says | Opus | xhigh | advise | P4-06a | The object passes the spec's state-machine tests |
| [P1-02d](https://github.com/radumarias/robsidian/issues/161) | Document model, attaching: the join (`plan_join`, `apply_join`), local aliases, attachment conflict copies and attachment merges (split from P1-02b). A local alias resolves to its entry, then through that entry's twin group (P1-02e) | Opus | xhigh | advise | P1-02b, P1-02e | A unit test passes for each example the note assigns to P1-02d: E17 (alias half, with an alias of a twin group's member resolving to its keeper), E27 to E33, E34, E35 |
| [P1-02e](https://github.com/radumarias/robsidian/issues/195) | Document model, twin merges: fix Known limits 8 (three or more twins decided apart) and 9 (the `merged` mark overwritten by a concurrent restore) of the document-model note, found by P1-02c; a design change, written and advised on before code | Opus | xhigh | advise | P1-02c | `three_twins_decided_apart_double` and `twin_mark_overwritten_by_a_restore_doubles` pass un-ignored, P1-02c's random runs (including seeds 11677, 16775, 10651, 11384) converge, and Known limits 8 and 9 are gone from the note |
| [P1-08c](https://github.com/radumarias/robsidian/issues/204) | Link rewriting, concurrent renames: the private journal and the L3 fixes of the document-model note (E37, E38), on the `rw` ranges P1-08a writes. L3 also covers the two twin-group cases of E5a (P1-02e): a twin whose rename was dropped because it is not its group's keeper (Known limit 10), and a link rewritten in two twins before the mark that joins them, which then reads both new names run together (Known limit 12) | Opus | xhigh | - | P1-08a, P1-02e | Unit tests for E37, E38 and E5a's dropped rename pass on the two-device harness; a test of a link rewritten in two twins before their mark shows it holding one name, or Known limit 12 stays in the note with the reason; and a random test of concurrent renames on two devices leaves no link holding two names |
| [P1-02f](https://github.com/radumarias/robsidian/issues/205) | Incremental vault view, from P1-16b and the P1-17 gate: a vault-document change updates the view from the paths it touched instead of recomputing it, and trashed notes' documents are not reloaded on every change. Twin groups (P1-02e) included: written groups grow with their marks, the view's groups also shrink when a merge decided and not written dissolves, a mark can wait for the entry it names, and a keeper switch moves a whole group at once | Opus | xhigh | - | P1-02e | `create_note` at 5,000 notes takes under 5 ms natively (40 ms now), and P1-02c's random runs pass with the view checked against a full recompute after every step |
| [P1-02g](https://github.com/radumarias/robsidian/issues/221) | Strict random runs, found by P1-02e: runs 11631 and 16981 of P1-02c's random test fail under `ROBSIDIAN_PROP_STRICT=1` ("zombie: deleted … is back in a.md") on one device with outside edits, a delete and a Known-limit-7 conflict copy, before and after P1-02e. Decide whether the model or the test's oracle is wrong and fix that one | Opus | xhigh | - | P1-02e | `ROBSIDIAN_PROP_STRICT=1` random runs 0 to 19,999 pass in release, and the note says which side was wrong |
| [P4-08](https://github.com/radumarias/robsidian/issues/81) | Sync engine in the core: outbox and inbox, encrypt and sign, apply remote updates, offline queue, resume, snapshots made by clients. Joining a vault that is already synced goes through P1-02d's `attach_as_joiner`: open editors are held read-only while it runs, since an update sent between its flush and the `Reset` is refused with `lineageChanged`; a join refused as `busy` is retried; its conflict copies are shown and then acknowledged | Opus | xhigh | advise | P4-04, P4-07, P1-02d, P1-02e, P1-08c | Two devices converge after any mix of offline edits |
| [P4-09](https://github.com/radumarias/robsidian/issues/82) | Attachments: chunked rencfs streams to R2. A disk record for bytes fetched from another device is marked as fetched, so that only the device that wrote bytes makes E34's conflict copy of them. A file that appears at a copied attachment's path before its bytes are fetched (a new file over a visible entry with no record here) gets a rule (P1-02d) | Opus | high | - | P4-08 | A 1 GB file syncs, resumes after a break and verifies |
| [P4-10a](https://github.com/radumarias/robsidian/issues/83) | Device enrolment, device list, revoke and key rotation in the core | Opus | xhigh | advise | P4-08 | A revoked device cannot read updates made after the revoke |
| [P4-10b](https://github.com/radumarias/robsidian/issues/84) | Enrolment and device screens | Sonnet | medium | - | P4-10a | End-to-end test passes |
| [P4-11](https://github.com/radumarias/robsidian/issues/85) | Desktop on the same engine | Sonnet | high | - | P4-08, P2-08 | Web and desktop converge on the fixture vault |
| [P4-12](https://github.com/radumarias/robsidian/issues/86) | Simulation tests: many clients and an in-process server, with dropped, repeated and reordered messages and crashes in the middle of a snapshot | Opus | xhigh | - | P4-08 | 10,000 seeded runs converge; each failing seed replays |
| [P4-13](https://github.com/radumarias/robsidian/issues/87) | Zero-access check in CI: capture every request, D1 row, R2 object and log line in tests and fail on any plaintext or key | Sonnet | high | - | P4-08 | The check fails on a seeded leak |
| [P4-14](https://github.com/radumarias/robsidian/issues/88) | First sync of a 10,000-note vault within Durable Object limits | Sonnet | high | - | P4-08, P1-02f | Measured, with time and storage in the pull request |
| [P4-15](https://github.com/radumarias/robsidian/issues/89) | Security review before release: read the crypto and sync code against both specs and list findings by severity | Fable | high | - | P4-04 to P4-13 | Findings file merged |
| [P4-16](https://github.com/radumarias/robsidian/issues/90) | Fix the review findings | Opus | xhigh | advise | P4-15 | Every finding is fixed, or accepted by the owner |
| [P4-17](https://github.com/radumarias/robsidian/issues/91) | Gate | Opus | high | - | all of P4 | The owner passes the gate |

## Phase 5: power features (5 to 7 weeks)

Goal: the features that make it a daily tool, then the v1 release.

| ID | Work | Model | Effort | Fable | Needs | Done when |
|---|---|---|---|---|---|---|
| [P5-01a](https://github.com/radumarias/robsidian/issues/92) | Query language design: a grammar for Obsidian's search operators (`file:`, `path:`, `tag:`, `line:`, `section:`, regex, and, or, not), the AST, and the plan onto FTS5 and the metadata tables | Opus | high | - | P1-04a | Design merged with twenty example queries and their plans |
| [P5-01b](https://github.com/radumarias/robsidian/issues/93) | Parser with `chumsky`, and tests | Sonnet | high | - | P5-01a | The example queries parse; bad input gives a clear error |
| [P5-01c](https://github.com/radumarias/robsidian/issues/94) | Planner and executor | Opus | high | - | P5-01b | The example queries return the fixture's expected results |
| [P5-02](https://github.com/radumarias/robsidian/issues/95) | Live `query` code blocks in notes | Sonnet | high | - | P5-01c | A block updates when a matching note changes |
| [P5-03a](https://github.com/radumarias/robsidian/issues/96) | Tasks: parse the Obsidian Tasks format (dates, priority, recurrence) and subtasks, with compatibility tests | Sonnet | high | - | P0-04 | The Tasks fixture parses to the expected list |
| [P5-03b](https://github.com/radumarias/robsidian/issues/97) | Task views and filters | Sonnet | medium | - | P5-03a, P5-01c | End-to-end test passes |
| [P5-04](https://github.com/radumarias/robsidian/issues/98) | Kanban boards in the Obsidian Kanban file format; a move is written back as a Markdown edit | Sonnet | high | - | P1-05a | A board edited here opens unchanged in Obsidian Kanban |
| [P5-05](https://github.com/radumarias/robsidian/issues/99) | Properties: a typed frontmatter editor, and search by property | Sonnet | medium | - | P5-01c | Editing a property keeps the frontmatter valid |
| [P5-06](https://github.com/radumarias/robsidian/issues/100) | Graph view | Sonnet | high | - | P1-04b | The graph of the fixture vault matches its link table |
| [P5-07a](https://github.com/radumarias/robsidian/issues/101) | Note history design: Yjs snapshots per note, storage growth, behaviour with sync | Opus | high | - | P4-17 | Design merged |
| [P5-07b](https://github.com/radumarias/robsidian/issues/102) | History panel with diff and restore | Sonnet | medium | - | P5-07a | A restore brings back the chosen version as a new edit |
| [P5-08](https://github.com/radumarias/robsidian/issues/103) | Agent tools for tasks, boards and queries | Sonnet | medium | - | P5-03a, P5-04, P3-06b | Each tool has a schema test and a replay test |
| [P1-01d](https://github.com/radumarias/robsidian/issues/206) | Second tab as a follower, from the P1-17 gate: requests forwarded to the leader over BroadcastChannel, and leader takeover, as storage.md and the core API's Epochs rule describe | Opus | high | - | P1-01c | Two browser tabs edit one note in one OPFS vault and converge; when the leader tab closes, the other serves requests within 250 ms plus the open |
| [P5-09a](https://github.com/radumarias/robsidian/issues/104) | Hardening: accessibility, onboarding, error reports that carry no note content | Sonnet | medium | - | - | An accessibility audit passes; an error report holds no note text |
| [P5-09b](https://github.com/radumarias/robsidian/issues/105) | Performance pass across web and desktop | Opus | high | - | - | Budgets are met, or each miss is listed |
| [P5-10](https://github.com/radumarias/robsidian/issues/106) | v1 gate: release checklist | Opus | high | - | all of P5 | The owner decides the release |
