# The agent loop

Row: P3-07 ([#65](https://github.com/radumarias/robsidian/issues/65)). Status: built. P3-07b
([#297](https://github.com/radumarias/robsidian/issues/297)) moved the web log into the vault's own
pool.

The core runs the agent: a Rig agent with the twelve tools of
[agent-tools.md](agent-tools.md), driven by rig-durable over a run log, so that a run cut
off by a crash, a killed tab or a reload goes on from its log and no tool runs twice. It
runs on a scripted model here; the on-device backends of P3-02 and P3-03 plug in later
through P3-01's adapter. The worker protocol, the run events and the chat panel are
P3-10's.

It is written against rig-durable's `docs/design.md` (the promises, idempotency keys,
leases, the OPFS backend) and `docs/later.md` (forks and log compaction, D-14), at the
commit the core pins.

## Decisions in one list

1. The loop is `robsidian_core::agent::AgentLoop<S: rig_durable::Storage>`, feature
   `agent`. It holds a `rig_durable::DurableAgent` built from a Rig agent with the twelve
   tools. Nothing here opens a connection.
2. The model is any `rig_core::DynModel<Completion>`. That is the seam for P3-01: a backend
   is a Rig `Model<Wire, Transport>` whose transport answers in the process (P0-S2).
3. Each tool of `agent::TOOLS` becomes a Rig `DynamicTool` with the tool's name,
   description and JSON schema. Its handler reads rig-durable's `IdempotencyKey` from the
   tool context, passes it as the `ToolCallKey`, and calls the tool.
4. Reads are annotated `read_only`; keyed proposals `idempotent`. Both are `Safe` for
   rig-durable: a call cut off between its intent and its outcome runs again with the same
   key after a crash. A read has no effect to repeat, and a keyed proposal returns the
   first call's proposal. No tool is `Unsafe`, so the model is never told "the call may or
   may not have taken effect".
5. The log is rig-durable's own SQLite backend: natively the file `agent.sqlite3` in the
   directory of the vault's private state, on the web the file `agent.sqlite3` of its own
   in the vault's OPFS pool `rbs-<VaultId>`, beside `vault.sqlite3`. It holds prompts, note
   text and tool results in plain text. It stays on the device: not in the vault folder,
   not synced, not exported.
6. Every run has the lease owner `robsidian-agent` and takes its own lease back at once
   after a crash. That is safe only because one process holds the vault (natively its
   lock, on the web the leader's Web Lock, which is also what holds the pool the log is
   in) and the log is opened only while it does.
7. rig-durable's clock is the vault's `Env`. Tests drive it with `ManualEnv`.
8. Writes stay proposals. The loop adds no write path: it calls the tools, and the tools
   only read or propose (agent-tools.md, decision 1).

## The Rust API

```rust
// robsidian_core::agent, feature `agent`.

pub const DEFAULT_MAX_TURNS: usize = 16;
pub const LEASE_OWNER: &str = "robsidian-agent";
pub const DEFAULT_PREAMBLE: &str = "...";

#[non_exhaustive]
pub struct AgentSettings { pub preamble: String, pub max_turns: usize }  // Default, with_*

pub struct AgentLoop<S> { /* DurableAgent<S> */ }
impl<S: Storage> AgentLoop<S> {
    pub fn new(vault: &Vault, model: impl Into<DynModel<Completion>>, log: S,
               settings: AgentSettings) -> Result<Self, BuildError>;
    pub async fn start(&self, run: RunId, prompt: impl Into<Message>, history: Vec<Message>)
        -> Result<PromptResponse, RunError>;
    pub async fn resume(&self, run: RunId) -> Result<PromptResponse, RunError>;
    pub async fn open_runs(&self) -> Result<Vec<RunId>, RunError>;
    pub fn durable(&self) -> &DurableAgent<S>;   // streaming, suspend, abandon, fork, delete
}

// robsidian_core::agent::log
pub const LOG_FILE: &str = "agent.sqlite3";
pub fn open_file(dir: &Path) -> Result<SqliteStorage, StorageError>;               // native
pub fn open_browser(vault: &SqliteVault) -> Result<OpfsStorage, StorageError>;     // web
```

`agent::run::dispatch(scope, tool, key, args)` calls one tool by its wire name with JSON
arguments, as Rig's handler does. Feature `test-util` adds `AgentLoop::with_probe` (told
of each tool call as it starts), `agent::kill` (the kill hook) and `agent::script` (the
scripted model and runs).

A retried `start` with the same id and input finds the run, as rig-durable's `start`
does. At start-up the host calls `open_runs` and resumes each. Which runs a chat keeps,
when finished runs are deleted, and the events the UI sees are P3-10's.

## The model seam: what P3-01 should know

- **A backend is a Rig model.** `AgentLoop::new` takes `impl Into<DynModel<Completion>>`.
  A backend is `rig_core::driver::Model<Wire, Transport>`: a wire that encodes the request
  (P0-S2 used the OpenAI chat-completions wire for WebLLM) and a `Transport<Wire>` that
  answers it in the process. The scripted model is built that way
  (`agent::script`), as P0-S2's WebLLM model was. Its URL is a placeholder that is never
  contacted. No backend may open a connection (every model runs on the device).
- **The model's label is in the log.** rig-durable records the model's label (the wire's
  provider and the model id) in `RunStarted` and refuses to resume a run with another
  (`RunError::ModelChanged`). A backend must give the same label in every process for
  the same weights, and a new label when the weights change. A run started on a model
  that is gone resumes with an error, which P3-10 shows.
- **Unary or streamed, consistently.** A streamed run and a unary run log different
  events. The scripted model answers unary requests only and refuses a stream.
- **Each turn's whole request is logged**, with the history and the twelve tools'
  schemas. See [Numbers](#numbers) for what that costs.
- **`Send` natively, not on Wasm.** Rig's `WasmCompatSend` bounds match the core's
  `MaybeSend`; a web backend may hold `JsValue`s.

## The tools as Rig sees them

| Tool kind (`ReplayClass`) | Annotations | rig-durable's class | After a crash cut it off |
|---|---|---|---|
| Read (`vault_search`, `vault_read`, `vault_query`, `tasks_list`, `board_read`) | `read_only`, not destructive, closed world | `Safe` | Runs again with the same key |
| Keyed proposal (`vault_propose_edit`, `vault_tag`, `vault_link`, `vault_create_note`, `vault_move_note`, `task_set_status`, `board_move_card`) | `idempotent`, not destructive, closed world | `Safe` | Runs again with the same key, which returns the first proposal |

A tool's `ToolError` reaches the model as a failed tool result with its plain text, so the
model can try again. Its code is set (`NotFound` for a missing note or folder,
`PermissionDenied` for out of reach, a read-only vault or too many proposals, `InvalidArgs`
for arguments that do not fit, `Other` for the rest), and it is never retryable: the
model decides. A call without a key is refused; rig-durable always gives one.

## The log

| | Native | Web |
|---|---|---|
| Backend | `rig_durable::SqliteStorage` | `rig_durable::OpfsStorage::from_connection` |
| Where | `<state dir>/agent.sqlite3`, beside the vault's private state | `agent.sqlite3` in the vault's own sahpool `rbs-<VaultId>` (OPFS `robsidian/<VaultId>/`), a database of its own beside `vault.sqlite3` |
| Durability | WAL, `synchronous = FULL` | rollback journal (`delete`), `synchronous = FULL`, each commit flushed through the access handle |
| Opened by | the host that holds the vault | the vault's leader worker, right after the vault |

On the web the log is a second connection on the vault's own VFS, in a file of its own:
`SqliteVault::open_browser` installs the pool, and `agent::log::open_browser(&SqliteVault)`
opens `/agent.sqlite3` on it and hands the connection to rig-durable's
`OpfsStorage::from_connection` (rig-durable's D-17). It is not the vault's database:
rig-durable creates its own tables and keeps its schema version in `PRAGMA user_version`,
and refuses a database that has tables of its own and no such version, so the log shares
the pool and not the file.

- **The vault's lock is the log's lock.** The pool is installed only by the worker that
  holds the vault's Web Lock, so a second tab of the same vault is refused (`busy`) by the
  vault's open and never gets as far as the log. Nothing in the log's open can retry or
  race: after a reload the old worker's handles outlive it for a moment, and it is
  `SqliteVault::open_browser` that waits them out (the host retries `busy`); the log opens
  right after it, on handles already held. The five-second retry of `open_browser` and
  rig-durable's pool for the origin (`rig-durable`) are gone.
- **Two vaults, two tabs, two agents.** Each vault has its own pool, and so its own log, so
  workers on different vaults run agents side by side. That was P3-07's limit: one pool
  for the whole origin, one tab at a time.
- **Pool slots: 6 before, 8 now.** A pool slot is one OPFS file the pool keeps open. The
  vault needs two (its database and its journal), the log three (its database, its journal
  during each write, one spare for a statement journal: rig-durable's ask of a host's
  pool), and three are headroom. `POOL_CAPACITY` in `storage/sqlite/browser.rs` is 8. A
  pool that exists grows to it at its next open, so vaults made before this row need no
  migration. A vault whose agent never runs pays three empty slots.
- **One connection to the file.** The pool VFS does not coordinate two connections to one
  file. The host keeps one log per vault in a worker (rig-durable returns clones of one
  storage), and drops it, and everything holding a clone, before `SqliteVault::close`
  pauses the pool.
- **An older log is not carried over.** P3-07 kept `agent-<VaultId>.sqlite3` in rig-durable's
  `rig-durable` pool. No host opened an agent log before this row, so there is nothing to
  migrate.

## "No tool runs twice"

rig-durable's promise, with agent-tools.md's decision 9, is what the row checks:

- A call whose outcome is in the log never runs again. A resume replays it from the log.
- The one call that a crash cut off between its intent and its outcome runs again, with
  the same key. Every tool is `Safe`, so that makes no second effect: a read changes
  nothing, and a keyed proposal returns the proposal its key already made.
- Each proposal is made once.

## The kill test

**Natively** (`crates/core/src/vault/tests/agent_loop.rs`). `agent::kill::KillSwitch`
wraps the log and counts its appends. Every append is a commit point of the run, so
killing at each one, just before it commits and just after, cuts the run at every step:
during a model call or a tool call, after an intent and before its effect, after an effect
and before its outcome, and between steps. For each scripted run (a search, an edit, and
the longest: 15 turns, 15 tool calls of all twelve tools, two of them in one turn), the
run is first run unbroken as the reference. Then, for every append of the reference and
both sides of its commit, a new device starts the run with the log killed there: the run's
future is dropped and the device restarted on the same files, state and log. The run is
resumed, or started again when the kill came before its first event or after its last.
Checks:

- The answer equals the reference's. The scripted model's answer ends with a digest of
  every tool result it saw, so this checks that every tool told the model the same thing.
- Every tool call ran once, except the call cut off between intent and outcome, which ran
  once more under the same key. No call whose outcome was logged ran after the kill.
- The proposals are the reference's, each once. No note changed.
- No call was answered "interrupted".

The longest run has 62 appends, so 124 kill points; with the other two (8 and 12 appends),
164 in all. Without the `idempotent` annotation on the keyed tools the test fails: a
cut-off proposal is answered "interrupted" and the answer's digest changes.

**In the browser** (`scripts/agent-browser/run.mjs`, with
`crates/core/examples/agent_browser.rs`). The same loop in a dedicated worker, its vault
and log in OPFS, the log in the vault's own pool. For every append of the longest run and both sides of its commit, a new
vault is made and the run started in a worker; at the kill the script reloads the page or
terminates the worker (alternately, so each side of a commit gets both). A new worker opens
the vault again, retrying while the old handles are released, opens the log on the vault's
pool, and resumes the run. The script makes the same checks as the native test, with one difference: each kill
point has its own new vault, so a note's modification time, which `vault_read`'s metadata
view shows, differs from the reference's. The script compares the tool results themselves
with that time masked, and the answer without its digest.

```sh
node scripts/agent-browser/run.mjs        # the longest run, every kill point (124)
node scripts/agent-browser/run.mjs --skip-build --two-tabs
                                          # two vaults in two tabs, agents at once
node scripts/agent-browser/run.mjs --skip-build --two-tabs --mutation old-pool
                                          # the same with P3-07's pool: must fail
node scripts/agent-browser/run.mjs --skip-build --rounds 3 --points turns --settle 1.5
                                          # the times: a kill after each turn, three runs
```

**Two tabs** (`--two-tabs`, row P3-07b). Two vaults in two tabs of one origin run the agent
at the same time: each tab's worker opens its own vault and the log in its pool and starts
the run, killed part-way and left parked, so both agents are inside a run with their logs
open at once. A third tab then tries to open each vault and is refused (`busy`): the
vault's lock keeps a second tab of one vault out of its log. Both workers are killed (one
by a reload, one by `terminate`, swapped between pairs), and a new worker in each tab
resumes its run at the same time, with the sweep's checks. Three pairs of kill points. With
`--mutation old-pool`, the example opens each log in rig-durable's pool for the origin as
P3-07 did, and all three pairs fail: the second tab's open is refused with
`NoModificationAllowedError`.

## Numbers

rig-durable's D-14 asked for two numbers from the longest scripted run (its
`docs/later.md`, section 4): the time from a resume to its first live step, on wasm32 with
OPFS, and the log's bytes, forks counted, against the turn count.

### The log's bytes

Measured in the browser on the reference run; the bytes do not depend on the machine and
are the same in every run. A log's bytes here are the bytes of each event's JSON body and
kind, what rig-durable stores per event besides a few fixed-size columns.

| Turns | Run log, bytes | Growth in the turn, bytes | A fork before the turn, bytes |
|---:|---:|---:|---:|
| 1 | 15,571 | 15,571 | 1,241 |
| 2 | 30,770 | 15,199 | 15,672 |
| 3 | 46,675 | 15,905 | 30,871 |
| 4 | 63,489 | 16,814 | 46,776 |
| 5 | 81,131 | 17,642 | 63,590 |
| 6 | 99,694 | 18,563 | 81,232 |
| 7 | 119,035 | 19,341 | 99,795 |
| 8 | 139,724 | 20,689 | 119,136 |
| 9 | 161,147 | 21,423 | 139,825 |
| 10 | 183,455 | 22,308 | 161,249 |
| 11 | 206,873 | 23,418 | 183,557 |
| 12 | 231,038 | 24,165 | 206,975 |
| 13 | 256,297 | 25,259 | 231,140 |
| 14 | 283,642 | 27,345 | 256,399 |
| 15 | 333,487 | 49,845 | 283,744 |

- **The run:** 62 events, 333,487 bytes for 15 turns and 15 tool calls.
- **Forks counted:** a fork before turn `n` copies the run's log through turn `n - 1`, plus a
  new `RunStarted` and a `RunSuspended` (about 100 bytes more than the prefix). "Answer
  again", the fork before the last turn resumed to its end, is 333,658 bytes: a second copy
  of the whole run. The run and one answer again keep 667,145 bytes; the run with a fork
  before every one of its turns keeps 2,254,689 bytes.
- **What the bytes are.** The 15 `ModelCallStarted` events hold 278,292 bytes (83%): each
  holds the whole request. The first is 12,421 bytes, nearly all of it the preamble and the
  twelve tools' names, descriptions and schemas (the schemas alone are 6.6 KB); each later
  one is about 900 bytes bigger, by the history. So the log grows by about 12 KB of tool
  definitions per turn (linear), plus the history repeated in every request (quadratic):
  `ModelCallStarted` of turn `n` is about `12.4 + 0.9 (n - 1)` KB. `RunFinished` holds the
  final history again (22,995 bytes). Tool results are small here (498 bytes at most);
  note text read by a tool would add to every later request.
- **Against D-14's threshold.** One run with its forks stays well under a few megabytes at
  15 turns. Growth is faster than linear, as section 17 said, but the quadratic part is
  small at this length: by the formula above a run of 30 turns is about 0.9 MB and one of
  50 turns about 2 MB, before forks. A small context window caps the history part.

### Resume to the first live step

Measured with `node scripts/agent-browser/run.mjs --rounds 3 --points turns --settle 1.5`:
the release build of the core in a dedicated worker of headless Chromium, the vault and
the log in OPFS, on a 4-CPU Linux container. Each point kills the run right after the last
commit of a turn, by terminating the worker in the first and third runs and by reloading
the page in the second, and a new worker resumes it. The time runs from the `resume` call
to the commit of the first append after `RunResumed`: the lease taken back, the log loaded,
`RunResumed` committed, the log decoded and replayed, and the first live step's intent
durable. The one-minute load was 0.65 to 1.49 before each point, and 1.48 after the last.

| Turns in the log | Appends replayed | Resume to first live step, ms (three runs) | From the new worker's start, ms (median) |
|---:|---:|---:|---:|
| 0 | 1 | 43.3, 45.9, 42.6 | 315 |
| 1 | 5 | 63.5, 54.6, 66.9 | 332 |
| 2 | 9 | 69.8, 49.5, 59.6 | 307 |
| 3 | 13 | 66.2, 49.0, 52.6 | 305 |
| 4 | 17 | 67.3, 55.4, 55.6 | 326 |
| 5 | 21 | 81.4, 60.3, 79.7 | 375 |
| 6 | 25 | 77.3, 54.6, 72.4 | 363 |
| 7 | 29 | 75.7, 73.0, 77.6 | 357 |
| 8 | 33 | 94.1, 63.0, 94.2 | 399 |
| 9 | 37 | 75.8, 80.3, 70.4 | 352 |
| 10 | 41 | 62.7, 68.4, 82.5 | 336 |
| 11 | 45 | 67.3, 68.6, 84.3 | 344 |
| 12 | 49 | 97.2, 73.1, 85.3 | 350 |
| 13 | 53 | 77.6, 81.6, 81.1 | 353 |
| 14 | 59 | 70.9, 72.9, 72.4 | 357 |
| 15 | 61 | 86.1, 97.5, 76.8 | 358 |

- **The number D-14 asked for:** the longest run resumed after its last turn, with 61
  appends (333 KB) to replay, reached its first live step 86, 98 and 77 ms after the
  `resume` call: median **86 ms**. No point took more than 98 ms. D-14's threshold is a
  second.
- The time grows with the log, from about 44 ms with nothing to replay to about 85 ms
  after 15 turns: under 3 ms per turn. `RunResumed` itself was committed 35 ms after the
  call (median of all points); the rest is the replay and the first live append.
- "From the new worker's start" adds what a reload costs before the resume: instantiating
  the module (17 MB, not optimised; median 104 ms), opening the vault (122 ms) and opening
  the log (51 ms, with the wait for the old worker's handles). These were measured with
  the log in rig-durable's own pool, which P3-07b replaced: with the log in the vault's
  pool a sweep of all 124 points (one round, load up to 2.4) gave a median of 5.7 ms to
  open the log (13.6 ms at most; it is a second connection on a pool already held, with
  nothing to wait for), 141 ms to open the vault (it now waits for the old worker's
  handles alone), 84 ms from the `resume` call to the first live step (median of all
  points, 149 ms at most) and 420 ms from the new worker's start to it at the last
  point. The table above was not measured again.
- Two full sweeps of all 124 kill points, at a higher load (up to 2.6: the sweep itself
  loads the machine), each gave a median of 63 ms, with a maximum of 92 and 91 ms.

## Findings for rig-durable

These are for new rig-durable rows; rig-durable is not changed here.

1. **One OPFS pool per origin.** (Settled by rig-durable's D-17 and P3-07b.)
   `OpfsStorage::open` installs one pool VFS over the OPFS directory `rig-durable` for the
   whole origin, and the worker that installed it holds every file in it. With one leader
   worker per vault, that let the agent run in one tab only, whatever vault the other tabs
   held, and the log could not live in the vault's own pool, since `SqliteStorage::init` was
   crate-private. D-17 added `OpfsStorage::open_in(directory, name)` and
   `OpfsStorage::from_connection(conn)` (with `rusqlite` re-exported); this row opens the
   log with the second, on the vault's own pool, under the vault's own lock.
2. **D-14's two numbers.** Resume to the first live step: 86 ms (median of three) for the
   longest run, on wasm32 with OPFS, against a threshold of a second. The log of one run,
   forks counted: 333 KB for 15 turns, 667 KB with one answer again, 2.25 MB with a fork
   before every turn, against "a few megabytes". But it does grow faster than linearly in
   its turns, which D-14 names as a reason to come back: each turn adds about 900 bytes more
   than the one before, the history repeated in every request. At 15 turns most of the
   bytes are linear: about 12 KB per turn of the same preamble and tool definitions in
   every `ModelCallStarted`. Design 2 (a request stored as the previous one plus what
   changed) would remove both. Whether that is worth a row now is the owner's call; the
   sizes do not press for it yet.
3. **The OPFS backend held under real kills.** 124 kills by reload or `terminate()`, at
   every append of the longest run and on both sides of its commit: every committed event
   was there after the kill, and none that was cut before its commit. A new worker opened
   the log in 51 ms (median), retrying while the old worker's handles were released. (The
   same 124 kills with the log in the vault's pool, P3-07b: all passed.)

## Left to other rows

- The worker protocol requests, `AgentEvent`, `ToolCall` and the run events the chat
  panel shows, with proposals as run events: P3-10 (core-api.md keeps them reserved).
- The AI switch: once P3-04 is merged, `ToolScope::new` checks it, and a vault with AI off
  gets no loop.
- The model backends and the adapter: P3-01, P3-02, P3-03.
- Calling `suspend` when a mobile app leaves the foreground, so the system's kills do
  not count towards rig-durable's restart limit: the mobile hosts.
