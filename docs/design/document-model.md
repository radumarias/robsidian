# Document model: file ids, the path map, note documents and the genesis rule

Row: P1-02a ([#20](https://github.com/radumarias/robsidian/issues/20)). Status: draft for
review.

This note fixes how the core holds a vault as Yjs data: the id of each file, the shared
map from ids to paths, one Yjs document per note, how a change made to a `.md` file
outside the app becomes an edit, and the genesis rule that sync (P4-02) relies on. It
also covers deletion, attachments, link rewriting (P1-08a), undo (P1-05a) and what is
stored where. P1-02b builds it with `yrs` and writes one unit test per worked example
at the end. P1-02c checks the invariants with random runs.

It is written against the draft of [core-api.md](core-api.md) (P0-03a), including the
changes its review asked for, and the [P0-S1](../spikes/P0-S1.md) finding. Where this
note needs core-api.md to change, the list is in
[Changes this note asks of core-api.md](#changes-this-note-asks-of-core-apimd).

## Decisions in one list

1. Every tracked file has a `FileId`: 128 random bits, as core-api.md defines it. A
   note's id is its `FileId`. Folders have an internal `FolderId` of the same form that
   never crosses a boundary. Ids are never written into the vault folder.
2. The path map is one Yjs document per vault, the **vault document**. It holds a
   `Y.Map` of files and a `Y.Map` of folders, each keyed by id. A file entry holds its
   `name` and its `parent` folder, not a full path, so a folder rename is one write and
   a rename and a move of the same file made at the same time both stick.
3. Each field is a last-writer-wins register (a key of a nested `Y.Map`). Concurrent
   writes to one field settle on one winner: the write of the higher Yjs client id, on
   every device. A rename is a write of `name`, a move a write of `parent`.
4. Paths come from a deterministic **view** of the vault document. When the view finds
   two entries at one path, or a folder cycle, every device computes the same fix and
   writes it back with `Map::try_update` (a **repair**). Two notes created at one path
   from the same text (the daily note case) are merged into one. Other clashes rename
   the newer entry to `Name 1.md`.
5. One Yjs document per note, the **note document**, with one root `Y.Text` named
   `markdown`. It holds the note's text with `\n` line breaks only. The file's BOM and
   line endings are kept per device in an **envelope**, so files the user did not edit
   keep their bytes, and edited files change only on the edited lines.
6. Note documents use `OffsetKind::Utf16`, Yjs GC on (`skip_gc: false`), and a fresh
   random 53-bit client id from `Env::fill_random` each time the document is loaded.
7. **Genesis is content-addressed.** A note's history starts with one insert of its
   first text, made by a client id derived from a SHA-256 hash of that text, at clock 0.
   Two devices that start a note from the same text create byte-identical first
   updates, which Yjs merges into one. This is what keeps the same vault, imported on
   two devices, from doubling when they meet.
8. An outside change to a `.md` file is merged as a three-way merge. The base is the
   note document's state when the document and the file last agreed, kept as an
   encoded update. The change from the base text to the new file text is diffed by lines,
   then by grapheme clusters inside changed lines, built as Yjs operations on a scratch
   copy of the base, and applied as an update. In-app edits not yet written to the file
   survive.
9. The genesis rule: the first device to attach a vault to sync uploads its history as
   it is. A device that attaches later never uploads its earlier vault document. It
   matches its files to the shared ones by path, then by genesis, and for each matched
   note: same genesis, merge the histories; same text, take the shared document; started
   from the shared text, diff its own changes in as one edit; otherwise, keep the shared
   note and save its own text as a conflict copy.
10. A `FileId` is replaced (with a permanent alias) in two cases only: in bulk when a
    device attaches to a synced vault, and at any later time when two files created at
    the same path are merged. Never on rename, move, edit, restart or outside change.
11. Delete wins over a concurrent rename. An edit wins over a concurrent delete: the note
    comes back. Deleted entries stay in the vault document as tombstones in v1.
12. Attachments have entries in the vault document but no Yjs document. Their content is
    whole-file and last-writer-wins, and the device whose version lost writes it as a
    conflict copy.
13. Link rewriting on rename is a text edit made only by the device where the rename
    happened. A device never rewrites links because of a rename it received. When that
    device's rename does not stick, it fixes the links it rewrote, and no other device
    touches them.
14. Undo stays in the editor: the `yjs` `UndoManager` tracks only its own editor's
    transactions. Nothing the core applies, from any origin, is on the editor's stack.
15. The `.md` file is the source of truth for what a note says; the note document is
    ahead of it by at most the write debounce, and any change to the file is merged in as
    an edit. The Yjs state is the source of truth for history, ids and merging. It lives
    in the vault's private state, outside the vault folder, keyed by `VaultId`.

## Words used here

| Word | Meaning |
|---|---|
| Device | One running core with its own private state for the vault. Two browser tabs share one device (one leader worker, P0-S1) |
| Vault document | The `yrs::Doc` holding the path map. One per vault |
| Note document | The `yrs::Doc` holding one note's text. One per note |
| Entry | The nested `Y.Map` for one file or folder in the vault document |
| View | The deterministic function from the vault document to paths, used by every device |
| Repair | A write a device makes because the view found a clash; the same on every device |
| Genesis | The first update of a note document: one insert of its first text |
| Genesis id | The 53-bit client id of that insert, derived from the text |
| Lineage | A random id for one local Yjs history of a note, sent to the editor (core-api.md) |
| Base | The note document's state, as an encoded update, at the last moment it and the file agreed |
| Envelope | What the file has that the text does not: a BOM and the line ending of each line |
| Canonical text | The file decoded as UTF-8, BOM removed, every line break written as `\n` |
| Provisional | A device's state for a vault before it attaches to sync, or for a vault never synced |
| Creator, joiner | The device that first attaches a vault to sync, and every device that attaches later |

## Invariants

P1-02b and P1-02c test these. P4-12 tests them again with sync.

| # | Invariant |
|---|---|
| I1 | Convergence: devices that have exchanged all their updates, repairs included, have the same view and the same text for every note |
| I2 | No doubled text: every run of characters in a note was inserted by exactly one edit. Two devices never make the same text edit, except that genesis inserts are identical by construction and merge into one |
| I3 | No lost text: text survives unless an edit deleted it. A delete or a merge never removes text written concurrently with it |
| I4 | Byte identity: a file the core did not edit keeps its bytes. An edit changes only the bytes of the lines it touched |
| I5 | Every device can hold every visible path: after repairs, no two visible entries share a parent and a name (case-folded on devices whose storage ignores case) |
| I6 | Every `FileId` the core ever returned still resolves, through at most a few aliases, to a file or a tombstone |
| I7 | A note document's text never contains `\r` |

## The vault document

### Shape

One `yrs::Doc` per vault, created with `Options { client_id, offset_kind:
OffsetKind::Utf16, skip_gc: false, .. }`. Its roots:

```text
files:   Y.Map<FileId string, Y.Map>     // one entry per file ever tracked
folders: Y.Map<FolderId string, Y.Map>   // one entry per folder ever tracked
meta:    Y.Map { format: 1 }
```

A file entry:

| Field | Yjs value (`Any`) | Written by | Meaning |
|---|---|---|---|
| `kind` | `"note"` or `"attachment"` | the creator, once | Never changes. An extension change across `.md` is a delete plus a create |
| `name` | string | create, rename, repair | The file name with its extension, exactly as on disk |
| `parent` | FolderId string, `""` for the vault root | create, move | The folder the file is in |
| `state` | `"live"`, `"trashed"`, `"deleted"`, `"merged"` | create, delete, restore, merge, resurrection | |
| `gone` | bytes or string | delete | Notes: the note document's state vector (`StateVector::encode_v1`) when it was deleted. Attachments: the `hash` when it was deleted |
| `into` | FileId string | merge | For `"merged"`: the entry it was merged into |
| `genesis` | number or null | the creator, once | Notes: the genesis id (below 2^53, exact in a JS number). Null while the note has no text, or its bytes are not UTF-8 |
| `hash`, `hbase`, `size` | hex string, hex string, number | attachments: create, change | SHA-256 of the content, the `hash` this write replaced, the size in bytes |
| `rev` | number | every write of `name` or `parent` | A Lamport counter: one more than the highest `rev` of any entry the writer had seen |
| `base` | number | every write of `name` or `parent` | The `rev` the entry had when the writer wrote. 0 at creation |
| `by` | `"user"` or `"repair"` | every write of `name` or `parent` | |
| `rw` | map of FileId to `[client, clock]` | a rename with link rewrites | Which note documents the rename rewrote, and the state each reached (P1-08a) |

A folder entry has `name`, `parent`, `state` (`"live"`, `"deleted"`, `"merged"`), `into`,
`rev`, `base`, `by` and `rw`, with the same meaning.

Rules for writing it:

1. An entry is inserted once, by the device that minted its id, with
   `MapRef::insert(txn, id, MapPrelim::from([...]))`. No device inserts an entry under an
   id it did not mint, and none uses `Map::get_or_init` on `files` or `folders`: two
   concurrent inserts of one key keep one nested map and drop the other with all its
   fields.
2. All writes of one user action go in one `TransactionMut`, so they reach other devices
   as one update. They share one `rev`.
3. Repairs use `Map::try_update`, which writes nothing when the value is already there,
   so a repair seen twice adds nothing.
4. Entries are never removed from the maps in v1. Tombstones keep their fields.
5. A core that reads `meta.format` higher than it knows opens the vault read-only.

At 10,000 notes with 30-character names, the encoded vault document is about 2.6 MB
(update v1, measured with `yrs` 0.28.2), and renaming every note once adds 0.2 MB.
P4-14 measures first sync with it.

### Why names and parents, not paths

A `path` string per entry would make a folder rename a write to every entry under it.
A note created in the folder at the same time on another device would then land in the
old folder name, and a rename of a file in the folder would undo the folder rename for
that file. With `parent` pointing at a folder id, both survive (E8, E9). The cost is that
folders need rules of their own: duplicates (E11), cycles (E10) and deletes with new
children (E12).

### The view

Every device computes paths from the vault document with the same steps, after every
transaction that touches it (local or remote):

1. **Merged folders.** A folder with `state: "merged"` stands for the folder in its
   `into`, followed to the end. If `into` links form a loop, the member with the smallest
   `(rev, FolderId)` is treated as live.
2. **Cycles.** Follow each folder's `parent` to the root. If a chain loops, the folder in
   the loop with the greatest `(rev, FolderId)` is treated as a child of the root.
3. **Visible folders.** A folder is visible when its state is `"live"`, or when any live
   file or folder is under it. A deleted folder with a new child shows again (E12).
4. **Visible files.** A file is visible when its state is `"live"` and it has a visible
   parent.
5. **Clashes.** Visible siblings (same resolved parent) clash when their names are equal,
   or, on a device whose storage ignores case (`StorageCaps::case_insensitive`), when
   their `VaultPath::key()` (NFC plus case folding) is equal. Files and folders share
   the namespace. In each group the **keeper** is chosen in this order: a folder before a
   file, then the smallest `(rev, id)`. Each other member is merged into the keeper when
   it is eligible (next section), and otherwise renamed to the first free
   `stem N.ext` with N from 1 (`Plan 1.md`, `Projects 1`). Losers are taken in
   `(rev, id)` order, so the names are the same on every device.
6. **Paths.** A path is the names from the root joined with `/`.

Steps 1, 2 and 5 are written back as repairs: `state` and `into` for a merge, `parent:
""` for a cycle, `name` for a rename, each with `by: "repair"`, a new `rev`, and `base`
set to the entry's previous `rev`. Step 3 is not written back. A device writes a repair
only when it has every input the decision needs; a merge of two notes, for example,
waits until both note documents have arrived.

Repairs made by two devices from the same state are equal and settle on one value. A
repair made from a partial state can make a new clash, which the next pass repairs; when
updates stop, every device has computed the same view from the same state and writes
nothing more.

### When a clash is merged

| Clash between | Merged when | What the merge does |
|---|---|---|
| Two folders | always | The loser gets `state: "merged"`, `into: keeper`. Its children are not rewritten: the view resolves them through `into`, so a concurrent move of one of them is not undone |
| Two notes | both have the same non-null `genesis`, and both have `base: 0` (neither was ever renamed or moved, so both were created at this path) | Any device holding both note documents applies the loser's state to the keeper's document (`encode_diff_v1` of the loser against the keeper's state vector). The loser gets `state: "merged"`, `into: keeper`. Applying it twice changes nothing, so any number of devices may do it |
| Two attachments | same `hash`, and both have `base: 0` | The loser gets `state: "merged"`, `into: keeper` |
| Anything else | never | The loser is renamed `stem N.ext` |

The `base: 0` condition keeps two different notes made from one template, renamed into
one path, from being merged into one text. Notes merged this way share a genesis, so
merging their histories is ordinary concurrent editing of one document: nothing is
doubled. Edits that reach the loser's document after the merge (a device that had not
seen it yet) are applied to the keeper too, by any device that sees the loser's state
vector go past the keeper's.

### Operations

| Operation | Writes, in one transaction |
|---|---|
| Create a note at `a/b/c.md` | A folder entry for each missing folder, a file entry (`kind`, `name`, `parent`, `state: "live"`, `genesis`, `rev`, `base: 0`, `by: "user"`), and the note document's genesis |
| Rename or move a file | `name` and/or `parent`, `rev`, `base`, `by: "user"`, and `rw` when links were rewritten |
| Rename or move a folder (`rename_folder`) | The folder's `name` and/or `parent`, `rev`, `base`, `by`, `rw`. Entries under it are not touched |
| Delete a file | `state: "trashed"` or `"deleted"`, and `gone` |
| Delete a folder (`delete_folder`) | The folder's `state: "deleted"`, and every visible entry under it, as for a single delete |
| Restore from trash | `state: "live"`; clash rules apply at the old path |
| Change an attachment | `hash`, `hbase` (the `hash` it replaced), `size` |

The API refuses a rename or a create onto a visible path (`AlreadyExists`, comparing
keys when the local storage ignores case) and a move of a folder into itself or its own
subfolder (`Invalid`). Clashes and cycles come only from concurrent writes and outside
changes. A trashed or deleted entry holds no path, so a new note may take it.

Each transaction on the vault document produces events from the change in the view:
`EntryCreated`, `EntryRenamed` (path changed), `EntryDeleted` (left the view),
`FileIdReplaced` (merged) and the folder events, with the transaction's origin.

### Case and Unicode

Vaults move between storage that ignores case and Unicode normalization (macOS, Windows,
Android shared storage) and storage that does not (Linux, OPFS). The rules:

1. Names are stored exactly as the storage reports them. Import never renames a file.
2. On storage that ignores case, the API refuses to create a name whose key is taken.
   On storage that does not, the UI warns through `VaultPath::portability()`.
3. Names that clash only by key are repaired only by a device whose storage ignores case,
   since only it cannot hold both. Exact clashes are repaired by every device. A vault
   used only on Linux may keep `Foo.md` and `foo.md` (E13).
4. A case-only rename is a rename of the same entry. Inside the app the storage backend
   does it, in two steps through a temporary name where the file system needs that. A
   case-only rename made outside the app is matched by key and file identity (E14).

Names that one OS cannot hold at all (`a:b.md` made on Linux, synced to Windows) are an
open question.

### Changes to paths made outside the app

A scan or a watch batch can show files gone from some paths and new files at others.
The core matches them, in this order:

1. By file identity, when `FileStat` carries one (inode and device, or the Windows file
   id): same identity, new path, is a move of the same entry.
2. By content: a vanished file and a new file with the same SHA-256, when each is the
   only one with that hash among the vanished and the new files of the batch.
3. Otherwise a vanished file is an outside delete (written as `"trashed"`, so other
   devices keep a copy in their trash) and a new file is a new entry with a new
   `FileId`.

When every visible entry under a folder moved under one new folder with the same relative
paths, the core writes one folder rename instead of a move per file.

A batch that would delete more than 50 files and more than 20% of the vault's files is
held: nothing is written, a `Warning` with code `massDeleteHeld` is sent, and the UI asks.
An unmounted drive, an emptied sync folder, or a cloud provider that evicted its files
must not delete a vault on every device (E16). The `fs` backend (P2-04) reports
cloud placeholders, such as iCloud's `.name.icloud` files, as present.

## The note document

### Shape and options

```rust
let doc = Doc::with_options(Options {
    client_id: ClientID::new(random_53_bits(env)),  // Env::fill_random, never ClientID::random
    guid: lineage,                                  // the local lineage, a UUID
    offset_kind: OffsetKind::Utf16,
    skip_gc: false,
    ..Options::with_client_id(ClientID::new(0))
});
let text: TextRef = doc.get_or_insert_text("markdown");
```

| Choice | Value | Why |
|---|---|---|
| Root | one `Y.Text` named `markdown` | The editor binds to `ydoc.getText('markdown')`. No other root in v1: frontmatter is part of the text |
| Offsets | `OffsetKind::Utf16` | Item lengths in `yrs` are UTF-16 code units whatever the setting; with `Utf16`, `Text::insert` and `Text::remove_range` take the same units as CodeMirror |
| GC | on (`skip_gc: false`) | Deleted text is dropped at commit and replaced by `ItemContent::Deleted(len)`; ids and lengths stay, which is all a merge needs. Deleted items under a deleted type become GC blocks, but a root `Y.Text` is never deleted |
| Client id | 53 random bits from `Env::fill_random`, new on every load of the document | A client id is safe to reuse only while every item it wrote is in the same store. A fresh one per load cannot collide with items restored from an old backup. `Doc::new` and `ClientID::random` draw from `fastrand`, which `ManualEnv` cannot seed |
| Guid | the lineage | Only `yrs::UndoManager` and subdocuments read it. No subdocuments are used |
| Line breaks | `\n` only | `y-codemirror.next` writes CodeMirror changes with `insert.sliceString(0, insert.length, '\n')` and applies Yjs deltas by position. A `\r\n` in the `Y.Text` would count 2 in Yjs and 1 in CodeMirror, and positions would drift |

Notes are separate documents, not subdocuments of the vault document, so that one note
loads, syncs and later is shared (phase 8) on its own.

Transaction origins in the core (`Transact::transact_mut_with`), and the `Origin` the
API reports for them:

| `yrs` origin | API `Origin` | Used for |
|---|---|---|
| `"local:<SessionId>"` | `Local` | An editor update (`DocSession::apply_update`); the session id is used for echo suppression |
| `"local"` | `Local` | A user action done by the core: create, rename with link rewrites, delete, restore |
| `"disk"` | `Disk` | An outside change, `write_file` onto a note |
| `"sync"` | `Sync` | Remote updates, repairs, merges, attaching to sync |
| `"agent"` | `Agent` | An accepted agent edit (P3) |

### Genesis

```text
genesis_id(text) = u64::from_be_bytes(first 8 bytes of
                     SHA-256("robsidian/genesis/v1\0" || utf8(text))) >> 11
genesis(text)    = in a scratch Doc with client_id = genesis_id(text), OffsetKind::Utf16:
                   one transaction doing text.insert(0, text);
                   then encode_state_as_update_v1(&StateVector::default())
```

Every note document starts by applying `genesis(t)`, where `t` is the first text the core
knows for the note: the file's canonical text when the core first sees the file, or the
text passed to `create_note`. An empty `t` gives no items, and the entry's `genesis` is
null. Every later change is an ordinary edit by a session client id.

Two devices that start a note from the same text make byte-identical genesis updates
(checked: 37 bytes for `# Plan\n- one\n` on both, identical). Yjs skips items it already
has, so their documents share the genesis items, and edits made on top on either device
merge as concurrent edits of one document. Without this, each device's import would be
its own insert of the whole text, and the merge would hold the text twice (checked:
`"# Plan\n- one\n# Plan\n- one\n"`).

The genesis client never writes again: its clock range is `0..len16(t)` and nothing
follows. The 53-bit id is shared by all notes that start from the same text, which is
harmless, because client ids need to be unique only within one document. Two different
texts with the same 53-bit id in one note would corrupt it. That takes two different
first texts for one note on two devices plus a 53-bit collision, about 1 in 9 * 10^15 per
pair: accepted, and named in the open questions.

### Lineage

The lineage (core-api.md, `DocSnapshot.lineage`) names one local Yjs history of a note.
It is a random UUID, minted when the core creates a local history, stored with the
document in private state, never synced. It changes only when the core replaces its
local document instead of merging into it:

| Event | Lineage |
|---|---|
| Import, `create_note`, rebuild of a document from its file | new |
| Remote updates, outside changes, repairs, link rewrites | unchanged |
| Attaching to sync, rule R0 (same genesis: histories merged) | unchanged |
| Attaching to sync, rules R1 to R3 (the shared document is taken) | new |
| This note merged into another (it was the loser) | sessions move to the keeper's document and lineage |
| A new leader worker on the web loads the document from private state | unchanged |

An editor that receives `Reset` with the lineage it has keeps its `Y.Doc` and resyncs by
state vector; with another lineage it replaces its `Y.Doc` (E41).

## Text on disk

### Decoding and encoding

A `.md` file's bytes become canonical text and an envelope:

1. A leading UTF-8 BOM (`EF BB BF`) is removed and recorded.
2. The rest must be valid UTF-8. If it is not, the note is held as bytes: read-only,
   no genesis, synced like an attachment, with a `Warning` (`notEditable`). When an
   outside change makes it valid UTF-8, that text becomes its genesis (E22).
3. Each line break, `\r\n`, a lone `\r` or `\n`, becomes `\n`. The envelope records the
   most common ending (ties: `\n`, then `\r\n`, then `\r`) and the index of each break
   that differs from it. A file with no line break records `\n`.
4. Nothing else changes: no Unicode normalization, no trimming, no added or removed final
   newline. A final `\n` in the file is a final `\n` in the text.

Encoding is the reverse. When the text changed, each line break of the new text takes its
ending from the old file through a line diff of the old and new texts: a line that is
unchanged keeps its ending; in a replaced block, the k-th new line takes the ending of the
k-th old line; any further new line takes the most common ending. Then the BOM is added
back if there was one.

`encode(decode(bytes)) == bytes` for every file the core can decode, and the core never
writes a file whose text did not change. A change only to line endings or the BOM made
outside the app changes the envelope and makes no edit (E21).

The envelope is local to a device and never synced. A note that reaches a device by sync
is written with `\n` and no BOM, as Obsidian writes new files.

## Changes made outside the app

### What the core keeps for each note

| Record | Holds |
|---|---|
| Disk record | The file's `FileStat` (size, modified time, the version token and file identity core-api.md adds), the SHA-256 of its bytes, its envelope |
| Base | The note document's full state, as one update v1, at the last moment its text matched the file. Its text is the base text |
| Dirty flag | Set by any transaction after the base; cleared when a new base is taken |

The base is the document as of the last read or write of the file. It is the common
ancestor of the file and the document when the two have moved apart.

### Detecting a change

The core looks at a file when a watch event names it, when a scan finds its stat
different from the disk record, and when a write with `WriteCondition::Unchanged(stat)`
fails with `StorageError::Changed`. Watch events for one path are coalesced for 300 ms of
quiet before the read, so an editor that saves in several writes is read once.

### Merging a change

Given the file's new bytes:

1. If their SHA-256 equals the disk record's, only the stat changed. Record it. Stop.
2. Decode. If the bytes are not UTF-8, the note is held as bytes and is read-only until
   they are UTF-8 again (see [Decoding and encoding](#decoding-and-encoding)); its document
   is kept, and the next UTF-8 version is merged into it as an outside change. Stop. Never
   overwrite the file.
3. If the new text equals the document's current text, record the new disk record and a
   new base (the document's state), and clear the dirty flag. Stop. This is the case of
   the core's own write seen again (E24) and of a write cut off by a crash (E25).
4. If the document is not dirty, its text is the base text. Diff the current text to the
   new text and apply the operations to the document in one transaction with origin
   `"disk"` (E18).
5. Otherwise the document has edits the file does not have. Make a scratch `Doc` with a
   fresh client id and apply the base update to it. Check that its text, encoded with the
   old envelope, has the disk record's SHA-256. Diff the base text to the new text, apply
   the operations to the scratch document, and apply
   `scratch.transact().encode_diff_v1(&base_state_vector)` to the note document with
   origin `"disk"` (E19). Yjs integrates the outside change as if it were concurrent with
   the unflushed edits: both survive, and where both inserted at one place, the order
   follows the client ids (E20).
6. Record the new disk record and a new base whose text is the file's: after step 4, the
   document's state (and the dirty flag is cleared); after step 5, the scratch document's
   state, which the document now contains. After step 5 the document is still dirty, so
   the file is written next (below), with the merged text.

If the base cannot be read or does not match the disk record (private state damaged),
step 5 falls back to keeping the document as it is and writing the file's text as a
conflict copy next to it, with a `Warning`.

Every outside change becomes an edit in the note document, whether or not the note is
open, because sync carries only the documents.

`write_file` onto the path of a note goes through the same steps with its bytes as the
new file and origin `"local"` or `"agent"` (E23).

### The diff

| Question | Answer |
|---|---|
| Input | The old and the new canonical text, both `\n`-only Rust strings |
| First | Remove the common prefix and suffix, on grapheme cluster boundaries |
| Lines | `similar::TextDiff::configure().algorithm(Algorithm::Histogram).diff_lines(old, new)` on the middle. Each line keeps its `\n` |
| Inside a replaced block | When both sides are at most 2,000 grapheme clusters: `diff_graphemes` with `Algorithm::Myers` (feature `unicode`). Otherwise the whole block is one removal and one insertion |
| Pure insertions and deletions | One operation each |
| Output | Adjacent operations of one kind are joined. They are applied in order with a running UTF-16 position: an equal run advances it, a removal calls `Text::remove_range(txn, pos, len16)`, an insertion calls `Text::insert(txn, pos, s)` and advances it |
| Units | UTF-16 code units, counted with `str::encode_utf16().count()`. Grapheme boundaries are character boundaries, so no position falls inside a surrogate pair. `yrs` would turn both halves of a split pair into U+FFFD, as Yjs does |
| Determinism | No time limit (`deadline` is not set), so the same two texts give the same operations on every device and in tests. The size limit bounds the work, and `similar`'s `wasm32_web_time` feature is not needed |
| Transactions | One `TransactionMut` per change, so the editor gets one update and one `NoteChanged` event |

Why not replace the whole text: every character would get a new item, concurrent edits
inside the old text would lose their place, undo stacks would point at deleted items, and
the document would grow by the note's size on every save. Why lines first: Markdown
changes are line-shaped, unchanged lines keep their items (so concurrent edits in them
merge cleanly), and the fine stage runs only on short blocks. Why grapheme clusters and
not characters: an edit never splits what the user sees as one character.

### Writing the file

After `VaultOptions::write_debounce_ms` without edits, on `close`, and after a merge in
step 5:

1. If the text, encoded with the envelope, has the disk record's SHA-256, write nothing.
2. Encode it with the envelope.
3. `Storage::write(path, bytes, WriteCondition::Unchanged(disk_record.stat))`. On
   `StorageError::Changed`, merge the outside change first, then write again.
4. In one private-state transaction: the new disk record, a new base
   (`encode_state_as_update_v1(&StateVector::default())`), an empty tail, dirty cleared.

On the web, where P0-S1 keeps the files in the same SQLite database as the private state,
steps 3 and 4 are one transaction. Natively there is a window between them; step 3 of
[Merging a change](#merging-a-change) closes it after a crash (E25).

## The genesis rule

### Creator and joiners

A vault on a device is provisional until the device attaches it to sync. A vault that is
never synced stays provisional, which costs nothing.

1. **The creator** is the first device to attach the vault to sync. It uploads its vault
   document and its note documents as they are. Its ids become the shared ids.
2. **A joiner** is a device that attaches a vault it already holds to a vault that is
   already synced (or a device that lost its private state and attaches again). It never
   uploads its provisional vault document. It downloads the shared vault document and the
   note documents it needs, then maps its files onto them as below, in one shared
   vault-document transaction with origin `"sync"`. Its provisional vault document is then
   dropped, its local `VaultId` is replaced by the shared one, and replaced ids are kept as
   local aliases. While it attaches, the joiner first applies everything open editors have
   sent, then holds their sessions read-only until it is done, so that no edit is made
   against a document it is about to replace.
3. **After attaching**, a note's history is created by the device that creates the note,
   with a content-addressed genesis, so that two devices creating a note from the same
   text create the same history.

Matching is done by the joiner on the decrypted vault document. The server never sees
paths, names, ids or genesis ids, and never decides a match.

### Matching

1. Scan the local storage, so that the provisional state is current.
2. Match each local file to the visible shared file at the same path (exact, then by key).
3. Among the files still unmatched on both sides, match a local note to a shared note
   with the same non-null genesis when each is the only one with it on its side. This
   finds a note renamed on one side before attaching (E32). The joiner then writes its
   own `name` and `parent` onto the shared entry, as a rename.
4. Match folders by path. Local folders not found are created.
5. Local files still unmatched are added as new shared entries with their own ids. Shared
   files not matched are written to local storage.
6. A note the joiner deleted while provisional is matched to a shared note by the path it
   had and its genesis. If that shared note's document holds nothing but its genesis, the
   joiner trashes it in the shared vault (E33). If the shared note was edited, the delete
   is dropped: an edit wins over a concurrent delete.
7. For each matched note, apply the first rule that fits:

| Rule | When | What the joiner does | Lineage |
|---|---|---|---|
| R0 | Local and shared `genesis` equal and not null | Keep the local document; apply the shared state to it and upload the local items the shared one lacks. The histories merge as concurrent edits (E27, E28) | kept |
| R1 | Local text equals shared text | Take the shared document. Nothing to diff (E29) | new |
| R2 | The joiner's first text for the note equals the shared note's current text, compared as `genesis_id(shared text)` against the local genesis id (a null genesis stands for the empty text) | Take the shared document and diff the local text into it as one edit with origin `"sync"`. Its changes have the shared text as their base (E30) | new |
| R3 | Otherwise | Take the shared document at the path, and create a new note `stem (conflict YYYY-MM-DD).md` holding the local text, with a `Warning` (`conflictCopy`) (E31) | new |

Attachments: equal `hash` takes the shared entry; otherwise the shared one stays and the
local file becomes a conflict copy.

Joining is resumable. Its progress is a private-state record, and every step is decided
by paths, genesis ids and texts, so running it again from the start after a crash gives
the same result.

### Why the literal two-way diff is not enough

The plan states the rule as "every other device diffs its local file in as an edit". Read
literally, as a diff from the shared text to the local text, it loses the shared side's
changes whenever both sides edited before attaching. A imports `Hello world\n` and makes
it `Hello brave world\n`; B imports the same file and makes it `Hello world!\n`. B's
two-way diff against the shared text removes `brave ` (checked: the result is
`"Hello world!\n"`). R0 merges both (checked: `"Hello brave world!\n"`). The two-way diff
is correct only when the shared text is the joiner's base, which is rule R2, and an empty
diff, which is rule R1.

### When a `FileId` is replaced

1. **In bulk, when a device attaches to a synced vault.** Each local file matched in steps
   2 or 3 takes the shared id. These local ids were never uploaded. The joiner keeps a
   local alias from each old id to the new one.
2. **At any later time, when two files created at one path are merged** (the view's merge
   rule): the same daily note created offline on two devices (E5), or the same
   attachment added on two. The loser's id may already be uploaded. Its tombstone
   (`state: "merged"`, `into`) is the synced alias, so every device resolves it.

Never otherwise. Each replacement sends `FileIdReplaced { old, new }` and a `Reset` to
sessions of the old id. Every API call that takes a `FileId` resolves it first through the
local aliases, then through `into` links, and fails with `NotFound` only when neither
finds a live or trashed entry (E17).

## Deletion and tombstones

| Case | Rule | Example |
|---|---|---|
| Delete, trash mode | `state: "trashed"`, `gone` set. Every device moves its local file into its own `.trash/` (Obsidian's folder; a clash there gets ` N`) | E6 |
| Delete, permanent | `state: "deleted"`, `gone` set. Every device removes its local file | |
| Delete outside the app | Written as `"trashed"`, so other devices keep a copy | E15 |
| Rename and delete at once | The delete wins: `state` is not touched by a rename. The trashed entry keeps the new name, which a restore uses | E6 |
| Edit and delete at once | The edit wins. A device whose note document has items past `gone` (some client is at a higher clock in its state vector than in `gone`) writes `state: "live"` with a `Warning` (`resurrected`). Any device may do it; the value is the same | E7 |
| Attachment changed and deleted at once | The change wins: a `hash` different from `gone` brings it back | |
| A device receives a delete while its file has an outside change not yet merged | It merges the change first. That change is past `gone`, so the note comes back | |
| Restore from trash | `state: "live"`; the file moves back; clash rules apply | |
| Folder delete and a new file in it at once | The new file stays; the folder shows again (view step 3) | E12 |

Before removing or trashing a file because of a remote delete, a device checks that the
file's SHA-256 still matches its disk record.

In v1 tombstones are never removed from the vault document, and a device keeps the note
document of a trashed note so that it can be restored. A device may drop the document of
a permanently deleted note; if the note comes back, it downloads the document again,
so P4-02 keeps the history of tombstoned notes. Purging tombstones needs every device to
have seen them, which P4-02 can tell (open questions).

## Attachments

Every file whose extension is not `md` (compared without case) is an attachment.

1. An attachment has a file entry with `kind: "attachment"`, `hash`, `hbase` and `size`,
   and no Yjs document. Renames, moves, deletes, folders and clashes follow the same rules
   as notes.
2. A change to its content, inside or outside the app, writes `hash` (SHA-256, streamed
   for large files), `hbase` (the hash it replaced) and `size`.
3. Concurrent changes: `hash` settles on one writer. The device whose write lost knows it
   from its own journal (`hash` differs from the one it wrote, and the winner's `hbase`
   is not its hash, so the winner had not seen its version). It writes its bytes as a new
   attachment `stem (conflict YYYY-MM-DD).ext`. Only it holds those bytes for certain, so
   only it does this (E34).
4. Two attachments added at one path with the same hash are merged (E35).
5. How the bytes travel is P4-09's. P4-02 must not use the plain SHA-256 to address blobs
   on the server, where it would let the server confirm a guessed file.

## Links and renames (P1-08a)

The text of a link is note text. Rewriting links is an edit to other notes' documents,
which sync carries separately from the rename in the vault document. The rules keep any
text edit from being made by two devices:

1. **L1.** Links are rewritten only by the device where the user renamed or moved the
   file or folder, at that moment, as edits with origin `"local"`: one transaction per
   rewritten note. The vault-document write records them in `rw`: for each rewritten note,
   the core's client id in that note's document and the clock it reached. The device also
   keeps a private journal: for each rewritten span, the ids of the characters it inserted.
2. **L2.** A device never rewrites links because of a rename it received. If it did, two
   devices would insert the same new name and the link would read `[[BarBar]]`.
3. **L3.** When a device's rename does not stick, the device fixes the spans in its own
   journal, and only those:
   - **Lost to a concurrent rename**: the field it wrote now holds another value, and the
     entry's `base` is lower than its own `rev` (the winner did not see its write). It
     waits until each note listed in the winner's `rw` has reached the clock given there,
     so that it can see the winner's rewrites. Then, in each of its spans: if the span also
     holds the winner's new name, it deletes its own inserted characters; if not, it
     replaces its own characters with the winner's name (E37).
   - **Renamed by a repair** (`by: "repair"`, a clash suffix): repairs never rewrite links,
     so it replaces its own characters with the repaired name (E38).
   - **Renamed later by a user who saw its rename** (`by: "user"`, `base` not lower than
     its `rev`): nothing. That device rewrote the links it knew.
   - A span whose text is no longer exactly its own inserted characters (the user edited
     the link) is left alone.
4. **L4.** A link written to the old name on another device while the rename happened is
   not rewritten by anyone. It shows as unresolved, as it would in Obsidian, and the index
   (P1-04a) reports it (E39).

The journal is kept for 90 days after the rename reached the server (P4-02 can say when).
Three or more concurrent renames of one note, each rewriting the same link, are fixed only
on a best-effort basis: the link can end with two names or none, and the index reports it
as unresolved.

A rename with link rewrites touches several documents, which no single Yjs transaction
covers. P1-08a writes the plan of the rename to private state before the first write and
finishes it after a crash.

Obsidian running on the same folder (desktop) rewrites links for renames made in
Obsidian. The core sees those as outside changes: a move matched by identity, and edits to
the linking notes. Nothing is rewritten twice.

## Undo (P1-05a)

1. Undo lives in the editor: a `yjs` `Y.UndoManager` on the editor's `Y.Text`, driven by
   `yUndoManagerKeymap` from `y-codemirror.next`, given priority over CodeMirror's own
   history (as in P0-S4). It tracks the editor's own transactions (the binding's
   `YSyncConfig` origin).
2. `Y.UndoManager` tracks transactions with a `null` origin by default
   (`trackedOrigins = new Set([null])` in `yjs` 13.6). The editor must apply every update
   from the core with its own non-null origin, `Y.applyUpdate(doc, update, CORE)`. An
   update applied with no origin would become undoable by this editor.
3. Everything the core sends is therefore off the stack: other tabs, outside changes,
   sync, repairs, link rewrites, accepted agent edits. Undo removes only text this editor
   inserted and puts back only text this editor deleted (E40). Undoing a delete inserts new
   items with the old text, so the core's GC of deleted text does not affect undo.
4. A `Reset` with the same lineage keeps the editor's `Y.Doc`, so its undo stack survives.
   With a new lineage the `Y.Doc` and its stack are replaced (E41).
5. The core runs no `yrs::UndoManager` in v1. A rename is undone by renaming back. If a
   later row needs one (P3-06a, P3-09), it passes `undo::Options { timestamp, .. }` from
   `Env`: `UndoManager::new` and `Options::default` are not built for `wasm32`.
6. An accepted agent edit, applied by the core with origin `"agent"`, cannot be undone with
   the editor's undo. P3-09 decides whether accepted edits go through the editor instead.

## What is stored where

### Places

| Data | Where | Synced | Source of truth for |
|---|---|---|---|
| `.md` files and attachments | The vault folder (`VaultConfig.files`): a real folder natively, OPFS SQLite rows on the web (P0-S1) | as note documents and blobs | What a note says and what Obsidian sees |
| Vault document: base update plus a tail of updates | Private state (`VaultConfig.state`), keyed by `VaultId`, outside the vault folder | yes | Ids, names, folders, tombstones |
| Per note: lineage, base update, tail of updates, dirty flag | Private state | the updates are | History and merging |
| Per file: local path, disk record (stat, version token, identity, SHA-256, envelope) | Private state | no | What this device last read or wrote |
| Local aliases, the link-rewrite journal, pending multi-document operations, join progress | Private state | no | |
| Loaded documents, sessions, the view | Memory | no | |

Nothing is written into the vault folder but the user's files: no `.robsidian/`, no id in
a file, nothing in `.obsidian/`. A folder synced by Dropbox, iCloud or git would otherwise
carry one device's private state to another and fork it.

Losing the private state loses history, not text. The core opens the folder as a new
vault; on a synced vault that is a join, and rules R0 to R3 apply. On the web the files
are in OPFS too, so clearing site data loses both, and the export (P1-15b) is the backup.

### Order of writes

1. Each committed transaction on a document appends its update, as an
   `observe_update_v1` callback receives it, to the document's tail, batched as P1-15a
   decides (P0-S1 measured 2.4 ms per commit).
2. The file is written after the debounce, as in [Writing the file](#writing-the-file).
3. On open, each note is checked against its disk record: same stat and not dirty,
   nothing to do; same stat and dirty, write the file; different stat, merge as an outside
   change. The document is the base plus the tail, applied in order (E26).

### Compaction and garbage collection

1. A document's tail is folded into its base at each file write, and when the tail passes
   500 updates or 1 MiB, by encoding the whole state again.
2. Yjs GC is on: deleted text is dropped at commit. What stays per deleted run is an id
   and a length.
3. A synced document is never started again from its current text to make it smaller.
   Devices that are behind hold items that point at the old ids, and a fresh start would
   double their text. P4-02 snapshots are merged updates (`merge_updates_v1`) of the same
   history.
4. GC is a local setting: a replica with GC off merges with replicas with GC on, but does
   not get text deleted before it saw it. Note history (P5-07a) can therefore choose
   `skip_gc: true` on one device, or keep text versions, without changing this note.
5. Each client id ever used stays in the document's state vector, about 10 bytes each. A
   new client per load per device, plus one per editor session, adds up over years of
   daily edits. P1-16b measures it; the open questions list a fix.

## Worked examples

Names used below: devices A and B. In the vault document, A's session client is 101
and B's is 202, so where both write one field at once, B's value wins. In note documents,
A's client is 11 and B's is 22, and where both insert at one place, A's text comes first.
`f:x` is a `FileId`, `d:x` a `FolderId`, `g(t)` the genesis id of `t`. Unless a case says
otherwise, A and B start with the same synced state, work offline, and then exchange all
updates. The results marked "checked" were run against `yrs` 0.28.2 and `similar` 3.2.1 in
a throwaway program.

### Path map

**E1. Create a note in a new folder.**
Before: an empty vault on A, highest `rev` 0.
Operation: `create_note("Inbox/Idea.md", "# Idea\n")`.
After: one vault transaction inserts `d:in {name "Inbox", parent "", state live, rev 1,
base 0, by user}` and `f:id {kind note, name "Idea.md", parent d:in, state live, genesis
g("# Idea\n"), rev 1, base 0, by user}`. The note document applies `genesis("# Idea\n")`:
one item, client `g("# Idea\n")`, clocks 0 to 6. The file `Inbox/Idea.md` holds the 7
bytes `# Idea\n`. Events: a folder-created event, `EntryCreated` with origin `Local`.

**E2. Concurrent renames of one note.**
Before: `f:n {name "Foo.md", rev 4}`.
Operations: A renames it to `Bar.md` (`rev 5, base 4`); B renames it to `Baz.md` (`rev 5,
base 4`).
After: `name` is `Baz.md` on both (202 > 101; checked). A moves its file from `Bar.md`
to `Baz.md` and sends `EntryRenamed {from "Bar.md", to "Baz.md", origin Sync}`.

**E3. Rename and move of one note at once.**
Before: `f:n {name "Foo.md", parent ""}`, folder `d:ar "Archive"`.
Operations: A renames it to `Qux.md`; B moves it to `d:ar`.
After: `{name "Qux.md", parent d:ar}`: the file is `Archive/Qux.md` on both. The two
writes are different keys, so both stick (checked).

**E4. Two notes take one path.**
Before: `f:a {name "Plan.md", rev 3, base 0}`, highest `rev` 8 on B, 6 on A.
Operations: A creates `Roadmap.md` (`f:r {rev 7, base 0, genesis g("# Roadmap\n")}`). B
renames `f:a` to `Roadmap.md` (`rev 9, base 3`).
After: both are visible at `Roadmap.md`. The keeper is the smaller `(rev, id)`: `f:r`.
`f:a` is not eligible for a merge (`base` 3, and another genesis), so a repair writes
`f:a {name "Roadmap 1.md", rev 10, base 9, by repair}`. Files: `Roadmap.md` (A's new note)
and `Roadmap 1.md` (the old Plan). Both devices compute the same repair; the second write
is equal and changes nothing visible. Each device sends `EntryRenamed` for `f:a` and a
`Warning` (`collisionRenamed`).

**E5. The same daily note created on two devices.**
Before: the folder `Daily` exists; the daily template fills to
`T = "# 2026-12-02\n\n## Log\n\n## Tasks\n"`.
Operations: A and B each create `Daily/2026-12-02.md` from `T` (`f:da` on A, `f:db` on B,
both `genesis g(T)`, `base 0`). A types `- call Ana\n` after `## Log\n`. B appends
`- [ ] buy milk\n`.
After: the two clash. Same non-null genesis and both `base 0`: merged. Keeper `f:da`
(smaller `(rev, id)`, assumed). A device holding both documents applies `f:db`'s state to
`f:da`'s document: the text is `"# 2026-12-02\n\n## Log\n- call Ana\n\n## Tasks\n- [ ] buy milk\n"`
(checked; applying it twice gives the same). `f:db {state merged, into f:da}`. B sends
`FileIdReplaced {old f:db, new f:da}`, and B's editor on `f:db` gets `Reset` with the
keeper's lineage. One file on each device. Without the shared genesis the merged text
would hold `T` twice.

**E6. Rename and delete at once.**
Before: `f:x {name "Old.md", state live}`, text `Draft\n`.
Operations: A renames it to `New.md`. B deletes it in trash mode: `{state trashed, gone
<B's state vector of f:x>}`, and moves its file to `.trash/Old.md`.
After: `{name "New.md", state trashed}`. A has no edits past `gone`, so the delete stands:
A moves `New.md` to `.trash/New.md` and sends `EntryDeleted {origin Sync}`. A restore on
either device brings it back as `New.md`.

**E7. Edit and delete at once.**
Before: `f:x {name "Draft.md"}` with text `Draft\n`; its state vector is
`{g("Draft\n"): 6}`.
Operations: B deletes it (`gone {g: 6}`). A appends `more\n` (client 11, clocks 0 to 4).
After: A's document has client 11 at clock 5, past `gone` (checked). A writes `{state
live, by repair}` and sends a `Warning` (`resurrected`). B receives A's text update and
the new state, and writes `Draft.md` back with `Draft\nmore\n` from its kept document. If B
had already dropped the document, it downloads it again.

**E8. Folder rename while a note is created in it.**
Before: `d:w {name "Work"}`, `f:a {name "a.md", parent d:w}`.
Operations: A renames the folder to `Job`: one write, `d:w {name "Job"}`. B creates
`Work/meeting.md`, which resolves `Work` to `d:w`: `f:m {parent d:w}`.
After: `Job/a.md` and `Job/meeting.md` on both. With path strings, `meeting.md` would have
stayed in a new `Work/` folder.

**E9. Folder rename while a note in it is renamed.**
Before: as in E8.
Operations: A renames the folder to `Job`; B renames `Work/a.md` to `Work/b.md`.
After: `Job/b.md`. The writes are on two entries.

**E10. Folder moves that form a cycle.**
Before: `d:x {name "X", parent ""}`, `d:y {name "Y", parent ""}`.
Operations: A moves `Y` into `X`: `d:y {parent d:x, rev 10}`. B moves `X` into `Y`:
`d:x {parent d:y, rev 11}`.
After: the parents form a loop. The member with the greatest `(rev, id)` is `d:x`, so a
repair writes `d:x {parent "", rev 12, base 11, by repair}`. Both devices have `X/Y/`. B,
which had `Y/X/`, moves `X` to the root and then `Y` into it.

**E11. The same folder created on two devices.**
Before: no `Projects` folder.
Operations: A creates `Projects/a.md` (`d:pa`, `rev 5`); B creates `Projects/b.md`
(`d:pb`, `rev 6`).
After: two visible folders named `Projects` clash. Folders always merge: `d:pb {state
merged, into d:pa}`. `f:b` keeps `parent d:pb` and shows under `d:pa`: `Projects/a.md`
and `Projects/b.md` on both. A later move of `f:b` by B is not undone, because no repair
rewrote it.

**E12. Folder delete while a note is created in it.**
Before: `d:w "Work"` with `f:a`.
Operations: A deletes the folder: `d:w {state deleted}`, `f:a {state trashed}`. B creates
`Work/new.md` (`f:n {parent d:w}`).
After: `d:w` is deleted but has a live child, so it shows. Both devices have
`Work/new.md`; `a.md` is in each trash. A sends a folder-created event with origin
`Sync`.

**E13. Names that differ only in case.**
Before: on Linux (case-sensitive storage), a vault with `Foo.md` and `foo.md`.
Operations: (a) Linux imports it. (b) Later a Mac attaches to the synced vault.
After (a): both are imported unchanged: `f:1 {name "Foo.md", rev 1}`, `f:2 {name "foo.md",
rev 1}`. Linux storage can hold both, so no repair.
After (b): the Mac's storage ignores case, so the two clash there. Keeper `f:1` (smaller
id at equal `rev`); the Mac writes `f:2 {name "foo 1.md", by repair}`. Linux renames its
file to match.

**E14. Case-only rename outside the app.**
Before: on a Mac, `f:x {name "foo.md"}`.
Operation: the user renames it to `Foo.md` in Finder.
After: the watch event (or a scan) shows `Foo.md` with the same key and the same file
identity as `f:x`: `f:x {name "Foo.md", by user}`, `EntryRenamed {origin Disk}`. Not a
delete and a create.

**E15. A move outside the app.**
Before: on A, `f:a {name "a.md", parent ""}`; the app is closed.
Operation: the user moves `a.md` into `Archive/` in a file manager.
After: the scan on open finds `a.md` gone and `Archive/a.md` new, with the same file
identity (or, without identity, the same SHA-256 and no other file with it). It writes a
folder entry `d:ar "Archive"` if there is none and `f:a {parent d:ar}`. If two identical
files moved and there is no identity, they are a delete (as `"trashed"`) plus a create
with new ids.

**E16. Mass disappearance.**
Before: a 5,000-note vault on an external drive.
Operation: the drive is unmounted while the app runs; a rescan finds 0 files.
After: more than 50 files and more than 20% would be deleted, so nothing is written. A
`Warning` (`massDeleteHeld`) is sent and the UI asks. Without the guard, every synced
device would trash the vault.

**E17. An old id after a merge.**
Before: after E5, on B, the editor still holds `f:db`.
Operation: `read_text(f:db)`.
After: `f:db` is `{state merged, into f:da}`, so the call reads `f:da` and returns the
merged text. On a device that attached in bulk, the local alias table answers the same
way for its old ids.

### Outside changes

**E18. An outside change with nothing pending.**
Before: the file and the base are `Tea 🍵 time\n`; the document is not dirty.
Operation: another editor saves `Tea 🍵🍪 time\nok\n`.
After: the diff gives `insert(6, "🍪")` and `insert(14, "ok\n")` in UTF-16 units (checked;
`🍵` counts 2). In UTF-8 bytes the positions would be 8 and 16. One transaction with origin
`"disk"`; `NoteChanged {origin Disk}`; a new base.

**E19. An outside change while in-app edits are not yet written.**
Before: the base text is `Hello world\nSecond line\n`. The editor has inserted `dear ` at 6,
so the document is `Hello dear world\nSecond line\n`, dirty, not yet written.
Operation: another editor saves `Hello World!\nSecond line\n`.
After: on a scratch copy of the base, the diff gives `remove_range(6, 1)`,
`insert(6, "W")`, `insert(11, "!")`. Applied to the document as an update, the text is
`Hello dear World!\nSecond line\n` (checked). The core then writes that to the file. A
two-way diff from the document's text would have given `Hello World!\nSecond line\n` and
lost `dear ` (checked).

**E20. An outside change and an in-app edit at one place.**
Before: the base text is `Hello\n`. The editor has inserted ` there` at 5 (client 44 in
the check), not yet written.
Operation: another editor saves `Hello!\n` (the scratch client was 55).
After: both insertions follow `o`. The lower client comes first: `Hello there!\n`
(checked). With other client ids the order could be `Hello! there\n`; either way, both
texts are there once.

**E21. Line endings, BOM and the final newline.**
- (a) Bytes `a\r\nb\r\n`: text `a\nb\n`, envelope `{bom: no, eol: CRLF}`. Appending `c\n`
  writes `a\r\nb\r\nc\r\n`.
- (b) Bytes `a\r\nb\nc\r\n`: text `a\nb\nc\n`, envelope `{eol: CRLF, except break 1: LF}`.
  Changing `b` to `B` writes `a\r\nB\nc\r\n`: the replaced line takes the old line's ending.
  Adding a line `d` after `c` writes `d\r\n`, the most common ending.
- (c) Bytes `EF BB BF # T\n`: text `# T\n`, envelope `{bom: yes}`. Any write keeps the BOM.
- (d) Bytes `a\nb` (no final newline): text `a\nb`. Appending `c` writes `a\nbc`; no newline
  is added.
- (e) Another tool converts (a) to `a\nb\n`: the text is unchanged, so there is no edit and
  no write; the envelope becomes `{eol: LF}`.

**E22. A file that is not UTF-8.**
Before: `old.md` holds the bytes `63 61 66 E9 0A` (`café\n` in Latin-1).
Operation: the core finds it.
After: `f:o {kind note, genesis null}`, held as bytes with a SHA-256, read-only, and a
`Warning` (`notEditable`). The core never writes it. If another tool later saves it as UTF-8
`café\n`, the entry gets `genesis g("café\n")` and a document.

**E23. `write_file` onto an open note.**
Before: as in E19 (`dear ` not yet written).
Operation: `write_file("x.md", "Hello World!\nSecond line\n", overwrite: true)`.
After: as in E19, with origin `"local"`: `Hello dear World!\nSecond line\n`. The call does
not replace the note's history, and the open editor keeps its text.

**E24. The echo of the core's own write.**
Before: the core has written `v2` (hash `h2`) and recorded the stat `s2`.
Operation: the watcher reports the change.
After: the stat equals `s2`, so nothing happens. If the stat differs (a file system that
rounds times) and the hash is `h2`, only the stat is recorded. No edit, no event.

**E25. A crash between the file write and the record.**
Before: the base and the file are `a\n`; the document is `a\nb\n` (its tail is in private
state).
Operation: the flush writes `a\nb\n` to the file and the process dies before the record is
saved.
After, on the next open: the stat differs from the record; the file's text equals the
document's text (step 3), so the core records the stat, the hash and a new base. No edit.
If the process had died before the file write, the stat would match, the document would be
dirty, and the core would write the file.

**E26. A restart replays the base and the tail.**
Before: base `B0` with text `x\n`; tail `[u1, u2]`, where `u1` is `insert(1, "y")` and
`u2` is `insert(2, "z")`; the file holds `x\n` and matches the disk record; dirty.
Operation: the core opens the vault.
After: the document is `B0` with `u1` and `u2` applied: `xyz\n`. The stat matches and the
document is dirty, so the core writes `xyz\n`, folds the tail into a new base and empties
the tail. Had the file changed too, the core would merge it against `B0` as in E19.

### Attaching to sync

**E27. The same vault on two devices, no edits.**
Before: A and B each imported the same Obsidian vault while offline. On both, `Plan.md`
holds `# Plan\n- one\n`; A has `f:a1`, B has `f:b1`, both `genesis g(...)` =
1921648015257371.
Operations: A attaches as the creator. B attaches as a joiner.
After: B matches `Plan.md` by path. The genesis ids are equal: R0. B's document already
holds every shared item, and B uploads nothing for this note. B records the alias
`f:b1 -> f:a1` and sends `FileIdReplaced`; its lineage, and its open editor, stay. The text
is `# Plan\n- one\n` on both, once.

**E28. The same vault, both edited one note before attaching.**
Before: as in E27 with `Hello world\n` (same genesis on both). A made it
`Hello brave world\n`; B made it `Hello world!\n`.
Operations: A attaches; B attaches.
After: R0. B applies the shared state to its document and uploads its own item. Both have
`Hello brave world!\n` (checked).

**E29. The joiner's text equals the shared text.**
Before: A imported `v1` and edited it to `v2`; Dropbox carried `v2` to B before B imported,
so B's genesis is `g(v2)` and A's is `g(v1)`. Neither changed it since.
Operation: B attaches.
After: R1. B replaces its document with the shared one (new lineage; an open editor gets
`Reset` and reloads). No edit. The file's bytes do not change.

**E30. The joiner started from the shared text.**
Before: as in E29, but B then edited `v2` to `v2 + x`. The shared text is still `v2`.
Operation: B attaches.
After: R2: B's genesis is `g(v2)`, which equals `genesis_id(shared text)`. B takes the
shared document and diffs `v2` to `v2 + x` into it as one edit. The shared text is
`v2 + x`. If A had changed the shared text again in the meantime, R2 would not apply, and
R3 would.

**E31. No common base.**
Before: A imported `Plan.md` as `v1` and edited it to `v1a` (shared). B's copy had been
edited in Obsidian to `v1b` before B imported it (genesis `g(v1b)`).
Operation: B attaches on 2 December 2026.
After: R3. B takes the shared document at `Plan.md` (its file now holds `v1a`) and creates
`Plan (conflict 2026-12-02).md` holding `v1b`, a new note with its own id and genesis,
uploaded by B. `Warning` (`conflictCopy`). Nothing is lost and nothing is doubled.

**E32. A note renamed on one side before attaching.**
Before: shared `f:a {name "Ideas.md", genesis g1}`. B imported the same file and renamed it
to `Ideas 2025.md` while provisional (its document still has genesis `g1`; no other note has
`g1` on either side).
Operation: B attaches.
After: no path match; step 3 matches by genesis. R0 merges the documents. B writes its own
name onto the shared entry as a rename: `f:a {name "Ideas 2025.md", by user}`. One note,
not two.

**E33. A note deleted on one side before attaching.**
Before: shared `f:o {name "Old.md", genesis g2}`, whose document holds only its genesis. B
deleted its copy (genesis `g2`) while provisional.
Operation: B attaches.
After: step 6: the shared document has nothing past its genesis, so B writes `f:o {state
trashed}`. Had A edited `Old.md`, B's delete would be dropped and `Old.md` would appear on
B.

### Attachments

**E34. An attachment changed on two devices.**
Before: `f:p {name "plot.png", hash h0}`.
Operations: A saves a new version (`hash h1, hbase h0`); B saves another (`hash h2, hbase
h0`).
After: `hash h2` (202 wins). A sees that `hash` is not the `h1` it wrote and that the
winner's `hbase` is `h0`, not `h1`, so the winner had not seen A's version. A creates
`plot (conflict 2026-12-02).png` with its bytes (`h1`). B does nothing.

**E35. The same attachment added on two devices.**
Before: no `img.png`.
Operations: A and B each add `img.png` with the same bytes (`hash h1`, `base 0`).
After: they clash, same hash, both `base 0`: merged, `f:b {state merged, into f:a}`. With
different bytes, B's would become `img 1.png` (or A's, by `(rev, id)`).

### Links

**E36. A rename that rewrites links.**
Before: `f:n {name "Foo.md", rev 4}`; note `X` holds `See [[Foo]].\n`.
Operation: A renames `f:n` to `Bar.md` with `update_links`.
After: in `X`'s document, one transaction: `remove_range(6, 3)`, `insert(6, "Bar")`, made
by A's client 11 at clocks 0 to 2. In the vault document: `f:n {name "Bar.md", rev 5, base
4, by user, rw {X: [11, 3]}}`. A's journal: span in `X` = ids `11:0..3`.

**E37. Concurrent renames that both rewrote one link.**
Before: as in E36. Note `Z` also holds `[[Foo]]`, but B has not received `Z` yet.
Operations: A renames to `Bar.md` and rewrites `X` and `Z`. B renames to `Baz.md` and
rewrites `X` (`rw {X: [22, 3]}`).
After the exchange: `name` is `Baz.md` (202 wins); `X` reads `See [[BarBaz]].\n` (checked);
`Z` reads `[[Bar]]`. A has lost (`base` 4 is lower than its `rev` 5). It waits until `X`
has client 22 at clock 3, then: in `X` the span also holds `Baz`, so A deletes its own
`Bar` (`See [[Baz]].\n`, checked); in `Z` the span holds only A's text, so A replaces it
with `Baz`. B does nothing. Without L3, `X` would stay broken; without L2, both devices
would rewrite again.

**E38. A clash repair moves a renamed note.**
Before: `f:b {name "Draft.md", rev 6}`; note `Y` holds `[[Draft]]`.
Operations: A creates `Roadmap.md` (`f:r`, `rev 7`). B renames `f:b` to `Roadmap.md` (`rev
9, base 6`) and rewrites `Y` to `[[Roadmap]]`.
After: the keeper is `f:r` (rev 7); a repair renames `f:b` to `Roadmap 1.md` (`by
repair`). B sees that its rename was moved by a repair, and replaces its own `Roadmap` in
`Y` with `Roadmap 1`: `[[Roadmap 1]]`. Without this, `Y` would link to A's new note.

**E39. A link to the old name, written during a rename.**
Before: `f:n {name "Foo.md"}`.
Operations: A renames it to `Bar.md` and rewrites the links it has. B writes a new note
with `[[Foo]]`.
After: B's `[[Foo]]` is not rewritten by anyone (L2, L4). It is an unresolved link on both
devices, reported by the index. If a note named `Foo.md` is created later, it resolves to
that note, as in Obsidian.

### Undo and sessions

**E40. Undo with other writers.**
Before: a note with `a\n`, open in tabs T1 and T2.
Operations: T1 types `x` after `a` (`ax\n`). T2 types `y\n` at the end (`ax\ny\n`). The
file is written. Another editor changes `a` to `A` in the file: the outside change gives
`Ax\ny\n`. Then T1 presses undo.
After: T1's `Y.UndoManager` holds only T1's insert of `x`: T2's update and the outside
change reached T1 from the core with T1's non-null `CORE` origin. Undo deletes `x`. Both
tabs show `A\ny\n`.

**E41. Lineage: resync or reset.**
- (a) On the web, the leader tab closes and another tab's worker takes over (P0-S1). It
  loads the document from private state; the lineage is the stored one. Editors receive
  `Reset` with the same lineage, apply the snapshot to their `Y.Doc`, and send back
  `encode_state_as_update(doc, snapshot.stateVector)`. Undo stacks are kept.
- (b) R1 or R3 while the note is open: the new document has a new lineage. The editor gets
  `Reset`, replaces its `Y.Doc` and loses its undo stack. It has no unsent edits, because
  the joiner applied them and held the session read-only before it replaced the document.
- (c) E5 on B: the editor of the loser `f:db` gets `Reset` with `f:da`'s lineage and
  replaces its `Y.Doc`. Anything it sent to `f:db` after the merge reaches `f:da` by the
  merge rule (any device applies the loser's newer items to the keeper).

## Changes this note asks of core-api.md

1. `NoteIdReplaced` (`FileIdReplaced`): replace "After a note's first upload its id never
   changes" with the two cases in [When a `FileId` is replaced](#when-a-fileid-is-replaced).
   The second can retire an id that was already uploaded.
2. `DocSnapshot.lineage`: define it as in [Lineage](#lineage): local, random, stored with
   the document, never synced, new only when the core replaces the document. Same lineage
   after R0 and after a leader change; new after R1 to R3; the keeper's after a merge.
3. Paths: "Rename of a folder is a rename of each entry under it" becomes one write on the
   folder entry. P1-08a still visits each entry under it to rewrite links. `FolderId` is
   internal and does not cross a boundary; folders cross as `VaultPath`.
4. Document sessions: replace "A note's text has one owner at a time: its Yjs document when
   one is loaded, the file otherwise" with: the note document is the text, ahead of the file
   by at most the write debounce, and an outside change is merged into it before a read
   returns.
5. Yjs client ids come from `Env::fill_random`, like `FileId`s; `Doc::new`,
   `ClientID::random` and `yrs::UndoManager::new` are not used in the core.
6. `Warning` codes this note uses: `collisionRenamed`, `conflictCopy`, `resurrected`,
   `notEditable`, `massDeleteHeld`.
7. Origins: repairs, merges and attaching to sync report `Sync`; `write_file` onto a note
   reports `Local` or `Agent`.
8. `create_note`: its text is the genesis, so two devices that create a note with the same
   text at the same path end with one note.
9. Open question 1 there is answered: private state lives outside the vault folder.
   Open question 2 is answered: ids stay random; it is the genesis that is
   content-addressed.

## Requirements on other rows

| Row | Needs from this note |
|---|---|
| P1-01a, P1-01b, P2-04 | `WriteCondition::Unchanged`; case-only renames on storage that ignores case; `StorageCaps::case_insensitive`; `FileStat` version token and file identity; watch coalescing; streamed SHA-256 for large attachments; cloud placeholders reported as present; one private-state transaction for a disk record, a base and an empty tail; on the web, files and private state in one SQLite transaction if they share a database |
| P1-04a | Link resolution through the view, case-insensitive as in Obsidian; unresolved links reported, including links left by L4 and by three-way renames |
| P1-05a | Apply core updates with a non-null origin; handle `Reset` by lineage; keep the `Y.Text` free of `\r` |
| P1-08a | L1 to L4, `rw`, the journal, crash-safe multi-document renames |
| P1-02c | Random edits, renames, moves, folder operations, deletes, outside changes, imports and joins across several replicas, checking I1 to I7 |
| P4-02 | Ids, names, genesis ids, client ids and state vectors stay inside the AEAD envelope; the creator uploads its state as it is and joiners never upload a provisional vault document; tombstoned notes' histories are kept until purged; compaction merges updates and never restarts a history; a way to know that every device has seen an update (tombstone purge, journal expiry); blob addresses that do not reveal a plain content hash |

## Crate versions

Checked with `cargo info` on 2 December 2026. Re-check before pinning.

| Crate | Version | Used for |
|---|---|---|
| `yrs` | 0.28.2 (the latest), default features | Both documents |
| `similar` | 3.2.1, features `unicode` | The diff (lines, then grapheme clusters). `wasm32_web_time` is not needed because no deadline is set |
| `sha2` | 0.11.3 | Genesis ids, file hashes, attachment hashes |
| `unicode-segmentation` | 1.13.3 | Pulled in by `similar`'s `unicode` feature |
| `yjs`, `y-codemirror.next` | 13.6.33, 0.3.6 (as in P0-S4) | The editor (P1-05a) |

Considered and not used: `imara-diff` 0.2.0 (faster, lines only), `dissimilar` 1.0.11
(diff-match-patch with semantic cleanup, characters only, no line stage).

## Open questions

1. **State vector growth.** A fresh client id per load and per editor session adds about
   10 bytes per session to each note's state vector, forever. A fix: keep one client id per
   device per note in the same private-state record as the document's updates, and drop it
   whenever that record could be older than what sync holds. P1-16b measures first.
2. **Three or more concurrent renames of one note** with link rewrites are best effort
   (L3). Is that acceptable, or should P1-08a hold link rewrites until the rename has
   reached the server?
3. **Links written to the old name during a rename** stay unresolved (L4). A redirect from
   old names in the vault document would let the index resolve them, but Obsidian would not.
4. **The 53-bit genesis id.** A collision between two different first texts of one note
   corrupts that note. The odds are about 1 in 9 * 10^15 per such pair. A keyed hash
   would not help, since devices must agree before they share a key.
5. **Conflict copy names** (`(conflict YYYY-MM-DD)`) and clash suffixes (` 1`) are not
   localized and may clash with real names; the suffix search handles the clash, not the
   meaning.
6. **UTF-16 and Latin-1 `.md` files** are read-only in v1. Decoding them, and writing them
   back in their encoding, is possible later.
7. **The mass-delete thresholds** (50 files and 20%) are a guess. P2-04 tunes them.
8. **Tombstone purge** needs P4-02 to say when every device has seen a delete. Until then,
   tombstones and their note documents grow without limit.
9. **Names one OS cannot hold** (`a:b.md` from Linux on Windows). A device-local substitute
   name, kept in the local record and never synced, is the likely answer.
10. **Accepted agent edits and undo**: P3-09 decides whether they go through the editor so
    that Ctrl-Z undoes them.
11. **Lazy documents.** A note never edited and never synced has the document
    `genesis(file text)`, which could be computed on demand instead of stored. An outside
    change to such a note would then start a new genesis. A storage saving for large
    imports; P1-02b may skip it.
12. **The `base: 0` merge condition** also blocks merging a note that was created, renamed
    once, and then met its twin at the new path. Is that rare enough?
13. **Process:** P1-02a needs P0-07, which is not merged. This note is written against the
    drafts of core-api.md and the P0-S1 finding; the P0-S4 finding had not been written.
