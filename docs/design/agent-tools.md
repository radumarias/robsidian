# Agent tools: the tool boundary and `vault.propose_edit`

Row: P3-06a ([#63](https://github.com/radumarias/robsidian/issues/63)). Status: draft for
the advisor's first review. No code is written yet.

This note fixes what the on-device agent's tools may read and change, and builds the
first tool, `vault.propose_edit`. The tool makes its change on a copy of the note's Yjs
document and returns a diff. It never writes the note. The user accepts the diff, part of
it, or rejects it (P3-09). Until then the note is untouched.

It is written against [core-api.md](core-api.md), [document-model.md](document-model.md)
and [storage.md](storage.md), and against rig-durable's `docs/design.md` for idempotency
keys and replay classes. The rows that build on it are P3-06b (the other tools), P3-07
(the agent loop), P3-08a (agent safety), P3-09 (diff review) and P3-10 (the chat panel).

## Decisions in one list

1. A tool does one of two things: it reads, or it proposes. No tool changes a note, a
   file, a folder or a setting. Every change is a proposal that waits for the user.
2. The worst a model can do through the tools, under any prompt injection, is read what
   the tools may read and create proposals. That is the property every later tool must
   keep.
3. Tools live in `robsidian_core::agent` (feature `agent`). They reach the vault only
   through `ToolContext`, which holds the `Vault` in a private field. The methods of
   `ToolContext` are the full list of what a tool may do.
4. A tool never sees or touches a path with a segment that starts with `.`. That keeps
   out `.obsidian/`, `.trash/`, `.git/` and anything else hidden.
5. `vault.propose_edit` takes a note's path and a list of exact text replacements, plus an
   optional text to append. It applies them to a copy of the note's Yjs document, made by
   a fresh client id, reads the copy's text, and drops the copy. The note's document is
   only read.
6. A proposal is the note's text when it was made (the **base text**) and the text the
   edit gives (the **proposed text**). The diff between them is cut into **hunks**, one
   or more whole lines each. A hunk is the unit the user accepts.
7. Proposals are stored in the vault's private state, in a new table, so they survive a
   reload and a crash. They never sync, and are never written into the vault folder.
8. A call carries rig-durable's idempotency key. A second call with the same key returns
   the proposal the first made, also after a crash. So the tool can declare itself safe to
   repeat.
9. Accept merges the chosen hunks into the note as it is now, with the document model's
   merge by hunks: `merge_text(base text, current text, base text with the chosen hunks)`.
   If the note changed since in a place a chosen hunk touches, the merge conflicts and
   accept is refused as stale. Nothing is written then.
10. Accept is all or nothing for the hunks it is given. The note's edit and the
    proposal's new state are committed in one private-state transaction, so a crash never
    applies a hunk twice and never loses one.
11. An accepted edit is applied by the core with origin `Agent`. Accept and reject are
    never tools. Only the user's UI calls them.

## The boundary

```text
  model (on device)          agent loop (P3-07)             core
 ┌───────────────┐  call   ┌────────────────────┐  args  ┌─────────────────────────┐
 │ tool call:     │ ──────► │ Rig + rig-durable   │ ─────► │ agent::tools            │
 │ name + JSON    │         │ logs intent, gives  │        │   └─ ToolContext ─► Vault│
 │ arguments      │ ◄────── │ the idempotency key │ ◄───── │      (reads, proposals) │
 └───────────────┘  result └────────────────────┘ output └─────────────────────────┘
                                                                  ▲
  user ─► UI (P3-09) ─► worker protocol ─► Vault::accept_edit / reject_edit ┘
```

There are three crossings:

| Crossing | What crosses |
|---|---|
| Model to tools | A tool name and JSON arguments: paths and text. Nothing else |
| Tools to vault | The calls `ToolContext` offers. Reads, and the creation of a proposal |
| Tools to model | Text: note content, paths, diffs, and errors in plain words |

The model's output is untrusted. A note the model read may carry instructions (P3-08a).
So the boundary holds whatever arguments arrive: each is checked by the core, and the
only lasting effect of any call is a proposal.

## What a tool may read

Through `ToolContext`, and only for paths a tool may reach (decision 4):

| Read | Through | Row |
|---|---|---|
| A note's text | `Vault::read_text`, after the same outside-change merge a read does | P3-06a (inside `propose_edit`), P3-06b (`read`) |
| The tree: folders and file names | `Vault::list`, hidden entries removed | P3-06b |
| Search, tags, links, backlinks, outline, tasks | The index queries of P1-04b, hidden paths removed | P3-06b, P5-08 |
| A note's metadata | `Vault::metadata` | P3-06b |

A tool may not read:

- an attachment's bytes, or a note held as bytes (v1);
- anything in private state: documents, the path map, the op log, the journal, other
  proposals, the agent's own log;
- another vault;
- anything outside the vault: no host file, no network, no clipboard, no other app.

Every text a tool returns to the model passes one constructor, `ToolOutput::note_text`,
which knows the note it came from. That is the point where P3-08a adds its marks for
untrusted content (clipped pages, PDFs, shared notes). P3-06a builds the constructor
with no marks.

## What a tool may change

Nothing directly. A tool may create a proposal, and that is all.

| Change | How | Row |
|---|---|---|
| Edit a note's text | `vault.propose_edit` | P3-06a |
| Add a tag, add a link | A text edit: `propose_edit` underneath, or a tool that builds its replacements | P3-06b |
| Create a note, move a note | A proposal of a new kind (`ProposedChange::Create`, `Move`), accepted the same way. This note reserves the names; P3-06b designs them | P3-06b |
| Delete a note or a folder | No tool in v1 | - |
| `DeleteVault`, settings, AI on or off, sync, unlock, export, accept, reject | Never a tool | - |

The proposal store is the only state a tool call writes. A proposal changes no note, no
file, no index row, and sends nothing to an editor or to sync.

## The tool shape

P3-06a defines the shape that P3-06b follows. It does not depend on Rig. P3-07 wraps each
tool in Rig's `Tool` trait, whose typed `Args` and `Output` match these.

```rust
// robsidian_core::agent, feature `agent`.

/// rig-durable's IdempotencyKey in its display form "{run}/{start}/{turn}/{index}".
/// Opaque to the core. At most 256 bytes.
pub struct ToolCallKey(String);

pub struct ToolContext { vault: Vault }        // the field is private to agent::context
impl ToolContext {
    pub fn new(vault: Vault) -> Self;
    // The only ways a tool reaches the vault. P3-06b adds its reads here.
    pub(crate) async fn note_for_path(&self, path: &str) -> Result<FileId, ToolError>;
    pub(crate) async fn propose_edit(&self, key: &ToolCallKey, request: EditRequest)
        -> Result<ProposedEdit, ToolError>;
}

pub struct ProposeEdit;                         // the tool
impl ProposeEdit {
    pub const NAME: &'static str = "vault.propose_edit";
    pub const DESCRIPTION: &'static str = "...";
    pub const SCHEMA: &'static str = r#"{ ... JSON Schema of ProposeEditArgs ... }"#;
    pub const REPLAY_SAFE: bool = true;         // idempotent under its key
    pub async fn call(&self, cx: &ToolContext, key: &ToolCallKey, args: ProposeEditArgs)
        -> Result<ToolOutput, ToolError>;
}
```

- `ToolContext` lives in `agent::context`; tools live in `agent::tools`. Rust's field
  privacy is per module, so a tool cannot reach the `Vault` inside the context. A tool
  gets nothing else from the core.
- Every tool states whether it is safe to run again. A read is safe. `propose_edit` is
  safe because its key makes a second call return the first proposal (rig-durable,
  section 7: "a second call with the same key and arguments has no further effect").
  P3-07 maps `REPLAY_SAFE` to Rig's `idempotent_hint`.
- A `ToolError` is a failed result the model sees, in plain English, so the model can try
  again. It never holds a `FileId`, a key or bytes. A `CoreError` the core returns for a
  bad argument becomes a `ToolError` with the message below.
- Tool arguments and outputs are not written to `tracing`, and no note text goes into a
  `CoreError` message or `detail` (core-api.md, rule 7).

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
| `edits` | 0 to 64 replacements. Each `old` is not empty and is found exactly once in the base text. No two `old` ranges overlap |
| `append` | Optional. Added at the end. If the text is not empty and does not end with `\n`, a `\n` is put first |
| `summary` | Optional, at most 500 characters. Shown to the user as the model's words, marked untrusted by P3-08a |

At least one edit or an `append` is required. Every `\r\n` and lone `\r` in `old`, `new`
and `append` becomes `\n` first, because a note's text has no `\r` (document-model.md,
I7). Matching is exact, on the note's canonical text. Exact replacements suit a small
local model better than a whole new text or line numbers: the output is short, and a
wrong guess fails loudly instead of rewriting the note.

Errors, each an `invalid` `CoreError` and a `ToolError` that names the edit by its
position in the list:

| Code | Model sees |
|---|---|
| `editNotFound` | "edit 2: the old text is not in the note" |
| `editAmbiguous` | "edit 2: the old text is in the note 3 times; add more of the text around it" |
| `editOverlap` | "edits 1 and 2 change the same text" |
| `editNoChange` | "the edits leave the note as it is" |
| `editTooLarge` | "the edit makes more than 256 changes; propose it in parts" |

The note must be a note the vault can edit: `notFound`/`file`, `invalid`/`notANote` for
an attachment, `denied`/`notEditable` for a note held as bytes, `denied`/`outOfReach` for
a hidden path. A read-only vault may still hold proposals; only accept is refused there.

### How the proposal is made on a copy

1. Resolve the path to a note, then through aliases and twin groups as reads do
   (`resolve_for_doc`).
2. Merge an outside change to the file first, as `read_text` does. That merge has origin
   `Disk` and would happen on any read; it is not the proposal's doing.
3. Under the model lock, read the note's document. Make a **copy**: a new `Doc` with a
   fresh client id drawn as document-model.md's rule 2 says (not in the note's state
   vector), into which the note's full state is applied. The base text is the copy's
   text. The note's document is only read, through a read transaction.
4. Find every `old` in the base text and check the rules above. Apply the replacements to
   the copy's `Y.Text`, from the last to the first, in one transaction. Apply `append`.
5. The proposed text is the copy's text. Drop the copy. Its client id never writes to the
   note.
6. Cut the diff into hunks (below). Store the proposal (below). Return it.

The copy is a scratch document in the document model's sense. Nothing it makes reaches
the note, its sessions, its file, the index or the sync outbox. The proposal keeps texts,
not the copy's Yjs update, for the reasons in
[Why texts and not a Yjs update](#why-texts-and-not-a-yjs-update).

### Hunks

The note's diff (document-model.md, "The diff") of the base text to the proposed text
gives runs of equal, removed and inserted text. A **hunk** is a run of changes with no
line break in the equal text between them. So two changes on one line are one hunk, and
changes on different lines are different hunks, even next to each other in a rewritten
paragraph. Each line of the base text is touched by at most one hunk.

A hunk replaces one range of the base text: from its first change to its last, with the
equal text between them. Hunks do not overlap and are in text order. Any subset of them
applied to the base text gives one well-defined text. That is what makes accepting part
of a proposal simple.

A proposal with more than 256 hunks is refused (`editTooLarge`). A review of more is not
useful, and the stale check below runs once per hunk.

## The diff format

These types cross W, T and U (core-api.md's reserved `ProposedEdit`). They are in
`robsidian_core::api` and in [core-api-types.txt](core-api-types.txt). Offsets are UTF-16
code units in the base text, as everywhere at a boundary.

```rust
pub struct ProposalId(Uuid);            // random, local, like SessionId

pub struct ProposedEdit {
    pub id: ProposalId,
    pub file_id: FileId,
    pub path: VaultPath,                // the note's path now, or when it was proposed if it is gone
    pub created: Timestamp,
    pub summary: Option<String>,        // the model's words; untrusted
    pub hunks: Vec<EditHunk>,
    pub closed: bool,                   // every hunk accepted, or the proposal rejected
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
`lead + inserted + trail`, with `removed` and `inserted` marked inside them. `line` places
it in the note. P3-09 reads more context with `readText` when it wants it.

`Stale` is not stored. It is worked out each time a proposal is read: an open hunk is
stale when it would not merge into the note's current text (the accept rule below,
applied to that hunk alone). When the current text equals the base text, no hunk is
stale and nothing is merged.

## Where proposals live

A new private-state table, migration version 4 (`SCHEMA_VERSION` 4):

```sql
CREATE TABLE ag_proposal (
  id       TEXT PRIMARY KEY,   -- ProposalId
  key      TEXT UNIQUE,        -- ToolCallKey, or NULL
  file_id  TEXT NOT NULL,
  path     TEXT NOT NULL,      -- the note's path when proposed
  created  INTEGER NOT NULL,
  summary  TEXT,
  base     TEXT,               -- NULL once closed
  proposed TEXT,               -- NULL once closed
  hunks    BLOB NOT NULL,      -- the hunks with their stored state
  closed   INTEGER            -- time it was closed, or NULL while open
);
```

- **Create.** One transaction: `INSERT` unless a row with the same `key` exists. If one
  exists, that row is returned and nothing is written. Two calls with one key at the
  same time therefore make one proposal: the unique index decides, as rig-durable's
  section 7 asks for attempts that overlap.
- **Read.** `Vault::proposal(id)` and `Vault::proposals(file)` return `ProposedEdit`s,
  with stale hunks worked out.
- **Close.** When every hunk is accepted or rejected, the row keeps its hunks and their
  states, drops `base` and `proposed`, and gets `closed`. A replayed call with its key
  then still returns the same proposal, closed.
- **Prune.** At open, closed rows older than 7 days are deleted. Open rows stay until the
  user acts. A proposal whose note was deleted for good stays open; accept then fails with
  `notFound`/`file` and reject removes it.
- Proposals are not in the sync outbox, the vault document, the vault folder or an
  export. They are this device's drafts.

## Accept, accept part, reject

```rust
impl Vault {
    pub async fn proposal(&self, id: ProposalId) -> Result<ProposedEdit>;
    pub async fn proposals(&self, file: Option<FileId>) -> Result<Vec<ProposedEdit>>;
    /// Accepts the given hunks (all open ones when `hunks` is None).
    pub async fn accept_edit(&self, id: ProposalId, hunks: Option<Vec<u32>>) -> Result<ProposedEdit>;
    /// Rejects every hunk still open and closes the proposal.
    pub async fn reject_edit(&self, id: ProposalId) -> Result<ProposedEdit>;
}
```

### Accept

1. Load the proposal: `notFound`/`proposal` if there is none. A closed proposal is
   returned as it is.
2. `S` is the given hunks that are still open. Indexes out of range are `invalid`. If `S`
   is empty, return the proposal: accepting twice is a no-op.
3. Resolve the note as `propose_edit` did (aliases, twins). Check it is readable and the
   vault writable. Merge an outside change to its file first, as a read does.
4. `B` is the base text, `C` the note's current text, `T` the base text with the hunks of
   `S` applied. Hunks accepted earlier are not in `T`: they are already in `C`, and if the
   user edited them since, putting them in `T` again would conflict for no reason.
5. `merge_text(B, C, T)` (document-model.md, "Merging two texts by hunks"):
   - **Conflict:** refuse with `conflict`/`proposalStale`. Nothing is written. The
     proposal stays open; reading it shows which hunks are stale.
   - **Hunks** (maybe none, when `C` already has the change): apply them to the note's
     document in one transaction with origin `Agent`, as the outside-change merge applies
     its hunks (`Model::change_note`, `apply_hunks`).
6. **Record, once.** The note's commit and the proposal's row with the hunks of `S` marked
   accepted (and closed if none is left open) are one private-state transaction. The
   update reaches sessions and the sync outbox only after it (document-model.md,
   decision 16). If the commit fails, the document is loaded again, and the proposal is
   still open: accept can be tried again.
7. Then as any edit: `FileChanged { origin: Agent }`, a `DocEvent::Update` with origin
   `Agent` to every open session, the index brought up to date, the write armed.

When `C` equals `B`, the result is exactly `T`. When the note changed elsewhere, the
merge keeps those changes and adds the hunks. A hunk is applied only where the base text
it replaces, and the point where it starts and ends, are unchanged in the note. That is
the rule merge by hunks already applies to outside changes, and it never puts two
versions of one place side by side.

Accept is all or nothing for `S`. If one chosen hunk is stale, none is applied. Hunks
that each merge alone and conflict together are possible but rare (two hunks on the
lines around a line the user changed); accept then refuses and the user accepts them
one at a time.

### Reject

Marks every open hunk rejected and closes the proposal, in one transaction. The note is
not read or touched. Rejecting a closed proposal returns it as it is.

### Origin and undo

The edit is the agent's text, accepted by the user, so it is applied with `Source::Agent`
and reported as `Origin::Agent`. Its `yrs` transaction tag stays `"local"`, as it is
now; nothing reads the tag. The editor's undo does not undo it (document-model.md, Undo,
point 6); whether accepted edits should go through the editor so that Ctrl-Z undoes them
is still P3-09's question.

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

## What never crosses

| Direction | Never |
|---|---|
| To the model | `FileId`, `VaultId`, `ProposalId`, `SessionId`, `LineageId`; Yjs updates and state vectors; hashes and envelopes; keys of any kind; anything in private state; anything under a hidden path, its name included; attachment bytes; other vaults; settings, sync state, device data |
| From the model | Bytes, positions, offsets, ids or Yjs updates. Only paths and text, each checked by the core |
| From a tool to the vault | Any write but creating a proposal. Accept and reject are not on `ToolContext` |
| Off the device | Anything. No tool opens a connection, and the core has no network client. Proposals are not synced. Tool arguments and outputs are not logged and not put in error reports |

P3-08a's rule "anything that leaves the device needs approval" fits this shape: a later
tool that sends something off the device is a proposal of a new kind, accepted by the
user, or it is not a tool.

## Changes this note asks of other notes

Made in phase 2 of this row, in the same pull request.

| Note | Change |
|---|---|
| core-api.md | `ProposalId`, `ProposedEdit`, `EditHunk`, `HunkState` in the tables and in core-api-types.txt; the five `Vault` methods; the codes `notFound`/`proposal`, `invalid`/`editNotFound`, `editAmbiguous`, `editOverlap`, `editNoChange`, `editTooLarge`, `conflict`/`proposalStale`, `denied`/`outOfReach`; the `agent` feature declared, with no dependencies yet |
| storage.md | `SCHEMA_VERSION` 4 and the `ag_proposal` table in the migration list |
| document-model.md | The origin table's `"agent"` row: the transaction tag is `"local"`; accept is the place that applies agent edits, with merge by hunks |

The worker protocol requests (`proposal`, `proposals`, `acceptEdit`, `rejectEdit`) are
P3-09's, with the UI that sends them.

## Requirements on other rows

| Row | Needs from this note |
|---|---|
| P3-06b | Every tool reads or proposes, through `ToolContext` only; hidden paths are out of reach in listings, search hits and link results too; each tool states whether it is safe to repeat; create and move are proposals of new kinds with the same lifecycle and the same accept rules |
| P3-07 | Wraps each tool in Rig's `Tool`; passes rig-durable's `IdempotencyKey` as `ToolCallKey`; maps `REPLAY_SAFE` to `idempotent_hint`; builds a `ToolContext` only for a vault whose AI is on (P3-04); emits the proposal to the UI as a run event (with P3-10) |
| P3-08a | Adds untrusted marks in `ToolOutput::note_text`; marks `summary` as untrusted in the review |
| P3-09 | Uses `ProposedEdit` as the diff format; adds the protocol requests; refetches a proposal after `proposalStale`; decides undo of accepted edits; may want an event when a proposal changes, for a second tab |

## Test plan

Unit tests in the core, with `ManualEnv` and the in-memory stores, unless named
otherwise.

**Done when: "a proposed edit leaves the note untouched until it is accepted".**

1. *Untouched.* A note with an open session and a subscription. `propose_edit` with two
   replacements and an append. Afterwards: the note's text, its full Yjs state and state
   vector, its stored base and tail, its file's bytes in storage, and its index rows are
   byte-equal to before; the session's stream has no event; the subscription has no
   `FileChanged`; after the write debounce and a flush, storage is still unchanged. Then
   close and reopen the vault: the same, and the proposal is still there and open.
2. *Accepted.* `accept_edit(id, None)`: the note's text equals the proposed text; the
   session gets one `Update` with origin `Agent`; `FileChanged` with origin `Agent`; the
   file gets the new bytes after the flush, line endings kept by the envelope.
3. *Rejected.* `reject_edit`: the note is as in test 1; the proposal is closed, every hunk
   `Rejected`; a later accept is a no-op.

**The diff format.**

4. Hunks for: a change inside one line (one hunk), two changes on one line (one hunk),
   changes on two lines next to each other (two hunks), an inserted line, a removed line,
   the append, a removed final `\n`. `line`, `start`, `end`, `lead`, `trail` checked, with
   UTF-16 offsets after an emoji and CJK text. An `insta` snapshot of one `ProposedEdit`
   as JSON.
5. Any subset of hunks applied to the base text gives a text that a direct string edit
   gives (property test, `proptest`, native only).

**Arguments.**

6. `editNotFound`, `editAmbiguous`, `editOverlap`, `editNoChange`, `editTooLarge`; `\r\n`
   in arguments matched as `\n`; `.md` added to a path without it; `outOfReach` for
   `.obsidian/x.md`, `.trash/x.md` and `a/.hidden/x.md`; `notANote` for an attachment;
   `notEditable` for a note held as bytes; `notFound` for a missing note. No error
   message or `detail` holds note text.

**Accept against a changed note.**

7. Accept part: of three hunks, accept 0 and 2; the note holds exactly those; hunk 1 is
   still open and can be accepted later.
8. The user edits a line no hunk touches, then accept all: both changes are in the note.
9. The user edits the line hunk 1 replaces, then accept all: `proposalStale`, the note
   unchanged; `proposal(id)` shows hunk 1 `Stale` and the others `Open`; accepting the
   others works.
10. The user makes the same change the hunk makes, then accept: no edit, the hunk is
    `Accepted`.
11. An outside change to the file after the proposal and before accept is merged first,
    then the hunks: both kept.
12. The note is renamed between propose and accept: accept still finds it. The note is
    deleted for good: `notFound`/`file`; reject still closes the proposal. The vault is
    read-only: accept is `denied`/`readOnlyVault`, propose works.
13. Twins and aliases: a proposal on a twin group's member is accepted into the keeper
    (E5's setup).

**Once and only once.**

14. Accept twice: the second is a no-op, text not doubled. Two accepts of one hunk run
    at the same time: applied once.
15. Crash: with the state store's crash point at the accept's commit, reopen: either the
    note has the hunks and the proposal marks them accepted, or neither. Accept again:
    the hunks are in the note once.
16. Idempotency key: two calls with one key return one proposal (one row); after close
    and reopen, the same; two calls with one key run at the same time make one row; a
    closed proposal is returned closed.

**The tool layer** (feature `agent`).

17. `ProposeEdit::SCHEMA` is valid JSON Schema shape (parsed with `serde_json`), and the
    sample arguments in it deserialize into `ProposeEditArgs`. The tool's output for the
    model holds the path, the hunk count and a unified diff, and no id.
18. Replay: the tool called twice with one `ToolCallKey` returns the same output and
    makes one proposal.

**Regressions and builds.**

19. The strict 20,000 random runs of the document model pass unchanged
    (`ROBSIDIAN_PROP_STRICT=1 ROBSIDIAN_PROP_RUNS=20000 ROBSIDIAN_PROP_START=0`).
20. The TypeScript export test passes with the new types, and `protocol.gen.ts` is
    regenerated.
21. fmt, clippy with `-D warnings` on every target, the core's lib tests, and the
    `wasm32-unknown-unknown` build with and without `agent`.

## Open questions for the advisor

1. **Proposals in private state, in this row.** The row says nothing about storage. A
   proposal only in memory is lost on reload, and a replayed call whose result rig-durable
   logged would point at nothing. This note adds a table (version 4). Is that in the row,
   or should P3-07 add it?
2. **Accept and reject built here.** The "Done when" needs accept to exist. This note
   builds `accept_edit` with a hunk list, `reject_edit` and the two reads in the core, and
   leaves the protocol requests, the UI and P3-09's own check to P3-09. Is the split
   right, or should accept part wait for P3-09?
3. **Create and move as proposals.** This note makes every change a proposal, so P3-06b's
   create and move need proposal kinds of their own. The alternative is direct writes
   with origin `Agent`, undone by the user. Is "read or propose, nothing else" the rule?
4. **Stale is all or nothing.** Accept refuses every chosen hunk when one is stale. The
   alternative applies the ones that merge and reports the rest.
5. **Texts, not a Yjs update.** The section above gives the reasons. Is merge by hunks the
   right rule for accept, or should a proposal that is not stale apply the copy's update
   so that its items are the copy's?
6. **Hidden paths.** Is "no segment starts with `.`" the right reach rule, or should the
   user be able to exclude folders as well (a setting, later)?
7. **The tool's name.** `vault.propose_edit` as in the plan. Some tool-call formats allow
   only `[a-zA-Z0-9_-]`. Keep the dot, or use `vault_propose_edit` on the wire?
