# Architecture

Robsidian is a Markdown notes app that opens an Obsidian vault unchanged. One Rust core,
`robsidian-core`, holds the logic for every client: the web app today, then desktop,
Android and iOS. A few rules do not bend:

- Notes stay plain `.md` files that Obsidian opens unchanged.
- Every AI model runs on the device. There is no cloud model and no model proxy.
- Servers are zero-access. They store and relay ciphertext only. No plaintext, key, note
  title or search index leaves a device.
- The CRDT is Yjs: `yrs` in the core, `yjs` in the editor.
- No home-made cryptography. Keys are wrapped with X-Wing, signatures are Ed25519 with
  ML-DSA-65, and file encryption goes through rencfs.

The full list is under "Fixed decisions" in the [plan README](plan/README.md).

**What is built today** is the web app of Phase 0 and Phase 1: the core in a Web Worker,
vaults in browser storage, the editor with Live Preview, the index and its panels, search,
and a temporary passkey lock. It is deployed at
<https://robsidian-web.42dev.workers.dev>. Desktop, the agent, sync, Android and iOS are
planned. Notes are **not encrypted at rest** yet: the passkey lock is an access gate, and
encryption comes with Phase 4.

Each part below is marked **built** or **planned (Phase N)**. The phases are in
[tasks-v1.md](plan/tasks-v1.md) and [tasks-after-v1.md](plan/tasks-after-v1.md).

## 1. System overview (target state)

Solid boxes are built. Dashed boxes are planned.

```mermaid
flowchart TB
  subgraph clients["Clients"]
    web["Web app<br/>React + CodeMirror 6"]
    desk["Desktop<br/>GPUI shell + editor webview"]
    android["Android<br/>Compose + editor WebView"]
    ios["iOS<br/>editor WebView"]
  end

  subgraph core["robsidian-core (Rust)"]
    vault["Vault: notes as Yjs docs (yrs)"]
    index["Index: SQLite + FTS5"]
    store["Storage trait"]
    agent["Agent + local models"]
    crypto["Keys + crypto (rencfs, X-Wing)"]
    syncengine["Sync engine"]
  end

  web -- "Wasm in a Web Worker" --> core
  desk -.->|"in process"| core
  android -.->|"UniFFI"| core
  ios -.->|"UniFFI"| core

  store --> files[("Vault files<br/>OPFS SQLite on web,<br/>.md folders elsewhere")]

  subgraph cloud["Cloudflare"]
    assets["Static assets<br/>(serves the web app)"]
    relay["Sync Worker + Durable Object<br/>per vault: ciphertext only"]
    r2[("R2: encrypted attachments")]
  end

  assets --> web
  syncengine -.->|"encrypted updates"| relay
  relay -.-> r2

  classDef planned stroke-dasharray: 5 5,color:#777
  class desk,android,ios,agent,crypto,syncengine,relay,r2 planned
```

| Part | Status |
|---|---|
| Web app, core in Wasm, index, storage on the web | built (Phases 0 and 1) |
| Desktop: GPUI shell, the shared editor in `gpui-webview`, real folders, `notify` watcher | planned (Phase 2). `crates/desktop` is a stub |
| Agent: Rig with rig-durable, WebLLM on the web, llama.cpp natively | planned (Phase 3) |
| Keys, crypto, sync engine, Sync Worker and Durable Object | planned (Phase 4). `crates/sync-worker` is a stub; spike P0-S4 proved the relay shape |
| Locked vaults (rencfs at rest) | planned (Phase 5b) |
| Android (Kotlin Multiplatform, Compose, UniFFI through `core-ffi`) | planned (Phase 6). `crates/core-ffi` is a stub |
| iOS | planned (Phase 9) |

Every client uses the same CodeMirror 6 editor bundle. On desktop and mobile it runs in a
webview and talks to the native core with a subset of the worker protocol ("boundary B"
in [worker-protocol.md](design/worker-protocol.md)).

## 2. The web app today

All built. The page runs the UI. A dedicated Web Worker runs the core, compiled to Wasm.
They talk with the typed messages of the worker protocol: `hello` and `ready`, then
`request` and `reply`, plus `event` (vault and index changes) and `doc` (note updates).

```mermaid
flowchart LR
  subgraph page["Main thread (page)"]
    ui["React shell<br/>file tree, tabs, panes,<br/>palette, switcher"]
    editor["CodeMirror 6<br/>Live Preview + yjs Y.Doc"]
    panels["Panels<br/>outline, backlinks, tags,<br/>search"]
    lock["Passkey lock<br/>WebAuthn PRF + phrase"]
    client["CoreClient<br/>(core/client.ts)"]
  end

  subgraph worker["Web Worker"]
    host["worker.ts + vaultHost.ts<br/>registry, Web Lock"]
    cw["CoreWorker (core-wasm)"]
    disp["Dispatcher"]
    v["Vault + DocSessions (yrs)"]
    idx[("Index: in-memory<br/>SQLite + FTS5")]
  end

  db[("OPFS: one SQLite db per vault<br/>file table + state + op log")]
  idb[("IndexedDB<br/>vault registry")]
  ls[("localStorage<br/>layout, lock record")]

  ui --> client
  editor -- "applyUpdate / doc" --> client
  panels -- "index queries" --> client
  client <-- "worker protocol<br/>(postMessage)" --> host
  host --> cw --> disp --> v
  v --> idx
  v --> db
  host --> idb
  lock --> ls
  ui --> ls
```

- **Storage** ([storage.md](design/storage.md), spike [P0-S1](spikes/P0-S1.md)): each vault
  is one SQLite database in OPFS, through `rusqlite`, `sqlite-wasm-rs` and its sahpool VFS.
  Notes are rows of a file table, not loose OPFS files. A note write and the core's state
  commit in one transaction. The `.md` files leave the browser through export as a zip.
- **One tab per vault**: `openVault` takes the Web Lock `robsidian-vault-<VaultId>`. A
  second tab is told the vault is open elsewhere. Forwarding from follower tabs is not
  built yet.
- **Index** ([index.md](design/index.md)): a separate in-memory SQLite database, rebuilt
  when the vault opens and kept current by diffing a changed note's rows.
- **Editor** ([live-preview.md](design/live-preview.md)): CodeMirror 6 with Live Preview,
  wikilinks, KaTeX, Mermaid through Pele, and tables. Each note is a `Y.Doc` bound with
  `y-codemirror.next`; undo only removes the local user's edits.
- **Lock** ([temp-lock.md](design/temp-lock.md)): a passkey (WebAuthn PRF) or a 24-word
  phrase unwraps a vault key with WebCrypto. It is an access gate only. Notes stay
  plaintext in OPFS until Phase 4 replaces its insides.
- **Deploy** ([deploy.md](deploy.md)): a static Vite build served by Cloudflare Workers
  static assets, with a preview URL per pull request. There is no server code.

## 3. What happens when you type

All built. Names are from [core-api.md](design/core-api.md),
[worker-protocol.md](design/worker-protocol.md),
[document-model-impl-plan.md](design/document-model-impl-plan.md),
[index.md](design/index.md) and [panels.md](design/panels.md).

```mermaid
sequenceDiagram
  participant CM as CodeMirror + yjs
  participant CS as coreSource.ts
  participant W as Worker (Dispatcher)
  participant V as Vault (yrs)
  participant DB as OPFS SQLite
  participant IX as Index
  participant P as Panels

  CM->>CS: keystroke, Y.Doc emits update (v1)
  CS->>W: request applyUpdate(session, lineage, update)
  W->>V: DocSession.apply_update
  V->>DB: commit update as a tail row (durable)
  V->>IX: Index::apply (diff of the note's rows)
  V-->>W: events: IndexUpdated
  W-->>CS: reply ok
  W-->>P: event IndexUpdated
  P->>W: refetch outline, backlinks, tags
  W-->>P: reply with rows
  Note over V,DB: about 500 ms after the last edit (write debounce)
  V->>DB: flush: write note bytes + new base + disk record, one transaction
```

- The editor sends each update in the task that made it and does not wait for the
  previous reply. The core applies one session's updates in order and commits waiting
  updates as one group.
- An edit is durable once `applyUpdate` is answered. The `.md` bytes follow after the
  write debounce (`VaultOptions::write_debounce_ms`, 500 ms by default).
- Updates from elsewhere (another pane, an outside change) reach the editor as `doc`
  messages with a non-local origin, which the undo manager ignores.
- On the 5,000-note vault a typed heading shows in the outline 120 to 250 ms after the
  first key ([performance.md](design/performance.md)).

## 4. Sync and keys

Planned (Phase 4). The specs `keys.md` (P4-01) and `sync.md` (P4-02) are not written yet,
so this is the shape from the plan and from spike [P0-S4](spikes/P0-S4.md), not a design.

```mermaid
flowchart LR
  subgraph devA["Device A"]
    coreA["Core: yrs + sync engine"]
    keysA["Vault key<br/>unlocked by passkey PRF,<br/>passphrase or phrase"]
  end
  subgraph devB["Device B"]
    coreB["Core: yrs + sync engine"]
  end
  subgraph cf["Cloudflare (zero-access)"]
    sw["Sync Worker<br/>accounts, device keys (D1)"]
    dobj["Durable Object per vault<br/>append-only log of<br/>encrypted updates"]
    r2[("R2: encrypted<br/>attachment chunks")]
  end

  keysA --> coreA
  coreA -- "encrypted, signed updates" --> dobj
  dobj -- "relay + replay by seq" --> coreB
  coreA -- "rencfs streams" --> r2
  sw -- "vault key wrapped per<br/>device with X-Wing" --> coreB
```

- Each device holds an identity key (Ed25519 with ML-DSA-65). The vault key is wrapped for
  each enrolled device with X-Wing. Unlock is by passkey PRF, an Argon2id passphrase or
  a recovery phrase.
- Each Yjs update is encrypted and signed on the device. The Durable Object stores
  `(seq, envelope)` rows and relays them over hibernating WebSockets. It never parses an
  update.
- Clients make snapshots that replace a prefix of the log, since the server cannot merge.
- Attachments go to R2 as chunked rencfs streams.
- A CI check (P4-13) fails if any request, row, object or log line holds plaintext or a key.

## Code map

| Path | Responsibility | Status |
|---|---|---|
| `crates/core/src/api` | Every type that crosses a boundary: ids, paths, `Request`, `Reply`, `Event`, `CoreError` | built |
| `crates/core/src/protocol` | Two-stage decoding and the `Dispatcher` that serves the worker protocol | built |
| `crates/core/src/vault` | `Vault`, `DocSession`, scan and import, outside changes, op log, flush, renames | built |
| `crates/core/src/model` | The pure document model: vault document, note text, genesis, lineage | built |
| `crates/core/src/storage` | `Storage` trait, memory backend, SQLite backend (OPFS on web), conformance suite | built |
| `crates/core/src/index` | In-memory SQLite index, FTS5, link resolution, queries | built |
| `crates/core/src/links` | Obsidian link rules and link rewriting on rename | built |
| `crates/core/src/markdown` | `comrak` parsing into one metadata struct per note | built |
| `crates/core/src/env` | `Env`: what the core asks of its host (time, spawn, yield) | built |
| `crates/core-wasm` | `CoreWorker`, `WebEnv`, `JsHost`: the core in a Web Worker | built |
| `crates/core-ffi` | UniFFI bindings for Android and iOS | stub, planned (Phase 6) |
| `crates/desktop` | GPUI desktop shell | stub, planned (Phase 2) |
| `crates/sync-worker` | workers-rs Sync Worker and vault Durable Object | stub, planned (Phase 4) |
| `apps/web/src/core` | Worker script, vault host glue, typed `CoreClient`, generated protocol types | built |
| `apps/web/src/vault` | Vault session, picker, lock screens | built |
| `apps/web/src/editor` | CodeMirror 6 setup, Yjs binding (`yjs/`), Live Preview, links, math | built |
| `apps/web/src/panels` | Side panels: index panels, search, bookmarks, projects | built |
| `apps/web/src/lock` | Temporary passkey and phrase lock (WebCrypto, WebAuthn) | built, temporary |
| `apps/web/src/filetree`, `layout`, `commands`, `switcher`, `search`, `daily`, `export`, `singlefile` | Shell features: tree, panes, palette, quick switcher, search, daily notes, zip export, single files | built |
| `apps/web/src/storage`, `state` | Small `localStorage` stores for layout and settings | built |
| `spikes/` | Throwaway spike code (P0-S1 OPFS, P0-S4 Yjs relay) | spikes |

## Where to read next

- [plan/README.md](plan/README.md): how work is planned and the fixed decisions.
- [design/core-api.md](design/core-api.md): the public surface of the core, the async model, errors.
- [design/worker-protocol.md](design/worker-protocol.md): messages between a UI and the core.
- [design/storage.md](design/storage.md): the storage trait, the state store, the browser backend.
- [design/document-model.md](design/document-model.md): file ids, the path map, note documents, the genesis rule.
- [design/document-model-impl-plan.md](design/document-model-impl-plan.md): how the document model is built, flow by flow.
- [design/index.md](design/index.md): the index schema, full text, updates and queries.
- [design/link-resolution.md](design/link-resolution.md): Obsidian's link rules and link rewriting.
- [design/live-preview.md](design/live-preview.md): editor decorations, the reveal rule, rendering.
- [design/panels.md](design/panels.md): how the index panels get and refresh their data.
- [design/search-panel.md](design/search-panel.md): the full-text search panel.
- [design/commands.md](design/commands.md): commands, hotkeys, palette and quick switcher.
- [design/bookmarks.md](design/bookmarks.md): bookmarks, favourites and projects.
- [design/daily-notes.md](design/daily-notes.md): daily notes and templates.
- [design/performance.md](design/performance.md): measurements on a 5,000-note vault.
- [design/temp-lock.md](design/temp-lock.md): the temporary passkey lock and its limits.
- [spikes/P0-S1.md](spikes/P0-S1.md): SQLite in OPFS in a Web Worker.
- [spikes/P0-S4.md](spikes/P0-S4.md): a Yjs relay through an encrypted Durable Object.
- [deploy.md](deploy.md): deploying the web app to Cloudflare.
