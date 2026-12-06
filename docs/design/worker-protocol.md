# Worker protocol: messages between a UI and the core

Row: P0-05a ([#6](https://github.com/radumarias/robsidian/issues/6)). Status: first
version, built with its types, dispatcher skeleton and round-trip tests. P0-05b
([#7](https://github.com/radumarias/robsidian/issues/7)) added `CoreWorker`, the web
worker and client, and the UTF-16 ranges (see [Open questions](#open-questions)).

This note specifies the typed messages a UI and `robsidian-core` exchange: the Web Worker
uses them now, and the desktop and mobile editor bridge (boundary B) uses a subset later.
It builds on [core-api.md](core-api.md), which owns the vault API, the boundaries, the
multi-tab model and the error kinds. Where this note and that one differed, that one was
changed in the same pull request; [Changes to core-api.md](#changes-to-core-apimd) lists
each change, and core-api.md lists them too under "Changes made by P0-05a".

| What | Where |
|---|---|
| The message types | `crates/core/src/api/protocol.rs` (`robsidian_core::api`) |
| Two-stage decoding and the dispatcher | `crates/core/src/protocol.rs` (`robsidian_core::protocol`) |
| One sample of every message variant | `crates/core/src/protocol/samples.rs` (feature `test-util`) |
| `JsValue` conversion with the fixed settings | `crates/core-wasm/src/codec.rs` |
| `CoreWorker`, the `wasm-bindgen` class around the dispatcher (P0-05b) | `crates/core-wasm/src/worker.rs` |
| The worker host, the module worker and the typed client (P0-05b) | `apps/web/src/core/host.ts`, `worker.ts`, `client.ts` |
| Wasm build for the web | `apps/web/scripts/build-core.mjs` (`pnpm --filter web build:core`), output in `apps/web/src/core/pkg/` (gitignored) |
| The generated TypeScript | `apps/web/src/core/protocol.gen.ts` |
| Round-trip tests | `crates/core/src/protocol/tests.rs` (JSON), `crates/core-wasm/tests/round_trip.rs` and `tests/worker.rs` (Wasm in Node) |

## Decisions in one list

1. One set of messages serves W (a tab's UI and its own worker), T (a follower's worker
   and the leader's, wrapped in `TabMessage`) and B (the editor web view and a native
   host, a subset). There is no second encoding to keep in step.
2. Every enum is internally tagged (`type`, or `status` for `Outcome`, `kind` for
   `CoreError`), camelCase, with struct or unit variants only. A reply carries its value
   in a `value` field.
3. A client starts with `hello` and waits for `ready`. It says `hello` again after every
   `epoch`.
4. Every request gets exactly one `reply` with its id, also when it is cancelled, fails
   to parse, or is interrupted by a leader change. A `cancel` and a `hello` never get a
   `reply`.
5. Each request type has a class: `local`, `read`, `write` or `session`. The class says
   who answers it (`local` requests are never forwarded on T) and what happens to it when
   the leader changes. The class lives in `Request::CATALOGUE`, and the TypeScript gets
   it as the `REQUESTS` table.
6. Incoming client messages are parsed in two stages, so a body that does not parse is
   still answered with its id.
7. `PROTOCOL_VERSION` is 1. Adding a request, reply, event or error code does not raise
   it; removing or changing one does.
8. Bytes are `Uint8Array` on W and T, also inside tagged enums (tested), and base64 text
   on B (the bridge codec of P2-01).
9. The TypeScript is generated from the Rust types into one file, and a test fails when
   the file is stale.

## Envelope

```ts
// UI to worker (W), editor to host (B). Forwarded on T inside `forward`.
type ClientMessage =
  | { type: "hello", protocolVersion: number }
  | { type: "request", id: RequestId, request: Request }
  | { type: "cancel", id: RequestId };

// Worker to UI (W), host to editor (B). Relayed on T inside `deliver`.
type ServerMessage =
  | { type: "ready", protocolVersion: number, coreVersion: string, epoch: Epoch, role: "leader" | "follower" }
  | { type: "epoch", epoch: Epoch }
  | { type: "reloadRequired", protocolVersion: number }
  | { type: "reply", id: RequestId, outcome: Outcome }
  | { type: "event", sub: SubscriptionId, event: Event }
  | { type: "doc", session: SessionId, event: DocEvent }
  | { type: "fatal", message: string };

type Outcome = { status: "ok", value: Reply } | { status: "err", error: CoreError };
```

| Field | Rule |
|---|---|
| `id` | A `u32` the client picks, unique among its pending requests. The core keys requests by `(ClientId, RequestId)`, so two tabs may use the same ids |
| `epoch` | 16 lowercase hex characters, new for every core instance |
| `role` | `leader` when this tab's worker runs the core; always `leader` natively |
| `coreVersion` | The core crate's version, for logs and error reports |
| `fatal.message` | A panic message. Not safe in an error report |

Unknown tags are expected: a client ignores a `ServerMessage`, `Event` or `DocEvent` type
it does not know, treats an unknown `ErrorCode` as `other` and an unknown error kind as
`internal`. The core answers an unknown request type with `unsupported`/`unknownRequest`.

## Versioning

`PROTOCOL_VERSION` (`robsidian_core::api::PROTOCOL_VERSION`, and `PROTOCOL_VERSION` in
the generated TypeScript) appears in:

- `hello` and `ready` on W and B;
- the tab channel's name, `robsidian-v<PROTOCOL_VERSION>-vault-<VaultId>`, so tabs of
  different versions never share one;
- `TabMessage` `hello` and `leader`, and `ControlMessage` `leader` and `newer`.

It is raised when a peer of the old version would misread a message: a removed or renamed
variant or field, a field whose meaning changed, a changed ordering rule. Adding a
variant, a field with a default, or an error code does not raise it.

A `hello` with another version is answered with `reloadRequired { protocolVersion }`,
holding the higher of the two versions. The side with the lower version reloads (the web
UI reloads the page; a native host that is older than its editor bundle cannot happen,
since they ship together, and logs a bug). A `hello` that does not parse at all is
treated the same way: its sender speaks another version.

Version skew between tabs uses the version-free control channel of core-api.md
([Version skew](core-api.md#version-skew)) unchanged.

## Message catalogue

### Requests

Classes: **local** is answered by the tab's own worker and never forwarded on T; **read**
is resent unchanged after a leader change; **write** and **session** pending at a leader
change fail with `interrupted`/`leaderChanged` (see [Leader change](#leader-change)).
**B** marks the editor-host subset.

| `type` | Fields | Reply | Class | B | Vault side |
|---|---|---|---|---|---|
| `listVaults` | | `vaultList` | local | | the registry |
| `createVault` | `name` | `vaultSummary` | local | | the registry |
| `deleteVault` | `vaultId` | `unit` | local | | the registry |
| `openVault` | `spec`, `options` | `vaultInfo` | session | | `Vault::open` |
| `closeVault` | | `unit` | session | | detach; `Vault::close` for the last client |
| `vaultInfo` | | `vaultInfo` | read | | `Vault::info` |
| `list` | `dir` | `dirListing` | read | | `Vault::list` |
| `entry` | `id` | `fileEntry` | read | yes | `Vault::entry` |
| `idForPath` | `path` | `maybeFileId` | read | yes | `Vault::id_for_path` |
| `listFiles` | `dir`, `recursive` | `fileList` | read | | `Storage::list` |
| `readText` | `id` | `text` | read | yes | `Vault::read_text` |
| `readBytes` | `id` | `bytes` | read | | `Vault::read_bytes` |
| `readFileRange` | `path`, `offset`, `len` | `bytes` | read | | `Storage::read_range` |
| `readFiles` | `reads: FileRead[]` | `fileBatch` | read | | `Storage::read_ranges` (P5-09g) |
| `createNote` | `path`, `text` | `fileEntry` | write | | `Vault::create_note` |
| `writeFile` | `path`, `bytes`, `overwrite`, `modified` | `fileEntry` | write | | `Vault::write_file` |
| `writeFileBegin` | `path`, `overwrite`, `modified` | `upload` | write | | `Storage::create_writer` |
| `writeFileChunk` | `upload`, `bytes` | `unit` | write | | the writer |
| `writeFileCommit` | `upload` | `fileEntry` | write | | the writer |
| `writeFileAbort` | `upload` | `unit` | write | | the writer |
| `rename` | `id`, `to`, `options` | `fileEntry` | write | | `Vault::rename` |
| `delete` | `id`, `mode` | `unit` | write | | `Vault::delete` |
| `createFolder` | `path` | `unit` | write | | `Vault::create_folder` |
| `renameFolder` | `from`, `to`, `options` | `unit` | write | | `Vault::rename_folder` |
| `deleteFolder` | `path`, `mode` | `unit` | write | | `Vault::delete_folder` |
| `metadata` | `id` | `noteMetadata` | read | yes | `Vault::metadata` (not in the skeleton yet) |
| `parseMarkdown` | `text` | `noteMetadata` | local | | `markdown::parse_note`; works now |
| `backlinks` | `id` | `linkRefs` | read | | `Vault::backlinks` |
| `outgoingLinks` | `id` | `linkRefs` | read | | `Vault::outgoing_links` |
| `unresolvedLinks` | `id` (or `null`) | `linkRefs` | read | | `Vault::unresolved_links` |
| `unlinkedMentions` | `id` | `mentions` | read | | `Vault::unlinked_mentions` |
| `tags` | | `tagCounts` | read | | `Vault::tags` |
| `filesWithTag` | `tag` | `fileRefs` | read | | `Vault::files_with_tag` |
| `aliases` | `id` (or `null`) | `aliasRefs` | read | | `Vault::aliases` |
| `outline` | `id` | `headings` | read | | `Vault::outline` |
| `tasks` | `id` (or `null`) | `taskRefs` | read | | `Vault::tasks` |
| `search` | `query`, `limit` | `searchHits` | read | | `Vault::search` |
| `query` | `request` | `queryResult` | read | | `Vault::query` (P5-01c) |
| `graph` | `options` | `graph` | read | | `Vault::graph` (P5-06) |
| `kanbanBoard` | `id` | `kanbanBoard` | read | | `Vault::kanban_board` (P5-04b) |
| `kanbanEdit` | `id`, `rev`, `op` | `kanbanBoard` | write | | `Vault::kanban_edit` (P5-04b) |
| `proposeEdit` | `id`, `request` | `proposedEdit` | write | | `Vault::propose_edit`, no key (P3-09) |
| `proposeCreate` | `path`, `text`, `summary` | `proposedEdit` | write | | `Vault::propose_create`, no key; the note is created when `acceptEdit` accepts it (P3-06b) |
| `proposeMove` | `id`, `to`, `summary` | `proposedEdit` | write | | `Vault::propose_move`, no key; the note moves when `acceptEdit` accepts it (P3-06b) |
| `proposal` | `id` | `proposedEdit` | read | | `Vault::proposal` (P3-09) |
| `proposals` | `file` (or `null`) | `proposedEdits` | read | | `Vault::proposals` (P3-09) |
| `acceptEdit` | `id`, `hunks` (or `null`) | `proposedEdit` | write | | `Vault::accept_edit`, or `accept_edit_hunks` with a list (P3-09) |
| `rejectEdit` | `id` | `proposedEdit` | write | | `Vault::reject_edit` (P3-09) |
| `resolveLinks` | `from`, `targets` | `resolvedTargets` | read | yes | `Vault::resolve_targets` (P1-06c) |
| `suggestLinks` | `from`, `query`, `limit` | `linkSuggestions` | read | yes | `Vault::suggest_links` (P1-06c) |
| `openDoc` | `id` | `docSnapshot` | session | yes | `Vault::open_doc` |
| `applyUpdate` | `session`, `lineage`, `update` | `unit` | session | yes | `DocSession::apply_update` |
| `closeDoc` | `session` | `unit` | session | yes | `DocSession::close` |
| `subscribe` | | `subscribed` | session | | `Vault::subscribe` |
| `unsubscribe` | `sub` | `unit` | session | | `Subscription::close` |

P1-01c wired the registry (`listVaults`, `createVault`, `deleteVault`), `openVault`,
`closeVault`, `vaultInfo`, the tree, content, file and folder requests, `metadata`,
`listFiles`, `subscribe` and `unsubscribe` (see [What P1-01c wired](#what-p1-01c-wired)).
P1-05a wired the document requests (`openDoc`, `applyUpdate`, `closeDoc`). The dispatcher
still answers `unsupported`/`capability` for the uploads (P1-15b import). `readFileRange` is served (P1-15b export: it writes dirty notes first). `rename` and `renameFolder` with
`updateLinks: true` rewrite links (P1-08a, link-resolution.md "Rewriting links"), and the
web's file tree always sends it. `writeFile`'s `modified` is accepted and not
yet applied by `Vault::write_file`.

`deleteVault` and `delete`/`deleteFolder` with mode `permanent` destroy user data: the UI
asks the user first, and no agent tool may send `deleteVault` (core-api.md).

Field shapes are in the generated TypeScript and in core-api.md's tables. The ones new in
this note:

| Type | Shape |
|---|---|
| `UploadId` | `number` (u32), a counter from 1 per epoch |
| `VaultSummary` | `{ vaultId: VaultId, name: string, createdAt: Timestamp, lastOpenedAt: Timestamp \| null }`. `name` is not safe in an error report |
| `FileList` | `{ entries: ListedFile[] }` |
| `ListedFile` | `{ path: VaultPath, kind: EntryKind, size: number, modified: Timestamp }`; no `FileId`, since untracked files are listed too |
| `EntryKind` | `"file" \| "dir" \| "other"` |
| `FileRead` | `{ path: VaultPath, offset: number, len: number }`, what a `readFileRange` asks for |
| `FileBatch` | `{ results: FileReadResult[], bytes: Uint8Array }`: one result for each read served, in order, and the bytes of the ones that succeeded, one after another |
| `FileReadResult` | `{ len: number, error: CoreError \| null }`: the bytes this read took from `bytes` (shorter than asked at the end of the file, 0 past it), or why it failed |
| `readFiles.reads` | Served in order while their `len`s add up to 2 MB (`READ_FILES_MAX_BYTES`) and there are at most 512 (`READ_FILES_MAX_COUNT`). The reply has `results.length` results, fewer than `reads.length` when the rest did not fit: ask again for them. A read with `len` over 2 MB fails alone with `invalid`/`badMessage` and uses none of the allowance (use `readFileRange`). A missing file, a folder, or a read error fails only its own entry; the request itself fails only when the vault is closed or the pending writes cannot be flushed |
| `readFileRange.offset` | `number` (u64 ≤ 2^53); `len` is a u32. The reply is shorter than `len` at the end of the file |

### Replies

| `type` | `value` |
|---|---|
| `unit` | none |
| `vaultList` | `VaultSummary[]`, most recently opened first |
| `vaultSummary` | `VaultSummary` |
| `vaultInfo` | `VaultInfo` |
| `dirListing` | `DirListing` |
| `fileEntry` | `FileEntry` |
| `maybeFileId` | `FileId \| null` |
| `fileList` | `FileList` |
| `text` | `string` |
| `bytes` | `Uint8Array` (base64 on B) |
| `fileBatch` | `FileBatch` (its `bytes` base64 on B) |
| `upload` | `UploadId` |
| `noteMetadata` | `NoteMetadata` |
| `linkRefs` | `LinkRef[]` |
| `mentions` | `Mention[]` |
| `tagCounts` | `TagCount[]` |
| `fileRefs` | `FileRef[]` |
| `aliasRefs` | `AliasRef[]` |
| `headings` | `Heading[]` |
| `taskRefs` | `TaskRef[]` |
| `searchHits` | `SearchHit[]` |
| `queryResult` | `QueryReply` |
| `graph` | `VaultGraph` |
| `kanbanBoard` | `KanbanBoard \| null` |
| `proposedEdit` | `ProposedEdit` |
| `proposedEdits` | `ProposedEdit[]` |
| `docSnapshot` | `DocSnapshot` |
| `subscribed` | `SubscriptionId` |

`ReplyFor<"readText">` in the generated TypeScript is the reply type of a request type, so
the P0-05b client can type `request<T>(r: Extract<Request, { type: T }>): Promise<ReplyFor<T>>`.

### Messages between tabs (T)

```ts
// On the BroadcastChannel robsidian-v<PROTOCOL_VERSION>-vault-<VaultId>.
type TabMessage =
  | { type: "hello", client: ClientId, protocolVersion: number }        // follower to leader
  | { type: "forward", client: ClientId, message: ClientMessage }       // follower to leader; never a hello
  | { type: "bye", client: ClientId }                                   // follower to leader
  | { type: "leader", epoch: Epoch, protocolVersion: number, coreVersion: string } // leader to all
  | { type: "deliver", to: ClientId, message: ServerMessage };          // leader to one follower

// On robsidian-control-<VaultId>. Its shape never changes.
type ControlMessage =
  | { type: "leader", protocolVersion: number, epoch: Epoch }
  | { type: "newer", protocolVersion: number };
```

## Flows

Names: the **UI** is a tab's page; its **worker** is that tab's dedicated worker, which
runs the glue (P0-05b) and, on the leader, `CoreWorker` with the dispatcher. P0-05b built
the part every tab needs: one page, one dedicated worker that is its own leader, the
handshake and the request flow (`apps/web/src/core/`). P1-01c added the vault lock taken
by `openVault`. P1-01d built the tab channel, the follower relay, the client locks and
leader change below; [What P1-01d built](#what-p1-01d-built) lists where it differs.

### Start and handshake

```
UI                          worker (leader of V)
 │── hello {v} ──────────────►│ CoreWorker: Dispatcher::hello
 │◄─────── ready {v, epoch, role: leader}
 │── request {1, openVault} ─►│
 │◄─────── reply {1, ok vaultInfo}
 │── request {2, subscribe} ─►│
 │◄─────── reply {2, ok subscribed 1}
 │◄─────── event {sub 1, ...}  (any time after the reply)
```

The UI sends nothing but `hello` before `ready` arrives. On B the host answers `hello`
the same way, with `role: leader`.

### Requests, replies, events

- A request gets one `reply` with its id. The client keeps its own table of pending ids.
- `entry*` and `folder*` events that a request causes synchronously are posted before
  its reply (core-api.md, delivery rule 4); `fileChanged`, `indexUpdated` and other
  background events may come later.
- `event` messages for a subscription come only after its `subscribed` reply and stop
  after the `unsubscribe` reply. `doc` messages for a session come only after its
  `docSnapshot` reply and stop after the `closeDoc` reply.

### The follower relay (T)

Every tab runs the same worker script. For vault V it asks for the Web Lock
`robsidian-vault-<VaultId>`; the holder is the leader. The others are followers and
wait in the lock's queue. Each worker makes a random `ClientId` at start and holds the
lock `robsidian-client-<ClientId>` for its lifetime.

A follower:

1. Opens the tab channel and the control channel, posts `TabMessage.hello { client,
   protocolVersion }`, and waits for `leader`. The leader answers every `hello` with
   `leader` (to all; it is idempotent) and starts waiting on the follower's client lock.
2. Answers its own UI's `hello` itself, from the last `leader`: `ready { epoch,
   coreVersion, role: follower }`. A UI `hello` that arrives before any `leader` waits.
3. Handles `local` requests itself, loading the Wasm core without a vault when the first
   one arrives (the dispatcher answers `parseMarkdown`; the registry requests are
   P1-01b's). They are never forwarded.
4. Forwards every other UI message as `forward { client, message }`. It keeps a table of
   its pending requests: id and class.
5. On `deliver { to, message }` with its own `to`, posts `message` to its UI (with a
   transfer list for bytes) and, for a `reply`, removes the id from its table. A
   `deliver` for another client is dropped.
6. On close (`pagehide`), posts `bye { client }`.

The leader:

- Runs `CoreWorker` and routes by client: messages from its own UI go in with its own
  `ClientId`; `forward` messages go in with theirs. Replies, events and `doc` messages
  for a follower go out as `deliver`.
- Drops a client's sessions, subscriptions and uploads on `bye`, or when that client's
  lock is granted to the leader (the tab died). Requests of that client still running
  finish; their replies are dropped.

`BroadcastChannel` has no transfer list, so bytes are copied on T, once per follower
(every follower receives every `deliver` and drops the ones not addressed to it). Export
moves a large file as `readFileRange` replies of a few MB, and small files as `readFiles` replies of at most 2 MB, which bounds each copy.

### Leader change

When the leader tab goes away, the next tab in the lock queue becomes the leader, starts a
core with a new epoch, and announces it on T (`leader`) and on the control channel.

Each follower worker, on a `leader` with a new epoch:

1. Answers each pending request of class `write` or `session` with
   `interrupted`/`leaderChanged` (retryable after refetching): the old leader may or may
   not have applied it, and session ids of the old epoch are gone.
2. Forwards each pending `read` again, unchanged (its id is still pending), once the UI
   has opened the vault on the new core (P1-01d).
3. Posts `epoch { epoch }` to its UI.

The new leader's own worker does the same for its UI's pending requests: it was a
follower until it got the lock.

A UI, on `epoch`:

1. Sends `hello` again; `ready` tells it its role now.
2. Sends `openVault` for the vault it shows (the new core has none open).
3. Subscribes again and reopens its document sessions. Reopening sends the editor's
   missing updates through the state-vector diff (core-api.md,
   [Document sessions](core-api.md#document-sessions)), which covers any `applyUpdate`
   that failed with `leaderChanged`.
4. Starts any interrupted upload again from the beginning.

Ordering on T makes this safe: a follower posts `epoch` to its UI before it delivers any
message of the new epoch, so every reply the UI sees after `epoch` belongs to the new core.

### A crash of the core

A panic traps the Wasm instance. `console_error_panic_hook` logs it, `CoreWorker` posts
`fatal` to every client it knows, and the leader tab starts a new worker. That worker
joins the lock queue like any other tab, so another tab may become leader first. Either
way the result is a new epoch, handled as above; requests pending at the crash are
answered by each tab's worker as in step 1 and 2.

## Ordering rules

1. **Per sender, in order.** `postMessage` between a page and its worker, and a
   `BroadcastChannel` from one sender, deliver in the order posted. The protocol relies
   on both and adds no sequence numbers.
2. **Requests start in arrival order; replies may overtake each other.** The client
   matches replies by id.
3. **Writes of one client are applied in arrival order.** A client may send
   `createFolder` and then a `writeFile` into it without waiting. Reads may overtake
   writes: a client that needs a write's effect waits for its reply.
4. **One session's updates are applied in order.** `applyUpdate`s of one session are
   applied in the order received, and its `doc` messages are posted in the order the core
   made them. Never dropped. An editor may send the next `applyUpdate` before the last is
   answered (P1-15a): the core gives a session's updates their turns in a strict FIFO, and
   applies the updates waiting together, merged, in one commit, answering each.
5. **One upload's chunks are appended in order.** `writeFileCommit` takes effect after
   every chunk sent before it.
6. **Events before the reply** for the synchronous `entry*`/`folder*` events of a request;
   in commit order per subscription; dropped only as `lagged`.
7. **Opening replies first.** `subscribed` comes before any `event` of that
   subscription; `docSnapshot` before any `doc` of that session.
8. **Epoch first.** A worker posts `epoch` before any message of the new epoch.

## Cancellation

`cancel { id }` asks the core to stop request `id` of the same client. It is best effort
(core-api.md, [Cancellation](core-api.md#cancellation)):

| When the cancel arrives | The request's one reply |
|---|---|
| Before the request started | `cancelled`/`cancelled` |
| During a read | `cancelled`/`cancelled` |
| During a write that has not committed | `cancelled`/`cancelled`; nothing changed |
| After a write committed | the normal `ok` reply |
| After the reply, or for an unknown id | none; the cancel is ignored |

A `cancel` is never answered itself, so a request never gets two replies. It is forwarded
on T like any client message; a `local` request is cancelled by the tab's own worker. In
the P0-05a skeleton every request is answered before the next message is read, so a
cancel always comes too late and is ignored.

## Error mapping

| Situation | Answer | Answered by |
|---|---|---|
| The message is not an object, or has no readable `type` | nothing; counted (`Dispatcher::dropped`) | the core |
| `hello` with another version, or a `hello` that does not parse | `reloadRequired` | the core, or the worker |
| A `request` (or an unknown envelope type) whose `id` is missing or not a number | nothing; counted | the core |
| A malformed `cancel` | nothing; counted (an answer would be a second reply) | the core |
| An unknown request type, or an unknown envelope type with an id | `unsupported`/`unknownRequest`, with the id | the core |
| A known request type whose body does not parse | `invalid`/`badMessage`, with the id; the serde text in `detail` | the core |
| A request not in the editor-host subset, on B | `unsupported`/`unknownRequest` | the bridge (P2-01) |
| A request that needs an open vault, with none open | `closed`/`vaultClosed` | the core |
| `openVault` for a vault other than the open one | `invalid`/`vaultMismatch` | the core |
| A request whose row is not done yet | `unsupported`/`capability` | the core |
| A session, subscription or upload id unknown in this epoch | `notFound`/`session`, `subscription` or `upload` | the core |
| A stale lineage on `applyUpdate` | `conflict`/`lineageChanged`, then a `reset` | the core |
| A `write` or `session` request pending when the leader changed | `interrupted`/`leaderChanged` (retryable) | the tab's worker |
| A cancelled request | `cancelled`/`cancelled` | the core |
| Any `Error` from the vault | `CoreError::from(error)` (core-api.md, [Errors](core-api.md#errors)) | the core |
| A panic | `fatal`, then a new epoch | `CoreWorker` |

The serde text of a parse error may quote the message, so it goes only into `detail`,
which is not safe in an error report. `message` is the fixed `Display` text.

## Boundary B: the editor-host subset

On desktop and mobile the editor web view talks to the native host with the same
messages, as JSON:

| Direction | On B |
|---|---|
| Editor to host | `hello`, `request` with a type marked B above, `cancel` |
| Host to editor | `ready` (always `role: leader`), `epoch`, `reply`, `doc`, `fatal` |

No vault events, no writes other than `applyUpdate`, and no `local` requests travel on B.
The editor reaches the vault list and settings through the native UI, not through the web
view. `ResolveLinks` and `SuggestLinks` (P1-06c) are on B: they are what the editor asks while it draws links and offers the list after `[[`. The index queries of P1-04b are not on B (the panels that use them are in the web UI). `ReadBytes`, which the editor uses for image embeds, is not on B yet; the native bridges serve images through the attachment URL scheme (A-04).

`Request::on_editor_host` (and `editorHost` in `REQUESTS`) is the list the bridge checks.
Bytes on B are base64 strings, written by the bridge codec, not by a `serde` impl on the
byte fields (core-api.md, [Boundary B](core-api.md#boundary-b-the-editor-host)).

A host restart is a new epoch on B: the host posts `epoch`, and the editor does what a
web UI does.

## Serialization

| Where | How |
|---|---|
| W, T | `serde-wasm-bindgen` 0.6.5 with `SERIALIZER` in `core-wasm/src/codec.rs`: `serialize_missing_as_null(true)`, `serialize_maps_as_objects(true)`; bytes stay `Uint8Array`; `u64`/`i64` are numbers and fail to serialize above 2^53 |
| B | `serde_json` through the bridge codec (P2-01), bytes as base64 |
| U | UniFFI (A-02); the protocol enums do not cross U, the `FfiVault` methods do |

Facts the tests pin, and what follows from them:

- A `Uint8Array` inside an internally tagged enum survives serde's buffering of tagged
  content: `serde-wasm-bindgen`'s `deserialize_any` reads it as a byte buffer, and the
  byte fields use `serde_bytes`. Tested at four nested tagged levels (`deliver` → `reply`
  → `ok` → `bytes`), after a structured clone. This answers the question core-api.md
  left for this row.
- JS has one number type. A whole number read back through `deserialize_any` (which every
  tagged enum uses) is an integer; so a `PropertyValue` float with no fraction, such as
  `2.0`, comes back as an integer. Only the core writes `NoteMetadata`, so this matters
  only to a test that reads one back.
- A note's frontmatter `properties` and a nested `PropertyValue` map are objects in JS,
  in source order. They are the only maps that cross (see
  [Open questions](#open-questions)).

## TypeScript

`cargo test -p robsidian-core --features ts` runs `crates/core/tests/ts_export.rs`,
which:

- exports every boundary type with `ts-rs` 12.0.1 and checks the set against
  [core-api-types.txt](core-api-types.txt);
- builds `apps/web/src/core/protocol.gen.ts`: `PROTOCOL_VERSION`, every type's
  declaration with its doc comment, the `REQUESTS` table from `Request::CATALOGUE`
  (`satisfies Record<Request["type"], RequestSpec>`, so `tsc` fails on a missing request),
  and `ReplyFor<T>`;
- fails when the file on disk differs, and rewrites it when `ROBSIDIAN_UPDATE_TS=1` is
  set:

```
ROBSIDIAN_UPDATE_TS=1 cargo test -p robsidian-core --features ts --test ts_export
```

- checks that `Request::CATALOGUE` lists every `Request` variant in order and that the
  reply types it names are exactly the `Reply` variants.

The web app imports from `src/core/protocol.gen.ts`; nothing in it is written by hand.

## Tests

| Test | Command | Covers |
|---|---|---|
| JSON round trip | `cargo test -p robsidian-core` | every variant of `ClientMessage`, `ServerMessage` (with every `Reply`, `Event`, both `DocEvent`s and an error), `TabMessage`, `ControlMessage`, through `serde_json` text and values; the catalogue; the shapes; two-stage parsing; the dispatcher |
| TypeScript | `cargo test -p robsidian-core --features ts` | the type list, the generated file is current, the catalogue matches the enums |
| Wasm round trip | `cargo test -p robsidian-core-wasm --target wasm32-unknown-unknown` | every message variant through `serde-wasm-bindgen` and `structuredClone` (the algorithm `postMessage` and `BroadcastChannel` use) and back, in Node with `wasm-bindgen-test-runner` 0.2.130; `Uint8Array` in tagged enums; `null` for `None`; a message built in JavaScript through two-stage parsing; numbers above 2^53 |

`.cargo/config.toml` sets `wasm-bindgen-test-runner` as the runner for
`wasm32-unknown-unknown`, so CI needs `wasm-bindgen-cli` at the pinned `wasm-bindgen`
version. P0-05b tests `CoreWorker` itself in Node (`crates/core-wasm/tests/worker.rs`), the worker
host and the client with mocks (vitest), and the real Worker in Chromium
(`apps/web/e2e/paste-note.mjs`). A test through `BroadcastChannel` between tabs belongs to
the row that builds the lock and the relay.

## Changes to core-api.md

Applied in the same pull request.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | No `hello` on W; the worker sends `ready` unprompted | `ClientMessage::Hello { protocolVersion }`, answered by `ready` or `reloadRequired`; sent again after `epoch` | B needs a handshake (the web view may load after the host), the version is checked on every boundary, and after an epoch the UI learns its new role |
| 2 | `TabMessage::Leader { epoch, protocolVersion }` | Adds `coreVersion` | A follower answers its UI's `hello` itself and needs it for `ready` |
| 3 | "The Wasm module is loaded only by the leader's worker" | A follower loads it too, without a vault, for `local` requests (`parseMarkdown`; the registry, if P1-01b answers it in Wasm) | A tab with no vault, or a follower, must parse a pasted note without a leader |
| 4 | On a new epoch, `Subscribe` is resent as it is | `subscribe` is class `session`: failed with `leaderChanged`, and the UI subscribes again as part of handling `epoch`, after `openVault` | A resent `subscribe` would make a second subscription next to the one the UI makes; the new core also has no vault open until `openVault` |
| 5 | The request list of the sketch | Adds `listVaults`, `createVault`, `deleteVault` (reserved there), `listFiles`, `readFileRange`, `writeFileBegin`/`Chunk`/`Commit`/`Abort` and `modified` on `writeFile` (from storage.md); replies `vaultList`, `vaultSummary`, `fileList`, `upload`; types `UploadId`, `VaultSummary`, `FileList`, `ListedFile`, `EntryKind`; code `notFound`/`upload` | storage.md asked P0-05a to add them |
| 6 | `Vault::write_file(path, bytes, overwrite)` | Adds `modified: Option<Timestamp>` | `writeFile` carries it |
| 7 | The Markdown metadata table: `TextRange` in UTF-16, `Property`, `TaskItem`, a tagged `PropertyValue` | The types P0-04 built: `Span { start, end, line }` in UTF-16 units on the wire (the parser counts UTF-8 bytes), `Frontmatter` with ordered `properties`, an untagged `PropertyValue`, `Task`, `LinkTarget`, `PropertyLink`, `Fold`; `NoteMetadata` fields now camelCase on the wire | P0-04 merged with this shape; this row only exports it. The UTF-16 rule was settled by P0-05b, below |
| 8 | Generated TypeScript in `target/` | `apps/web/src/core/protocol.gen.ts`, checked for staleness | This row picks the path |
| 9 | Each request "maps to one `Vault` method" | Also: a class and a reply type per request, in `Request::CATALOGUE` | The relay and the epoch rules need them; the TypeScript gets them as `REQUESTS` |
| 10 | `Reply::NoteMetadata { value: NoteMetadata }` | `value: Box<NoteMetadata>` in Rust | It is far larger than every other reply; the wire shape is unchanged |

## What P1-01c wired

| Piece | Where |
|---|---|
| The vault side of the dispatcher | `crates/core/src/protocol/serve.rs`; `Dispatcher::with_host(epoch, host)` |
| What the dispatcher asks of its facade | `protocol::Host` (`crates/core/src/protocol/host.rs`): the registry rows, the vault lock, the storage, and posting events |
| The web host | `crates/core-wasm/src/host.rs` (`JsHost`) over the glue object of `apps/web/src/core/vaultHost.ts`; `WebEnv` in `crates/core-wasm/src/env.rs` |
| The page side | `apps/web/src/vault/`: the vault session and the picker; notes open through P1-05a's `coreDocumentSource` |

Decisions:

1. **The registry and the lock are TypeScript; the steps are Rust.** IndexedDB and Web
   Locks are browser APIs the worker glue calls directly (`vaultHost.ts`), so `core-wasm`
   needs no `web-sys` features for them. The dispatcher runs the sequence of storage.md
   through `Host` and is tested natively on a host that keeps everything in memory
   (`protocol/vault_tests.rs`).
2. **`openVault` takes the lock, then the storage.** It asks for
   `robsidian-vault-<VaultId>` and waits up to `OPEN_LOCK_WAIT_MS` (2 s), long enough
   for a reloaded tab's old worker to let go; then `SqliteVault::open_browser`, then
   `Vault::open`, then writes `lastOpenedAt`. A lock another tab keeps is
   `busy`/`vaultInUse`, and the UI shows "open in another tab".
3. **`closeVault` and a client gone.** The last client leaving closes the vault (it
   flushes), pauses the pool and releases the lock.
4. **`createVault` does not leave the vault open.** It takes the lock first (so a
   concurrent listing cannot mistake the `creating` row for a crash's leftover), writes
   the row, makes the database, releases, and marks the row `ready`. The UI then sends
   `openVault`. storage.md said the creating tab stays leader; the result is the same.
5. **`listVaults` finishes leftovers.** A `creating` or `deleting` row whose lock is free
   is deleted, storage and row.
6. **Events before the reply.** Each subscription has a task that posts its events as
   they come, and after every request the dispatcher drains every subscription's queue
   before it returns the reply, so the `entry*`/`folder*` events a request caused are
   posted first (delivery rule 4).
7. **`metadata`** reads the note's current text and parses it, as `parseMarkdown` does,
   UTF-16 ranges included. A `Vault::metadata` backed by the index can replace it.
8. **Notes are Yjs documents in the core.** With a vault open, the page's document source
   factory opens vault notes with P1-05a's `coreDocumentSource` (`openDoc`, `applyUpdate`,
   `closeDoc`), the id found with `idForPath`; single-file tabs keep their own source.
   The vault session keeps the open note sessions and closes them, sending what they hold,
   before `closeVault`. On the dispatcher, `openVault` makes the open vault the one the
   document requests reach, and `closeVault` or a client gone ends that client's sessions.

Gaps, left to later rows:

- **No follower.** A second tab on the same vault is told the vault is open elsewhere
  (`busy`/`vaultInUse`) and offers "Try again"; it does not forward to the leader over
  `BroadcastChannel`. The tab channel, the control channel, the client locks and leader
  change are not built. Built by P1-01d: see [What P1-01d built](#what-p1-01d-built).
- **Unsent edits at a reload.** A note's edits are durable once `applyUpdate` is answered
  (the core keeps each update in its state store, and `data-doc-sync="synced"` on the
  editor shows it). Keystrokes still in flight when the tab is reloaded or closed are
  lost, since a worker cannot finish work during `pagehide`. P1-15a made that window as
  small as it can be: see [What P1-15a changed](#what-p1-15a-changed).
- **UI state is not keyed by vault.** Layout and bookmarks stay in `localStorage` as
  before; tabs of notes the opened vault does not have are closed when it opens.
- **No memory-vault fallback** when OPFS sync access handles are missing: opening fails
  and the picker shows the error. `?vault=sample` shows the in-memory sample vault the
  app had before, which the older end-to-end tests use. P1-15a kept it so, on purpose,
  and made the message plain (below).

## What P1-15a changed

| Piece | Was | Now |
|---|---|---|
| The editor (`apps/web/src/editor/yjs/coreSource.ts`) | One `applyUpdate` at a time; edits made meanwhile waited in the page, merged | Each task's edits are sent in that task, without waiting for the reply before. The reply comes back as a message task, which Chromium runs after pending input, so while typing fast the old queue held up to 100 ms of edits in the page, where a killed tab loses them |
| `DocSession::apply_update` | One at a time behind an `async_lock::Mutex` | A strict FIFO of turns (`async_lock` has no starvation guard on Wasm, so a woken waiter could lose to a newer one), and a group commit: the caller that gets the turn applies every update waiting, merged, and answers each. A malformed update fails alone; updates of another lineage are their own group |
| `WebEnv::yield_now` | `setTimeout(0)` | A message on one `MessageChannel` in the worker. Browsers clamp nested timers to 4 ms, and with requests overlapping every yield of the core paid it |
| The picker without sync access handles | "The vault did not open" and the bare error text | "Vaults cannot be stored in this browser", what to do, and the sample vault as an explicit choice labelled "nothing is saved"; no automatic memory vault |

No `pagehide` or `visibilitychange` flush was added: nothing waits in the page any more,
and a worker is terminated with its document, so a message posted during `pagehide` may
never be read. The loss window measured, and the kill test, are in
[storage.md](storage.md#crash-safety-in-the-browser).

A second tab on the same vault was still told the vault is open elsewhere. P1-01d made it a
follower.

## What P1-04b wired

The index queries ([index.md](index.md#queries)): ten `read` requests, so a leader change
resends them as they are. They wait for the vault's first index build, so one sent while
the vault is `scanning` is answered after `Ready` (a client that wants to show something
at once subscribes and refetches on `indexUpdated`).

| Piece | Where |
|---|---|
| Requests and replies | `crates/core/src/api/protocol.rs`; arms in `crates/core/src/protocol/serve.rs` |
| Records | `crates/core/src/api/query.rs`, exported with the other types (`core-api-types.txt`) |
| Typed client methods | `CoreClient.backlinks`, `.outgoingLinks`, `.unresolvedLinks`, `.unlinkedMentions`, `.tags`, `.filesWithTag`, `.aliases`, `.outline`, `.tasks`, `.search`, `.query` (P5-01c), `.graph` (P5-06), `.kanbanBoard`, `.kanbanEdit` (P5-04b), `.proposeEdit`, `.proposal`, `.proposals`, `.acceptEdit`, `.rejectEdit` (P3-09) in `apps/web/src/core/client.ts`; each returns the reply's `value` |
| Tests | `index_queries_are_served_through_the_dispatcher` in `protocol/vault_tests.rs`; the samples cover every request and reply; `client.test.ts` |

Errors: `notFound`/`file` for an id the vault does not hold, `closed` after `closeVault`;
a query that finds nothing is an empty list. Adding the requests did not raise
`PROTOCOL_VERSION`.

## What P1-01d built

A second tab on an open vault follows the tab that leads it, and takes over when that tab
goes. The relay is TypeScript, in the worker glue. The core did not change, except for two
small things in `CoreWorker`.

| Piece | Where |
|---|---|
| The relay: roles, the tab and control channels, the client locks, the Epochs rule | `apps/web/src/core/host.ts`, tested with fake locks and channels in `host.test.ts` |
| `CoreWorker::core_version`, for the `leader` announcement; the panic hook posts `fatal` from every core in the worker | `crates/core-wasm/src/worker.rs` |
| The page: open the vault again after `epoch` | `apps/web/src/vault/session.ts`; `NoteSession` drops its session when an edit fails with `leaderChanged` (`editor/yjs/coreSource.ts`) |
| The check | `apps/web/e2e/two-tabs.mjs`, in `pnpm e2e` |

How it works:

1. **One core per vault, and a home core.** A worker has a home core for `local` requests
   and for everything while its UI has no vault open. It makes one more core for each vault
   it leads. The roles are chosen when the UI sends `openVault`, not at start.
2. **Lead or follow.** On `openVault` the relay asks for `robsidian-vault-<VaultId>` with
   `ifAvailable`. With the lock it leads: a new core, the tab channel, the control
   channel, and a `leader` announcement on both. Without it, it follows: `hello` on the tab
   channel, and a request for the lock that waits in the queue. The core's own
   `lockVault` for that vault then succeeds at once, since the relay holds the lock. This
   replaces the 2 s wait of P1-01c.
3. **A lock holder that never answers.** A reloaded tab's old worker, or a short registry
   step, may hold the lock with no leader behind it. The follower keeps the UI's messages
   until the first `leader`. If the lock comes to it first, it sends them to its own new
   core, and the UI sees no `epoch`, since nothing was served before.
4. **Leading for others.** A leader whose UI closes the vault keeps the core while
   followers use it. The vault closes when its last client leaves, and the lock goes with
   it. Only then does the next tab in the queue lead.
5. **The last reply first.** When the core closes the vault, the relay delivers the reply
   that closed it, and only one task later closes the channels and releases the lock. So a
   follower has its reply before it can become leader.
6. **Closing.** Once the relay's last client has left, it drops new `forward` messages
   until the lock is gone. A follower whose `openVault` was dropped gets
   `interrupted`/`leaderChanged` at the next epoch, and the page tries again.
7. **The Epochs rule, with a hold.** On a new epoch the relay fails pending `write` and
   `session` requests with `interrupted`/`leaderChanged` and posts `epoch`. It holds the
   pending reads, and every later vault request, until the UI's next `openVault` is
   answered: the new core has no vault open before that. A `closeVault` pending at the
   change is answered `unit`, since the core that held the client is gone.
8. **The page after `epoch`.** The vault session sends `openVault` and `subscribe` again
   and reloads the tree, since events may have been lost. An `openVault` that fails with
   `leaderChanged` is tried again, up to five times. Note editors reopen their own sessions
   and send what the core lacks by state vector.
9. **Gone tabs.** A follower posts `bye` when its UI closes the vault. A tab that closes
   is found only by its client lock: a worker never sees `pagehide`.
10. **Version skew.** A follower posts `newer` with its own version on the control channel
    when it joins. A leader of an older version posts `reloadRequired` to its UI. One of
    the same version ignores it. One of a newer version announces itself again, and the
    older follower posts `reloadRequired` to its UI.
11. **No `epoch` on a vault switch.** Opening or closing a vault does not post `epoch`, so
    a follower's UI reports the home core's `ready` (role `leader`) until the first leader
    change. Nothing in the page reads the role yet.

Measured by `e2e/two-tabs.mjs` in Chromium on a one-note vault: from closing the leader
tab, the lock reached the follower after 14 to 30 ms and the first reply after the open
came 23 to 35 ms plus the open (the open took 110 to 187 ms). The budget is 250 ms plus the
open ([storage.md](storage.md#budgets)).

Not done here: Firefox and Safari; the editor shows no sign that it is a follower; requests
that need no vault still load the Wasm core in every tab (open question 3).

## Open questions

1. **Text ranges. Settled by P0-05b: UTF-16 code units cross.** `parse_note` counts UTF-8
   bytes (a Rust slice needs them, and the fixture snapshots pin them). `Dispatcher`
   converts when it builds the `noteMetadata` reply: `NoteMetadata::to_utf16(source)`
   rewrites every `Span` in place, once, and `line` is unchanged. A note with only ASCII
   text is not touched. The `metadata` request does the same when `Vault::metadata`
   lands. The editor can slice the text it holds with a range straight from the reply.
   Tested natively (`markdown/tests.rs`, `protocol/tests.rs`), in Wasm
   (`core-wasm/tests/worker.rs`) and in the browser (`apps/web/e2e/paste-note.mjs`).
2. **Maps that cross.** core-api.md says no map crosses; frontmatter `properties` and the
   map form of `PropertyValue` do, as JS objects in source order. They work on W, T and B
   (JSON objects). UniFFI (A-02) needs them as lists of key and value; A-02 decides
   whether `api` changes the shape or `core-ffi` converts.
3. **Wasm in followers.** Loading the core in a follower for `local` requests costs the
   module's memory in that tab. P0-05b built only the leader path (one UI, one core, no
   locks or tab channel yet), so it has not measured it; if it is too much, the follower can
   forward `parseMarkdown` to the leader instead, with no change to the messages.
4. **Copies on T.** Every follower receives every `deliver`. If many tabs and large reads
   make that costly, a later row can add a per-client channel; it would raise
   `PROTOCOL_VERSION`.
