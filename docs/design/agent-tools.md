# Agent tools: the tool boundary and `vault.propose_edit`

Row: P3-06a ([#63](https://github.com/radumarias/robsidian/issues/63)), extended by P3-06b
([#64](https://github.com/radumarias/robsidian/issues/64), the other tools: see
[The other tools](#the-other-tools-p3-06b) and [Create and move](#create-and-move-p3-06b)).
Status: built, after the advisor's two reviews. The reviews' points are listed at the end,
with what was done for each.

This note fixes what the on-device agent's tools may read and change, and builds the
first tool, `vault.propose_edit`. Its name on the wire is `vault_propose_edit`. The tool
makes its change on a copy of the note's Yjs document and stores a proposal. It never
writes the note. The user accepts the proposal or rejects it. Until then the note is
untouched.

It is written against [core-api.md](core-api.md), [document-model.md](document-model.md)
and [storage.md](storage.md), and against rig-durable's `docs/design.md` for idempotency
keys and replay classes. The rows that build on it are P3-06b (the other tools), P3-07
(the agent loop), P3-08a (agent safety), P3-09 (diff review) and P3-10 (the chat panel).

## Decisions in one list

1. A tool does one of two things: it reads, or it proposes. No tool changes a note, a
   file, a folder or a setting. Every change is a proposal that waits for the user.
2. The worst a model can do through the tools, under any prompt injection, is read what
   the tools may read and create a bounded number of proposals. Every later tool must
   keep that property.
3. One exception, stated once: a tool call that reads a note may first run the same
   outside-change merge that any read runs (origin `Disk`). That merge is not the tool's
   doing, and it is the only change a call can cause besides the proposal.
4. Tools live in `robsidian_core::agent` (feature `agent`). They reach the vault only
   through `ToolScope`, which holds the `Vault` in a private field. The methods of
   `ToolScope` are the full list of what a tool may do.
5. A tool never sees or touches a path with a segment that starts with `.`. That keeps
   out `.obsidian/`, `.trash/`, `.git/` and anything else hidden. This is the floor for
   v1.
6. `vault.propose_edit` takes a note's path and a list of exact text replacements, plus an
   optional text to append. It applies them to a copy of the note's Yjs document, reads
   the copy's text, and drops the copy. The note's document is only read.
7. A proposal is the note's text when it was made (the **base text**) and the text the
   edit gives (the **proposed text**). The diff between them is cut into **hunks**. A
   hunk is the range from its first change to its last. It never shares a line with
   another hunk.
8. Proposals are stored in the vault's private state, in two new tables (schema version
   4). They survive a reload and a crash. They never sync, and are never written into the
   vault folder. The store is bounded.
9. A call carries rig-durable's idempotency key. A second call with the same key returns
   the proposal the first made, also after a crash. So the tool can declare itself safe to
   repeat.
10. Accept merges the proposal into the note as it is now. `B'` is the base text with the
    hunks accepted so far applied. `C` is the note's text now. When `C` equals `B'`, the
    hunks are applied as they are. Otherwise the core runs `merge_text(B', C, T)`, where
    `T` is `B'` with the chosen hunks applied. A conflict refuses the accept as stale.
    Nothing is written then.
11. Accept is all or nothing. The note's edit and the proposal's new state are committed
    in one private-state transaction, so a crash never applies a hunk twice and never
    loses one.
12. An accepted edit is applied by the core with origin `Agent`. Accept and reject are
    never tools. Only the user's UI calls them.
13. In this row, accept takes the whole proposal. Accepting part of it is P3-09's, on the
    same rule (see [Accept part, for P3-09](#accept-part-for-p3-09)).

## The boundary

```text
  model (on device)          agent loop (P3-07)             core
 ┌───────────────┐  call   ┌────────────────────┐  args  ┌─────────────────────────┐
 │ tool call:     │ ──────► │ Rig + rig-durable   │ ─────► │ agent::tools            │
 │ name + JSON    │         │ logs intent, gives  │        │   └─ ToolScope ─► Vault  │
 │ arguments      │ ◄────── │ the idempotency key │ ◄───── │      (reads, proposals) │
 └───────────────┘  result └────────────────────┘ output └─────────────────────────┘
                                                                  ▲
  user ─► UI (P3-09) ─► worker protocol ─► Vault::accept_edit / reject_edit ┘
```

There are three crossings:

| Crossing | What crosses |
|---|---|
| Model to tools | A tool name and JSON arguments: paths and text. Nothing else |
| Tools to vault | The calls `ToolScope` offers. Reads, and the creation of a proposal |
| Tools to model | Text: note content, paths, diffs, and errors in plain words |

The model's output is untrusted. A note the model read may carry instructions (P3-08a).
So the boundary holds whatever arguments arrive. The core checks each one, and the only
lasting effect of a call is a proposal (and the read's merge, decision 3).

Module privacy is the enforcement: `agent::tools` cannot reach the `Vault` inside
`ToolScope`. A test reads `agent/tools.rs` and fails if it names `crate::vault`, `Vault`
or `VaultInner`. P3-08a can cite it.

`ToolScope::new` is public and takes any vault. Once P3-04 is merged, `ToolScope::new`
itself must check the vault's AI switch, not only its caller.

## What a tool may read

Through `ToolScope`, and only for paths a tool may reach (decision 5):

| Read | Through | Row |
|---|---|---|
| A note's text | `Vault::read_text`, after the same outside-change merge a read does | P3-06a (inside `propose_edit`), P3-06b (`vault_read`) |
| The tree: folders and file names | `Vault::list`, hidden entries removed | P3-06b (`vault_read`, view `tree`) |
| Search | `Vault::search`, hidden paths removed | P3-06b (`vault_search`) |
| Links, backlinks | The index queries of P1-04b, hidden paths removed | P3-06b (`vault_read`, view `metadata`) |
| Tags, outline, tasks, aliases, properties | Parsed from the note's text with the same parser the index uses (`markdown::parse_note`), so no second read of the index | P3-06b (`vault_read`, view `metadata`) |
| Tasks, boards and queries as tools of their own | `Vault::task_rows`, the note's text parsed with `parse_board`, and `Vault::query`, hidden paths removed | P5-08 |

A tool may not read:

- an attachment's bytes, or a note held as bytes (v1);
- anything in private state: documents, the path map, the op log, the journal, other
  proposals, the agent's own log;
- another vault;
- anything outside the vault: no host file, no network, no clipboard, no other app.

Every text a tool returns to the model passes one constructor, `ToolOutput::note_text`,
which knows the note it came from. The diff `vault_propose_edit` returns holds note text,
so it passes there too. That is the point where P3-08a adds its marks for untrusted
content (clipped pages, PDFs, shared notes). P3-06a builds the constructor with no marks.

The reach check runs twice. First on the path argument, before any lookup: a hidden path
is `outOfReach` whether or not a note is there, so the tool is no oracle for hidden
names. Then on the path of the note the id resolves to, since an alias or a twin keeper
may sit elsewhere. The `.md` fallback runs only after the first check.

## What a tool may change

Nothing directly. A tool may create a proposal, and that is all (and decision 3).

| Change | How | Row |
|---|---|---|
| Edit a note's text | `vault_propose_edit` | P3-06a |
| Add a tag, add a link | `vault_tag` and `vault_link` build exact replacements from the note's text and go through `propose_edit` underneath | P3-06b |
| Create a note, move a note | `vault_create_note` and `vault_move_note` make proposals of the kinds `create` and `move`, in the same store, accepted or rejected by the user | P3-06b |
| Delete a note or a folder | No tool in v1 | - |
| `DeleteVault`, settings, AI on or off, sync, unlock, export, accept, reject | Never a tool | - |

The proposal store is the only state a tool call writes. A proposal changes no note, no
file, no index row, and sends nothing to an editor or to sync.

## The tool shape

P3-06a defines the shape that P3-06b follows. It does not depend on Rig. P3-07 wraps each
tool in Rig's `Tool` trait, whose typed `Args` and `Output` match these. Rig has its own
`ToolContext`, so the core's type is called `ToolScope`.

```rust
// robsidian_core::agent, feature `agent`.

/// rig-durable's IdempotencyKey in its display form "{run}/{start}/{turn}/{index}".
/// Opaque to the core. 1 to 256 bytes.
pub struct ToolCallKey(String);

pub struct ToolScope { vault: Vault }          // the field is private to agent::scope
impl ToolScope {
    pub fn new(vault: Vault) -> Self;
    // The only ways a tool reaches the vault. P3-06b adds its reads here.
    pub(crate) async fn note_for_path(&self, path: &str) -> Result<FileId, ToolError>;
    pub(crate) async fn propose_edit(&self, key: &ToolCallKey, file: FileId,
  request: EditRequest) -> Result<ProposedEdit, ToolError>;
}

pub struct ProposeEdit;                         // the tool
impl ProposeEdit {
    pub const NAME: &'static str = "vault_propose_edit";
    pub const DESCRIPTION: &'static str = "...";
    pub const SCHEMA: &'static str = r#"{ ... JSON Schema of ProposeEditArgs ... }"#;
    pub const REPLAY_SAFE: bool = true;         // idempotent under its key
    pub async fn call(&self, scope: &ToolScope, key: &ToolCallKey, args: ProposeEditArgs)
  -> Result<ToolOutput, ToolError>;
}
```

- `ToolScope` lives in `agent::scope`; tools live in `agent::tools`. Rust's field privacy
  is per module, so a tool cannot reach the `Vault` inside the scope.
- The name on the wire is `vault_propose_edit`: it is the plan's `vault.propose_edit`.
  Tool-call templates and constrained decoders expect `[a-zA-Z0-9_-]`. P3-06b follows
  the same form: `vault_read`, `vault_search`.
- Every tool states whether it is safe to run again. A read is safe. `propose_edit` is
  safe because its key makes a second call return the first proposal (rig-durable,
  section 7). P3-07 maps `REPLAY_SAFE` to Rig's `idempotent_hint`.
- A `ToolError` is a failed result the model sees, in plain English, so the model can try
  again. It never holds a `FileId`, a key or bytes.
- Tool arguments and outputs are not written to `tracing`, and no note text goes into a
  `CoreError` message or `detail` (core-api.md, rule 7).
- Only the tool layer is behind `agent`. The types, the tables, the migration and the
  `Vault` methods are always built. A build without `agent` opens a database a build with
  it wrote.

## `vault.propose_edit`

### Arguments

```json
{
  "path": "Projects/Plan.md",
  "edits": [ { "old": "- [ ] call Ana\n", "new": "- [x] call Ana\n" } ],
  "append": "\n## Notes\nAsked about dates.\n",
  "summary": "Tick the call and add a notes section"
}
```

| Field | Rule |
|---|---|
| `path` | A vault path. If no note is at it, the same path with `.md` added. A path with a hidden segment is out of reach |
| `edits` | 0 to 64 replacements. Each `old` is not empty and is found exactly once in the base text, counting overlapping matches. No two `old` ranges overlap |
| `append` | Optional. Added at the end. If the text is not empty and does not end with `\n`, a `\n` is put first |
| `summary` | Optional, at most 500 characters. Shown to the user as the model's words |

At least one edit or an `append` is required. Every `\r\n` and lone `\r` in `old`, `new`
and `append` becomes `\n` first, with the same function the envelope's decoder uses,
because a note's text has no `\r` (document-model.md, I7). Matching is exact, on the
note's canonical text. Exact replacements suit a small local model better than a whole
new text or line numbers: the output is short, and a wrong guess fails loudly instead of
rewriting the note.

"Exactly once" counts overlapping matches: `"aaa"` holds `"aa"` twice.

Errors. Each is a `CoreError`, and a `ToolError` that names the edit by its 1-based
position in the list. The `detail` of the `CoreError` holds the 0-based indexes only.

| Code | Kind | Model sees |
|---|---|---|
| `editNotFound` | `invalid` | "edit 2: the old text is not in the note" |
| `editAmbiguous` | `invalid` | "edit 2: the old text is in the note more than once; add more of the text around it" |
| `editOverlap` | `invalid` | "edits 1 and 2 change the same text" |
| `editNoChange` | `invalid` | "the edits leave the note as it is" |
| `editTooLarge` | `invalid` | "the edit is too large: ...; propose it in parts" |
| `keyReused` | `invalid` | "this tool call was made before with other arguments" |
| `tooManyProposals` | `denied` | "too many proposed edits wait for the user; ..." |
| `outOfReach` | `denied` | "that path is out of reach" |

`editNoChange` is also what a tool says of a move to the path the note is at, and of a tag
or a link that changes nothing: the model sees "the change leaves the note as it is".

The note must be a note the vault can edit: `notFound`/`file` when there is none,
`invalid`/`notANote` for an attachment, `denied`/`notEditable` for a note held as bytes
or whose file is not UTF-8 now. A read-only vault refuses the call with
`denied`/`readOnlyVault`, as it refuses every write.

### Bounds

A looping or injected model must not be able to fill the device.

| Bound | Value | Error |
|---|---|---|
| Replacements in one call | 64 | `editTooLarge` |
| New text in one call (every `new` and `append`) | 64 KiB | `editTooLarge` |
| Note size the tool takes | 1 MiB | `editTooLarge` |
| Hunks in one proposal | 256 | `editTooLarge` |
| Summary | 500 characters | `editTooLarge` |
| Open proposals in a vault | 64 | `tooManyProposals` |
| Open proposals for one note | 8 | `tooManyProposals` |
| Key | 256 bytes | `badMessage` |

The oldest proposal is never dropped to make room: the user may be reviewing it.

### How the proposal is made on a copy

1. Check the arguments and their sizes, and hash them.
2. Under the model lock: if a proposal with the same key exists, return it (or
   `keyReused` if its hash differs). Resolve the note through aliases and twin groups as
   reads do (`resolve_for_doc`), and check it is readable and in reach.
3. Merge an outside change to the file first, as `read_text` does (decision 3). This
   takes and releases the model lock.
4. One hold of the model lock covers the rest. Check the vault is writable. Check the key
   again. Resolve the note again. Check the bounds on open proposals.
5. Read the note's full Yjs state. Make the **copy** with `client::load`: a new document
   with its own guid and a fresh client id drawn as document-model.md's rule 2 says. Never
   `Doc::clone`, which in `yrs` is a second handle to the same store. The base text is
   the copy's text.
6. Find every `old` in the base text and check the rules above. Apply the replacements to
   the copy's `Y.Text`, from the last to the first, in one transaction. Apply `append`.
7. The proposed text is the copy's text. Drop the copy. Its client id never writes to the
   note, and its update is never encoded.
8. Cut the diff into hunks (below). Commit the proposal's rows. Return it.

The copy is a scratch document. Nothing it makes reaches the note, its sessions, its
file, the index or the sync outbox.

To be honest about it: the proposed text is a pure function of the base text and the
edits. The Yjs copy adds no information beyond the string edit. It is kept because the
row asks for it. A test asserts that the copy's text equals the string edit, so the
string edit is a free oracle.

### Hunks

The note's diff (document-model.md, "The diff") of the base text to the proposed text
gives runs of equal, removed and inserted text. A **hunk** is a run of changes with no
line break in the equal text between them. So two changes on one line are one hunk, and
changes on different lines are different hunks, even next to each other in a rewritten
paragraph. Each line of the base text is touched by at most one hunk.

A hunk replaces one range of the base text: from its first change to its last, with the
equal text between them. Hunks do not overlap and are in text order. Any subset of them
applied to the base text gives one well-defined text. A property test checks that every
subset applies and is never stale against the text it was applied to.

The diff works on grapheme clusters. So an `old` that ends inside a ZWJ emoji, or between
a letter and its combining mark, gives a hunk widened to the whole cluster.

## The diff format

These types cross W, T and U. They are in `robsidian_core::api` and in
[core-api-types.txt](core-api-types.txt). Offsets are UTF-16 code units in the base text,
as everywhere at a boundary.

```rust
pub struct ProposalId(Uuid);            // random, local, like SessionId

pub struct ProposedEdit {
    pub id: ProposalId,
    pub file_id: FileId,
    pub path: VaultPath,                // the note's path now, or when it was proposed if it is gone
    pub created: Timestamp,
    pub summary: Option<String>,        // the model's words; untrusted
    pub hunks: Vec<EditHunk>,
    pub closed: bool,                   // every hunk accepted or rejected
}

pub struct EditHunk {
    pub index: u32,                     // 0-based, stable for the proposal's life
    pub line: u32,                      // 1-based line of `start` in the base text
    pub start: u32,                     // UTF-16 range of the base text it replaces
    pub end: u32,
    pub removed: String,                // base text in [start, end)
    pub inserted: String,               // the text that takes its place
    pub lead: String,                   // base text from the start of `line` to `start`
    pub trail: String,                  // base text from `end` to the end of its line, without the `\n`
    pub state: HunkState,
}

pub enum HunkState { Open, Stale, Accepted, Rejected }
```

TypeScript:

```ts
type ProposedEdit = { id: ProposalId, fileId: FileId, path: VaultPath, created: Timestamp,
  summary: string | null, hunks: EditHunk[], closed: boolean }
type EditHunk = { index: number, line: number, start: number, end: number,
  removed: string, inserted: string, lead: string, trail: string, state: HunkState }
type HunkState = "open" | "stale" | "accepted" | "rejected"
```

The review shows each hunk as old lines `lead + removed + trail` and new lines
`lead + inserted + trail`, with `removed` and `inserted` marked inside them. When `end`
is at a line's start (a hunk that removes or inserts whole lines), `trail` is the whole
next line, shown on both sides. `line` places the hunk in the note.

`Stale` is not stored. It is worked out each time a proposal is read, with one diff of
`B'` to the note's text `C`. An open hunk is fresh when its range of `B'` lies inside one
equal run, with unchanged text on each side of it (or at the text's start or end). When
`C` equals `B'`, nothing is stale and no diff runs.

This is a quick check, not the merge. It can call a hunk stale that accept would still
take, for example when the user made the very change the hunk makes. It can also show a
hunk open that accept then refuses: the merge looks at the whole of `T` at once, and
two hunks that each fit can conflict together. Accept runs the merge and decides. The UI
must handle `proposalStale` on any accept, whatever the hunks showed.

### Notes for the review UI (P3-09, P3-08a)

A proposal is the one thing a prompt-injected model can put in front of the user. So:

- The diff and the `summary` are rendered as plain text, never as Markdown or HTML. A
  proposed `![](https://...)` must not load anything at review time.
- Bidi controls and zero-width characters in `inserted` and `summary` are made visible.
- The full `removed` and `inserted` are shown, never cut short.
- `summary` is marked as the model's words, not the app's.

As built (P3-09, `apps/web/src/review/`): the "Review edits" panel in the right sidebar lists the
open proposals of the active note, and on request those of other notes (each costs a diff).
Hunks are chosen with a checkbox, none by default; "Accept selected", "Accept all" and "Reject"
(or "Reject the rest" once a hunk was accepted). Every text goes through `visible()`: bidi
controls, zero-width and other format characters, control characters, odd spaces and the blank
Hangul letters become `<U+202E>`-style markers and never reach the page as themselves; the
diff lines are drawn as text in isolated left-to-right lines. A stale hunk shows as stale and
cannot be ticked; "Accept all" still goes to the core, so `proposalStale` shows which hunks
were refused (from `detail`), says nothing was written, and the list is read again.

## Where proposals live

Two new private-state tables, migration version 4 (`SCHEMA_VERSION` 4). The migration is
not behind `agent`.

```sql
CREATE TABLE ag_proposal (
  id       TEXT PRIMARY KEY,   -- ProposalId
  kind     TEXT NOT NULL,      -- 'edit'; room for other kinds
  key      TEXT UNIQUE,        -- ToolCallKey, or NULL
  args     BLOB NOT NULL,      -- SHA-256 of the checked arguments
  file_id  TEXT NOT NULL,
  path     TEXT NOT NULL,      -- the note's path when proposed
  created  INTEGER NOT NULL,
  summary  TEXT,
  base     TEXT NOT NULL,      -- the base text; the proposed text is base + every hunk
  closed   INTEGER             -- time it was closed, or NULL while open
);
CREATE INDEX ag_proposal_file ON ag_proposal (file_id);
CREATE TABLE ag_hunk (
  proposal TEXT NOT NULL,      -- ag_proposal.id
  idx      INTEGER NOT NULL,
  start    INTEGER NOT NULL,   -- UTF-8 range of the base text
  end_at   INTEGER NOT NULL,
  inserted TEXT NOT NULL,
  state    INTEGER NOT NULL,   -- open, accepted, rejected
  PRIMARY KEY (proposal, idx)
);
```

- **Create.** Under the model lock, a proposal with the same `key` is looked up first.
  If one exists, it is returned and nothing is written. Two calls with one key at the
  same time therefore make one proposal. The `UNIQUE` index backs that up.
- **Key reused.** The row keeps a hash of the checked arguments. A call with a known key
  and other arguments gets `keyReused`, not another call's proposal.
- **Read.** `Vault::proposal(id)` and `Vault::proposals(file)` return `ProposedEdit`s,
  with stale hunks worked out. A row whose hunks are out of order or do not fit its base
  is damaged: reads leave it out, and accept fails with `corrupt`/`stateStore`, never a
  panic.
- **No proposed text.** The proposed text is not stored: it is the base with every hunk
  applied, and nothing reads it. P3-09 needs only the base and the hunks. This halves
  the store's worst case.
- **Close.** When no hunk is open, the row gets `closed`. A replayed call with its key
  then still returns the same proposal, closed.
- **Prune.** The first change after open removes rows closed more than 7 days ago. Open
  rows stay until the user acts.
- **Join.** A join gives each local note a shared id and keeps the old one as a local
  alias. The note's proposals move to the new id in the join's own transaction, next to
  the alias. So they stay open, are listed and counted under the new id, and are not
  purged.
- **Twin merge.** A twin merge after a proposal leaves its stored id on the member. The
  per-note cap and `proposals(Some(file))` compare stored ids after resolving them, so
  the proposal counts and lists under the keeper.
- **Purge.** When a note is deleted for good, its proposals are removed with it, texts
  and all. A note the user deleted for good does not live on in private state. A note in
  the trash keeps its proposals; accept then fails with `notFound`/`file`, and reject
  still closes them.
- Proposals are not in the sync outbox, the vault document, the vault folder or an
  export. They are this device's drafts.

Known limit: a call replayed after its closed proposal was pruned makes a new proposal.
rig-durable replays within a run, which is far shorter than 7 days.

## Accept and reject

```rust
impl Vault {
    pub async fn propose_edit(&self, id: FileId, request: EditRequest, key: Option<String>)
  -> Result<ProposedEdit>;
    pub async fn proposal(&self, id: ProposalId) -> Result<ProposedEdit>;
    pub async fn proposals(&self, file: Option<FileId>) -> Result<Vec<ProposedEdit>>;
    /// Accepts every open hunk.
    pub async fn accept_edit(&self, id: ProposalId) -> Result<ProposedEdit>;
    /// Rejects every hunk still open and closes the proposal.
    pub async fn reject_edit(&self, id: ProposalId) -> Result<ProposedEdit>;
}
```

### Accept

1. Load the proposal: `notFound`/`proposal` if there is none. A closed proposal is
   returned as it is: accepting twice is a no-op.
2. Resolve the note as `propose_edit` did (aliases, twins). Check it is readable, in
   reach, and not held as bytes (`notEditable`).
3. Merge an outside change to its file first, as a read does (decision 3).
4. One hold of the model lock covers the rest. Check the vault is writable. Read the
   proposal's row again: the open hunks come from this read, never from step 1. If it is
   closed now, return it. Resolve the note again.
5. `B'` is the base text with the accepted hunks applied. `C` is the note's text now.
   `T` is `B'` with the chosen hunks applied.
   - When `C` equals `B'`, no merge runs. The chosen hunks are applied as they are, at
  their ranges in `B'`. Stale is impossible here.
   - Otherwise, `merge_text(B', C, T)` (document-model.md, "Merging two texts by hunks").
  A **conflict** refuses with `conflict`/`proposalStale`. The `detail` holds the
  indexes of the hunks the quick check calls stale, or all chosen ones if it calls
  none. Nothing is written. The **hunks** it gives (maybe none, when `C` already has
  the change) are applied to the note's document in one transaction with origin
  `Agent`, as the outside-change merge applies its hunks (`Model::change_note`,
  `apply_hunks`).
6. **Record, once.** The note's commit and the proposal's rows (the chosen hunks marked
   accepted, and the proposal closed if none is left open) are one private-state
   transaction. The update reaches sessions and the sync outbox only after it
   (document-model.md, decision 16). If the commit fails, the proposal is still open, and
   accept can be tried again.
7. Then as any edit: `FileChanged { origin: Agent }`, a `DocEvent::Update` with origin
   `Agent` to every open session, the index brought up to date, the write armed.

When the note changed elsewhere, the merge keeps those changes and adds the hunks. A hunk
is applied only where the text it replaces, and the points where it starts and ends, are
unchanged in the note. That is the rule merge by hunks already applies to outside
changes. It never puts two versions of one place side by side.

Accept is all or nothing. If one hunk is stale, none is applied. The user reviewed a
set; a partial write they did not ask for is worse than a refusal. With `B'`, a refusal
only happens after a real edit by the user.

### Accept part, for P3-09

P3-06a made only whole accept public. P3-09 adds accepting part of a proposal, and its
protocol requests, on the same core function. That function and its merge were built and
tested in P3-06a (the advisor's B3 of review 2). As built in P3-09: `Vault::accept_edit_hunks(id,
hunks)` and the request `acceptEdit { id, hunks }` (`hunks: null` is every open hunk), `proposal`,
`proposals`, `rejectEdit`, and an event `ProposalChanged { id, fileId }` after every call that
made or changed a proposal, so a second tab and a review panel opened before the proposal was
made refetch. The design it extends:

- The core function already takes a list of chosen hunks; `Vault::accept_edit` passes
  "every open one". P3-09 adds the public form with a list.
- `B'` is the base with every hunk accepted so far. `T` is `B'` with the chosen hunks.
  A hunk accepted earlier is part of `B'`, so a user edit inside it is a change on the
  note's side only, and never conflicts.
- Each hunk's range in `B'` is its base range moved by the length changes of the accepted
  hunks before it. Hunks never share a line, so the move is exact.
- When nobody else edited the note, `C` equals `B'`, and accepting the hunks in any order
  and any grouping never returns `proposalStale`, and ends at the proposed text. A
  property test of the merge checks exactly that, and fixed cases check a user edit
  inside an accepted hunk and the order 1 then 0 through the vault.
- Indexes out of range are `invalid`/`badMessage`. Indexes already closed are skipped.

### Reject

Marks every open hunk rejected and closes the proposal, in one transaction. The note is
not read or touched. Rejecting a closed proposal returns it as it is. A read-only vault
refuses it.

### Origin and undo

The edit is the agent's text, accepted by the user, so it is applied with `Source::Agent`
and reported as `Origin::Agent`. Its `yrs` transaction tag stays `"local"`; nothing reads
the tag.

**Undo, decided in P3-09.** The core stays as it is: it commits an accept like a local
edit (the note's document, sessions, index, file and sync outbox see a normal change) and
runs no undo manager. The editor decides what its Ctrl-Z does: an update that comes with
origin `Agent` is applied to the editor's `Y.Doc` with its own origin, which its
`Y.UndoManager` tracks, as a step of its own. Ctrl-Z then takes back everything one
accept wrote, and the undo goes to the core as an ordinary local update, so other tabs
and sync see a normal edit. The proposal still says its hunks are accepted; an undo does
not reopen them. An editor that is not open when the user accepts has nothing to undo
with, and later undo is a normal edit by the user. Only `Agent` updates are treated this
way: the origin is made only here, when the user accepts (document-model.md, Undo, points 3
and 6).

### Why texts and not a Yjs update

The row says the change is applied to a copy of the Yjs document, and it is. But the
proposal keeps the copy's text, not its update:

- A Yjs update cannot be cut into hunks. The copy's client writes clocks in order, and a
  later hunk's items would wait forever for an earlier hunk's that was not accepted. One
  client per hunk would avoid that, but adds a client id to the note's state vector for
  every accepted hunk, forever (document-model.md, open question 1).
- Applied to a note that changed since, an update merges as a concurrent edit. Where the
  user and the agent both changed one place, the result holds both, in an order the user
  never reviewed. The text merge refuses instead.
- A text merge needs no Yjs history, so it still works after the note's lineage changed
  (a join gives a new lineage, document-model.md "Lineage") and after compaction.

There is no second path that applies the copy's update when nothing is stale: two code
paths for one result, and a client id per accept.

## The other tools (P3-06b)

Seven tools in all, each with a name on the wire, a description, a JSON schema, its
arguments' type with `deny_unknown_fields`, a `REPLAY` class and `REPLAY_SAFE`. `agent::TOOLS`
lists them for P3-07, which gives Rig the name, description and schema. A tool's `call`
takes the `ToolCallKey` whether it uses it or not, so the dispatcher treats them alike.

| Tool | Class | Arguments | What it does |
|---|---|---|---|
| `vault_search` | read | `query` (1 to 256 characters), `limit` (1 to 50, default 10) | `Vault::search`, hidden paths removed. Each hit is `path: snippet` |
| `vault_read` | read | `path`, `view` (`text`, `tree`, `metadata`; default `text`), `from_line` (text), `depth` (tree, 1 to 3) | The note's text, a folder's listing, or a note's metadata. See below |
| `vault_propose_edit` | keyed proposal | as P3-06a | An edit of one note |
| `vault_tag` | keyed proposal | `path`, `add` and `remove` (up to 16 tags each), `summary` | An edit: the `tags` property, and `#tag` in the text for a removal |
| `vault_link` | keyed proposal | `path`, `target`, `text` (optional), `summary` | An edit: `text`, found once, becomes `[[target|text]]`; without `text`, a line `[[target]]` goes at the end |
| `vault_create_note` | keyed proposal | `path`, `text` (at most 64 KiB), `summary` | A proposal of the kind `create` |
| `vault_move_note` | keyed proposal | `from`, `to`, `summary` | A proposal of the kind `move` |

`path`, `from`, `to` and `target` take `.md` left out, as `vault_propose_edit` does. Every one
is checked against the reach rule before any lookup. A path argument is at most 1024
characters.

**`vault_read`.**

- `text` returns one line the tool wrote, then the note's text. The line says the path and
  which lines follow (`Note Plan.md, lines 1 to 5 of 5.`) and, for a long note, the
  `from_line` to call again with. At most 64 KiB, cut at a line, so a long note is read in
  parts that add up to the note. `ToolOutput::body()` is the note's text from the line after
  the header on, byte for byte, so what the model copies from it matches `old` in
  `vault_propose_edit` (the requirement P3-06a put on this row). P3-08a adds its marks
  around the body, not inside it.
- `tree` lists a folder: each folder, then what it holds when `depth` allows, then the
  folder's files, one per line with two spaces of indent for each level. Attachments are
  named and marked, never read. Stops at 300 lines and says so.
- `metadata` gives the path, size, modified time, title, aliases, tags (the property and
  inline), the properties, the number of open and done tasks, the headings, the links the
  note makes (the name as written and where it resolves, or that no note has it), and the
  notes that link to it. Lists are cut at 50 entries.
- A hidden folder or note is `outOfReach` whether or not it exists. Hidden entries are not in
  a listing, a hit or a link result.

**`vault_tag`.** Tags are written as the notes write them, without `#` (a leading `#` is
accepted): letters, digits, `_`, `-` and `/`, at most 100 characters, not only digits. Adding
puts the tag into the `tags` property, through `properties::edit`, which edits only the lines
of that property (or adds the block at the top of a note that has none). A tag the note has
anywhere, in the property or in the text, is not added again, and compared without case.
Removing takes the tag out of the property (the property goes when it is empty) and removes
each inline `#tag` of that exact name, with the space beside it. A nested tag is not removed
with its parent. A note whose properties block is not valid YAML is refused, in plain words.
The tool turns each change at a position into an exact replacement: whole lines around it,
widened by a line on each side until the text is found once (`agent::anchor`), and a note with
no text takes the new text as `append`. The proposal is then an ordinary edit proposal,
reviewed hunk by hunk.

**`vault_link`.** The link text is the shortest that resolves to the target from the note:
the name alone, else `Folder/Name`, else the whole path, checked with the vault's own link
resolution. With `text`, that exact text (found once, not already inside a link or an embed,
no `[`, `]` or `|`) becomes `[[name|text]]`, or `[[name]]` when it is the name. Without it, a
line `[[name]]` is added at the end, unless the note links to the target already. A link to
itself, to an attachment, or to a path out of reach is refused.

## Create and move (P3-06b)

Two proposals of new kinds, in the store the `kind` column reserved. Nothing else of the
store changes: no migration. The owner's rule holds: they change nothing until the user
accepts, accept is all or nothing, and reject drops them.

**Stored.** The `kind` column says `create` or `move`. A create keeps its path in `path` and
its text in `base`; its `file_id` is a placeholder that names no file (it is never purged,
re-keyed or counted per note). A move keeps the note in `file_id`, where the note was in
`path`, and where it goes in `base`. The one decision of either is held as hunk 0 of the
proposal in `ag_hunk` (start 0, end 0, no text): open, accepted or rejected. A reader that
does not know the kind leaves the row out, as it does a damaged one.

**Shown.** `ProposedEdit` gets `change`: `{ type: "edit" }`, `{ type: "create", text, state }`
or `{ type: "move", from, to, state }`. They have no `hunks`. `path` is the new note's path,
or where the moved note is now. `state` is `open`, `accepted`, `rejected`, or `stale`:
worked out each time the proposal is read, from the vault as it is. A create is stale when
its path is taken now; a move when the note is no longer at `from`, is gone, or `to` is
taken now.

**Proposed.** `Vault::propose_create(path, text, summary, key)` and `Vault::propose_move(id,
to, summary, key)`, and the protocol requests `proposeCreate` and `proposeMove`. Both check:
a hidden path is `outOfReach`; the path is a note's (`.md`); a create's text is at most
64 KiB and its line breaks become `\n`; the path is free now (`alreadyExists`, or
`nameCollision` for a name that differs in case or form on a storage that folds case); a move
names a note, and not the path it is at (`editNoChange`); the summary is at most 500
characters; the vault holds at most 64 open proposals of any kind, and a note at most 8
(a move counts for its note). A read-only vault refuses them.

**Accepted.** `acceptEdit` takes `hunks: null` or `[0]` for these (any other index is
`badMessage`). One hold of the model lock covers the checks and the commit:

1. A create whose path is taken, a move whose note is not at `from`, or whose `to` is taken,
   is refused with `conflict`/`proposalStale` and `detail` `0`. Nothing is written. A move
   whose note was trashed or deleted is `notFound`/`file`, as an edit's accept is.
2. Otherwise the note is made, or moved, by the vault's own function (`create_note`,
   `rename` with links updated, as the app's own move does), and the rows that mark the
   proposal accepted and closed are committed in the same private-state transaction. A crash
   leaves either the change and the closed proposal, or neither; accepting again then works.
3. The events are the vault's own (`EntryCreated` or `EntryRenamed`) with origin `Agent`,
   then `ProposalChanged`. The index, the file write and sync follow as for any such change.

A move keeps the note's id, its Yjs document and its open sessions: it is a rename. The links
to it in other notes are rewritten in the same commit, so the move also edits those notes,
which the user accepted with it. The review panel shows both paths. `rejectEdit` closes the
proposal and touches nothing. A decided proposal is not decided again.

**Replay.** The store row keeps the call's key and the hash of the tool's arguments, as for
an edit. A create or move replayed after a restart, after the user accepted it, or after
`from` no longer names a note, returns the same proposal (closed when decided), because the
tool looks the key up before it resolves a path. The same key with other arguments is
`keyReused`.

**Tag and link replays.** A tag or a link builds its edit from the note as it is, and that
may differ on a replay (the user accepted the first one: the tag is there now). So these
tools look the key up first, by the hash of the model's own arguments (`path`, `add`,
`remove`, `text`, `target`), which is stored in place of the hash of the derived edits
(`CallKey.args`). A replay returns the first proposal whatever the note says now.

**The review.** The panel shows a create as one card: "New note", the path, the text as added
lines, "Create note" and "Reject". A move shows both paths as a removed and an added line and
"Move note" and "Reject". All of it is plain text as the diff is: hidden characters are
markers, nothing is cut short, a summary is marked as the model's words. A stale card
says why when accept is tried, and can be rejected. A proposed note belongs to no note, so
the card is listed with "Other notes and new notes", on request.

## Tasks, boards and queries (P5-08)

Five more tools, listed after the seven of P3-06b in `agent::TOOLS` (twelve in all). The
code is `agent/work.rs`. The same rules hold: hidden paths are removed from every result,
and the proposing tools never write.

| Tool | Class | Arguments | What it does |
|---|---|---|---|
| `tasks_list` | read | `status` (`all`, `todo`, `done`), `due` (`any`, `before`, `after`, `on`, `none`) with `due_date`, `priority`, `tag`, `path`, `limit` (1 to 100, default 30) | `Vault::task_rows`, filtered as the Tasks panel filters (`todo` includes in progress, cancelled is in `all` only; a tag also matches its children). One line each: `path:line [status] text` |
| `board_read` | read | `path` | The lanes and cards of a Kanban note, numbered from 0, and the board's `rev` |
| `vault_query` | read | `query` (up to 1024 characters), `order`, `limit` (1 to 50, default 20), `match_case` | `Vault::query`, the search language. A query that does not parse is a tool error carrying the parser's messages |
| `task_set_status` | keyed proposal | `path`, `line`, `text`, `status` (one character), `summary` | An edit of the one character between the task's brackets |
| `board_move_card` | keyed proposal | `path`, `rev`, `from_lane`, `from_card`, `to_lane`, `to_card`, `summary` | An edit made of the board's own `move_card` text edits |

**Proposals.** Neither tool has a new proposal kind: each builds its replacements from the
note's text with the core's parsers (`parse_tasks`, `parse_board`), turns them into exact
`old`/`new` pairs with `agent::anchor`, and goes through `propose_edit`, so the Review panel
shows an ordinary edit diff and accept merges it as for any edit. Only the card's lines (or
the status character, widened to its line) are in the hunks. Moving a card into a lane marked
complete checks it, as in the board's own move.

**Naming what to change.** A task is named by `path`, `line` and `text` as `tasks_list`
gives them, the way `taskSetStatus` does; no task with that line and text now is `taskChanged`
("read the tasks again with tasks_list"). A card is named by lane and card numbers and the
`rev` `board_read` gave; a board whose text has changed since is `boardChanged`, a note that
is no board is `notABoard`, and a lane or card that does not exist is refused with the
board's own message. A change that leaves the note as it is is `editNoChange`. The tool does
not run the Tasks plugin's completion rules (a done date, the next occurrence of a recurring
task): it changes the character and nothing else.

**Replay.** Both look the key up first, by the hash of the model's own arguments (`rev`
included), before they read the note. A replay after a restart, after a crash, or once the
user accepted the proposal returns the first proposal, although the line or the board is
different now. The same key with other arguments is `keyReused`. The three reads are
`ReplayClass::Read`.

## What never crosses

| Direction | Never |
|---|---|
| To the model | `FileId`, `VaultId`, `ProposalId`, `SessionId`, `LineageId`; Yjs updates and state vectors; hashes and envelopes; keys of any kind; anything in private state; anything under a hidden path, its name included; attachment bytes; other vaults; settings, sync state, device data |
| From the model | Bytes, positions, offsets, ids or Yjs updates. Only paths and text, each checked by the core |
| From a tool to the vault | Any write but creating a proposal (and the read's merge, decision 3). Accept and reject are not on `ToolScope` |
| Off the device | Anything. No tool opens a connection, and the core has no network client. Proposals are not synced. Tool arguments and outputs are not logged and not put in error reports |

P3-08a's rule "anything that leaves the device needs approval" fits this shape: a later
tool that sends something off the device is a proposal of a new kind, accepted by the
user, or it is not a tool.

## Changes to other notes

Made in this pull request.

| Note | Change |
|---|---|
| core-api.md | `ProposalId`, `ProposedEdit`, `EditHunk`, `HunkState` in the tables; the five `Vault` methods; the new error codes; the `agent` feature declared, with no dependencies; `write_file` no longer said to report `Agent` for a tool |
| core-api-types.txt | The four types |
| storage.md | `SCHEMA_VERSION` 4 and the proposal tables in the migration list |
| document-model.md | The origin table's `"agent"` row: the transaction tag is `"local"`; Undo point 6 names accept |

P3-06b adds to core-api.md the `propose_create` and `propose_move` methods, the `ProposedChange` type and
the `change` field of `ProposedEdit`, to core-api-types.txt `ProposedChange`, to worker-protocol.md the
`proposeCreate` and `proposeMove` requests, and to this note the sections on the other tools.

The worker protocol requests (`proposal`, `proposals`, `acceptEdit`, `rejectEdit`) are
P3-09's, with the UI that sends them.

## Requirements on other rows

| Row | Needs from this note |
|---|---|
| P3-06b | Every tool reads or proposes, through `ToolScope` only; hidden paths are out of reach in listings, search hits and link results too; each tool states whether it is safe to repeat; names on the wire use `_` (`vault_read`, `vault_search`); create and move are proposals (the owner's answer to open question 1). Whatever marks or line numbers the read tool adds must be separable from the note's text, since `propose_edit` needs the note quoted byte for byte. **Built:** [The other tools](#the-other-tools-p3-06b) |
| P3-07 | Wraps each tool in Rig's `Tool`; passes rig-durable's `IdempotencyKey` as `ToolCallKey`; maps `REPLAY_SAFE` to `idempotent_hint`; builds a `ToolScope` only for a vault whose AI is on (P3-04); emits the proposal to the UI as a run event (with P3-10). **Built:** [agent-loop.md](agent-loop.md). Each tool is a Rig `DynamicTool` with its name, description and schema; the key is passed; a read is annotated `read_only` and a keyed proposal `idempotent`. The AI switch waits for P3-04, and the run events for P3-10 |
| P3-04 | Once merged, `ToolScope::new` checks the vault's AI switch itself |
| P3-08a | Adds untrusted marks in `ToolOutput::note_text`, separable from the note's text; the review UI points above; a user list of excluded folders, if wanted, is checked at the same single point in `ToolScope` |
| P3-09 | Uses `ProposedEdit` as the diff format; adds accept part on `B'` and the protocol requests; refetches a proposal after `proposalStale`, or uses the indexes in `detail`; decides undo of accepted edits; the review UI points above; may want an event when a proposal changes, for a second tab |

## Test plan

Unit tests in the core, with `ManualEnv` and the in-memory stores, unless named
otherwise. The vault tests are in `vault/tests/proposals.rs` (feature `agent`, which the
tests turn on); the hunk layer's are in `model/proposal.rs`.

**Done when: "a proposed edit leaves the note untouched until it is accepted".**

1. *Untouched* (both backends, through `ProposeEdit::call`, no outside change pending).
   A note with an open editor session. The tool call with two replacements, an append and
   a summary. Afterwards: the note's text, its full Yjs state, its state vector and its
   file's bytes equal what they were; no vault event; no document event; the note is not
   dirty, no write is armed, no index work is pending. A dump of every private-state
   table differs only in `ag_proposal` and `ag_hunk`. The proposed text equals the string
   edit of the arguments. After a restart: the same, and the proposal is still open.
2. *Accepted* (through `ProposeEdit::call`, on a CRLF file). `accept_edit`: the note's
   text equals the proposed text; the session gets one `Update` with origin `Agent`;
   `FileChanged` with origin `Agent`; the file gets the new bytes after the flush, still
   CRLF.
3. *Rejected.* The note as in test 1; the proposal closed, every hunk `Rejected`; a later
   accept is a no-op.

**The diff format.**

4. UTF-16 hunks: an astral character before the hunk on its line (`start` and `lead`
   differ from UTF-8), an `old` ending inside a ZWJ emoji and one before a combining mark
   (the hunk widens to the cluster), the JSON shape, and `trail` when `end` is at a
   line's start.
5. Hunk layer: overlapping matches are counted; hunks never share a line; the quick
   stale rule needs unchanged text around a hunk; ranges move with accepted hunks. A
   property test (native only): any subset of hunks applies to the base and is never
   stale against the text it gives.

**Arguments.**

6. Sizes are checked on the raw arguments, before any copy is made. Then:
   `editNotFound`, `editAmbiguous`, `editOverlap`, `editNoChange`, `editTooLarge`;
   `\r\n` in arguments matched as `\n`; `.md` added to a path without it; `outOfReach` for
   `.obsidian/x.md` and `a/.hidden/x.md`, existing or not; `notANote` for an attachment;
   `notFound` for a missing note. The model's messages are the plain ones above. No error
   message or `detail` holds note text.

**Accept against a changed note.**

8. The user edits a line no hunk touches, then accept: both changes are in the note.
9. The user edits the line a hunk replaces, then accept: `proposalStale` with the hunk's
   index in `detail`, the note unchanged; `proposal(id)` shows the hunk `Stale`.
10. The user makes the same change the hunk makes, then accept: the merge takes it, and
    the proposal closes.
11. An outside change to the file is pending at propose: the note ends as a read would
    leave it, the event has origin `Disk` and never `Agent`, and the base is the merged
    text. An outside change between propose and accept is merged first, then the hunks.
12. The note is renamed between propose and accept: accept still finds it. The note's
    file turns into bytes: accept is `notEditable`. Deleted for good: its proposals are
    purged. In the trash: the proposal is kept, accept is `notFound`/`file`.
13. A proposal on a twin group's member goes to the keeper, and is accepted there.
    A read-only vault lists its proposals and refuses propose, accept and reject.

**Accept part, in the core** (the advisor's B3 of review 2).

- *13a.* Property test of `merge_into`: random base and proposed texts, their hunks split
  into random groups, the groups accepted in random order on a note nobody else
  edits. Never stale, and the end is the proposed text.

- *13b.* A user edit inside an accepted hunk, then the rest accepted: both are kept. The
  reverse order with an edit elsewhere. A user edit on a chosen hunk's line: stale,
  with that index. Damaged hunks: `corrupt`, not a panic.

- *13c.* Through the vault: `accept(id, Some([1]))`, a user edit, then `Some([0, 1])`. The
  states, the note and the file follow; an index out of range is `badMessage`.

**Join and twin merges** (the advisor's B1 of review 2).

- *13d.* E29's setup: a proposal made before `b.join(&a)` keeps its id, is stored under the
  shared id, is listed under both ids and counted by the per-note cap, also after a
  restart, and is accepted.

- *13e.* A proposal on a twin's member before the merge reaches the device: listed and
  counted under the keeper.

**Once and only once.**

14. Two accepts at the same time: applied once. A third accept: a no-op.
15. Crash at each of the accept's first commits, then a restart: either the note has the
    change and the proposal is closed, or neither. Accept again: the change is in the
    note once, and in the file after the flush.
16. Idempotency key: two calls with one key return one proposal; two at the same time
    make one; other arguments under a known key are `keyReused`; a closed proposal is
    returned closed; after 8 days and a restart, the closed one is pruned.
    Bounds: the 9th open proposal of a note and the 65th of a vault are
    `tooManyProposals`; rejecting one makes room.

**The tool layer** (feature `agent`).

17. `ProposeEdit::SCHEMA` parses as JSON and its limits match the core's; a sample
    deserializes into `ProposeEditArgs`; unknown fields are refused.
18. Replay: the tool called twice with one `ToolCallKey` returns the same output and
    makes one proposal.
19. `agent/tools.rs` names neither the vault module nor its handle.

**Regressions and builds.**

20. A new vault's `user_version` is 4 (`a_new_vault_is_at_state_schema_version_4`).
21. The strict 20,000 random runs of the document model pass unchanged
    (`ROBSIDIAN_PROP_STRICT=1 ROBSIDIAN_PROP_RUNS=20000 ROBSIDIAN_PROP_START=0`), and
    2,000 random join runs (`ROBSIDIAN_JOIN_RUNS=2000`), since the join now writes a
    proposal row.
22. The TypeScript export test passes with the new types, and `protocol.gen.ts` is
    regenerated.
23. fmt, clippy with `-D warnings` on every target, the core's lib tests, and the
    `wasm32-unknown-unknown` build with and without `agent`.

**P3-06b: the other tools and the new kinds** (`vault/tests/agent_tools.rs`, and `agent::anchor`,
`agent::read` for the pure parts). Each tool has a schema test and a replay test.

- *Schema, one test per tool* (`schema_vault_search`, `schema_vault_read`, `schema_vault_tag`,
  `schema_vault_link`, `schema_vault_create_note`, `schema_vault_move_note`,
  `schema_vault_propose_edit`): a small JSON Schema validator in the test checks each sample
  arguments against `TOOLS`' schema, and the arguments' type (deserialization with unknown
  fields refused, then `validate`) must give the same verdict on the same sample: required
  fields, types, every `minLength`, `maxLength`, `minimum`, `maximum`, `maxItems`, the enum,
  `additionalProperties: false`. What a schema cannot say (which view takes a path, the tag
  syntax, bytes against characters) is tested on the type. `the_tools_are_listed_with_valid_schemas`
  checks the names, that each property has a description, and each tool's replay class.
- *Replay, one test per tool* (`reads_replay_to_the_same_answer_also_after_a_restart` for the two
  reads; `a_replayed_vault_tag_...`, `..._link_...`, `..._create_note_...`, `..._move_note_...`
  and `..._propose_edit_is_unchanged` for the keyed ones): the same key and arguments give the
  same answer, after a restart, once the user has accepted the proposal, and where the
  arguments no longer find what they named; other arguments under the key are refused; two
  calls at once make one proposal.
- *Create and move*: untouched until accepted (the only tables that differ are `ag_proposal`
  and `ag_hunk`; no note, file, folder or index row); accepted through the vault's path with
  origin `Agent`, the move's links rewritten in the same commit; a crash at each of the first
  commits is all or nothing; a path taken, a source moved, trashed or deleted, a hidden path,
  a non-note, the caps and a read-only vault; restart keeps them.
- *The tools' behaviour*: search and read (the body is the note byte for byte and quotes into
  `vault_propose_edit`; a long note is read in parts that add up to it; the tree, hidden
  entries, metadata); tag (add, existing property, removal in the property and in the text,
  tags the note has, bad YAML, bad tags); link (text, name, append, the shortest name, every
  refusal).
- `e2e/review-edits.mjs`: a new note and a move in a browser: the card, plain text and hidden
  characters, accept creates and moves, a taken path and a moved note are stale and refused
  with nothing written, reject.

Test 7 of the first draft (accept part through the API) is P3-09's, with the public form;
13a to 13c test the core of it in P3-06a. P3-09 adds: `accept_part_writes_only_that_part`
(three hunks: the middle one, then another after an edit elsewhere, then reject the rest; the
note is the base plus exactly what was accepted, the file follows, the session hears
`Agent`), `an_accepted_part_is_undone_by_an_ordinary_editor_update`, the dispatcher test for
the five requests, the editor's undo test in `coreSource.test.ts`, and `e2e/review-edits.mjs`
(the same flow in a browser, with the stale refusal and the hostile-text rules). Test 1's "no
vault event" is now "no event about the note": the proposal's own `ProposalChanged` is sent.

## Open questions

None open. The one this note carried, whether a new note and a move are proposals, is
settled (below).

1. **Create and move as proposals.** The owner decided in P3-06b: **every change stays a
   proposal the user accepts**, rule 1 of this note, with no exception for a new note or a
   move. They are built as proposals of the kinds `create` and `move` in the store the
   `kind` column reserved ([Create and move](#create-and-move-p3-06b)). A tool that creates
   or moves a note on its own is not offered in v1.

## The advisor's first review

| Point | Done |
|---|---|
| B1, the row widened | The fallback: whole accept and reject only. Accept part stays in P3-09; the plan rows are unchanged |
| B2, an unbounded store | Caps on open proposals per vault and per note, byte caps on arguments and on the note, purge on delete for good |
| B3, merge against `B'` | Accept merges against `B'`; no merge when `C` equals `B'`. Written down for P3-09 |
| B4, the lock | One hold of the model lock after the outside merge, in propose and in accept |
| B5, the outside merge | Decision 3; test 11 with a change pending; test 1 dumps every table and runs through the tool, as does test 2 |
| N1, reach | Checked before lookup and on the resolved path |
| N2, the copy | `client::load`, never `Doc::clone`; the string-edit oracle in test 1 |
| N3, offsets | Test 4; overlapping matches counted |
| N4, CRLF | The envelope's function; test 2 on a CRLF file |
| N5, decision 6 | Reworded; `trail` at a line start stated |
| N6, stale on read | One diff of `B'` to `C`; none when they are equal |
| N7, the key | The arguments' hash and `keyReused`; the replay after a prune is a known limit |
| N8, the table | A `kind` column |
| N9, features | The migration, types and methods are not behind `agent` |
| N10, the boundary | The source scan test; the AI switch is a requirement on P3-04 |
| N11, the name | `ToolScope` |
| N12, the review | The notes for P3-09 and P3-08a; the diff goes through `note_text` |
| N13, other notes | core-api.md and document-model.md fixed |
| N14, a note held as bytes | Accept is `notEditable`; test 12 |
| N15, separable marks | A requirement on P3-06b and P3-08a |
| Q3 | Open, for the owner |
| Q4 | All or nothing; the stale indexes in `detail` |
| Q5 | Texts and `merge_text` |
| Q6 | The `.` rule is the v1 floor |
| Q7 | `vault_propose_edit` on the wire |

## The advisor's second review

| Point | Done |
|---|---|
| B1, a join purged live proposals | `Row::RekeyProposals` next to `Row::PutAlias` in the join's transaction, mirrored into `Track`. Twin merges: stored ids compared resolved. Tests 13d and 13e |
| B2, conflict with `main` | `main` merged in; `ts_export.rs` keeps both sides; `protocol.gen.ts` regenerated. `main` is at schema version 3 |
| B3, the `B'` path untested | Kept and tested: 13a to 13c |
| N1, `proposed` stored, never read | Dropped from the table |
| N4, damaged rows | Hunks out of order are left out on read; `apply_hunks` returns an error, never panics |
| N5, sizes after copies | Sizes are checked on the raw arguments first |
| N7, a misnamed test | Renamed `a_new_vault_is_at_state_schema_version_4` |
| N9, open but refused | Stated under "The diff format" |
| N2, N3, N6, N8, N10, N4's cap | Left as notes for the pull request: accept applies the reach rule to the user (P3-09); reading many proposals runs a diff each (P3-09 lists per note); the key's hash holds the note's id, so a replay across a join gets `keyReused`; the tool's text on a replay; pruning once per open; a damaged row still holds a place under the caps |
