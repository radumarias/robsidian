# Document model: file ids, the path map, note documents and the genesis rule

Row: P1-02a ([#20](https://github.com/radumarias/robsidian/issues/20)). Status: revised
after the advisor's review ([Advisor review](#advisor-review)), then by P1-02e
([#195](https://github.com/radumarias/robsidian/issues/195)) for twin merges
([Twin groups](#twin-groups), [Changes made by P1-02e](#changes-made-by-p1-02e)).

This note fixes how the core holds a vault as Yjs data: the id of each file, the shared
map from ids to paths, one Yjs document per note, how a change made to a `.md` file
outside the app becomes an edit, and the genesis rule that sync (P4-02) relies on. It
also covers deletion, attachments, link rewriting (P1-08a), undo (P1-05a) and what is
stored where. Each worked example at the end names the row whose tests cover it; P1-02b
writes a unit test for each example assigned to it. P1-02c checks the invariants with
random runs.

It is written against the draft of [core-api.md](core-api.md) (P0-03a), including the
changes its review asked for, the [storage note](storage.md) (P1-01a) and the
[P0-S1](../spikes/P0-S1.md) finding. Where this note needs those notes to change, the
lists are in [Changes this note asks of core-api.md](#changes-this-note-asks-of-core-apimd)
and [Changes this note asks of storage.md](#changes-this-note-asks-of-storagemd).

## Decisions in one list

1. Every tracked file has a `FileId`: 128 random bits, as core-api.md defines it. A
   note's id is its `FileId`. Folders have an internal `FolderId` of the same form that
   never crosses a boundary. Ids are never written into the vault folder.
2. The path map is one Yjs document per vault, the **vault document**. It holds a
   `Y.Map` of files and a `Y.Map` of folders, each keyed by id. A file entry holds its
   `name` and its `parent` folder, not a full path, so a folder rename is one write and
   a rename and a move of the same file made at the same time both stick.
3. Each field is a **register**: one key of a nested `Y.Map` whose value is a single
   `Any` carrying the field's value and its own metadata (`name: [value, rev, base,
   by]`). Concurrent writes to one register settle on one winner on every device, in
   Yjs's order for concurrent map writes. The rules never predict the winner; they read
   the register.
4. Paths come from a deterministic **view** of the vault document. When the view finds
   two entries at one path, or a folder cycle, every device computes the same fix and
   writes it back with `Map::try_update` (a **repair**). Two notes created at one path
   from the same text (the daily note case) are merged into one. Other clashes rename
   the newer entry to `Name 1.md`. A merge is a mark of its own that nothing undoes, and
   files joined by marks, directly or through another file, show as one (a **twin
   group**).
5. One Yjs document per note, the **note document**, with one root `Y.Text` named
   `markdown`. It holds the note's text with `\n` line breaks only. The file's BOM and
   line endings are kept per device in an **envelope**, so files the user did not edit
   keep their bytes, and edited files change only on the edited lines.
6. Note documents use `OffsetKind::Utf16`, Yjs GC on (`skip_gc: false`), and a fresh
   random 53-bit client id from `Env::fill_random` each time the document is loaded. A
   client id is never stored.
7. **Genesis is content-addressed.** A note's history starts with one insert of its
   first text, made by a client id derived from a SHA-256 hash of that text, at clock 0.
   Two devices that start a note from the same text create byte-identical first
   updates, which Yjs merges into one. The genesis is applied once, to an empty document,
   when the note's entry is created.
8. An outside change to a `.md` file is merged against a **merge base**: the note
   document's state when the document and the file last agreed. With no in-app edits
   pending, the change from the document's text to the file's is diffed in directly.
   Otherwise the core first fetches the note's pending remote updates (when online), then
   merges by hunks, which keeps a change both sides made once, and falls back to applying
   the change as a concurrent edit on a scratch copy of the base. In-app edits not yet
   written survive.
9. The genesis rule: the first device to attach a vault to sync uploads its history as
   it is. A device that attaches later never uploads its earlier vault document. It
   matches its files to the shared ones by path, then by genesis, except two notes
   created at two different paths, which each note entry keeps as its first path
   (P1-02i, P1-02s). It matches its folders by path, then through the notes matched in
   them, so that a folder renamed on one side is one folder (P1-02o). For each matched note
   it keeps its own history only when that history holds nothing but the shared
   genesis; it takes the shared document when the texts are equal; it merges the two
   texts by hunks when they have a known common base (the first text, or one side's
   text being the other's first text); and otherwise it keeps the shared note and saves
   its own text as a conflict copy.
10. A `FileId` is replaced (with a permanent alias) in two cases only: in bulk when a
    device attaches to a synced vault, and at any later time when two files created at
    the same path are merged. Never on rename, move, edit, restart or outside change. A
    `.md` file held as bytes that becomes UTF-8 is a delete and a create, not a
    replacement.
11. Delete wins over a concurrent rename. An edit wins over a concurrent delete: the note
    comes back. So does a change of an attachment's bytes: a `blob` whose hash is not the
    one its delete saw brings the entry back (P1-02h). Link rewrites made by a rename do
    not bring a note back. Every delete is kept under a key of its own, and each is read on
    its own: two deletes made at once, or a delete made at once with a resurrection, both
    stand (P1-02l). Deleted entries stay in the vault document as tombstones in v1.
12. Attachments have entries in the vault document but no Yjs document. Their content is
    whole-file and last-writer-wins, and the device whose version lost writes it as a
    conflict copy.
13. Link rewriting on rename is a text edit made only by the device where the rename
    happened, replacing only the path segment that changed. A device never rewrites links
    because of a rename it received. When the path its rename produced does not hold, it
    fixes the characters it wrote, and no other device touches them.
14. Undo stays in the editor: the `yjs` `UndoManager` tracks only its own editor's
    transactions. Nothing the core applies, from any origin, is on the editor's stack.
15. The `.md` file is the source of truth for what a note says; the note document is
    ahead of it by at most the write debounce, and any change to the file is merged in as
    an edit. The Yjs state is the source of truth for history, ids and merging. It lives
    in the vault's private state, outside the vault folder, keyed by `VaultId`, as each
    document's merge base plus a tail of updates.
16. An edit the core derives from texts (an outside-change merge, a join edit, a link
    rewrite) is committed in one private-state transaction with the record that marks it
    done, and reaches sessions and the sync outbox only after that commit. Run twice, such
    an edit would be made twice under two client ids and double its text.

## Words used here

| Word | Meaning |
|---|---|
| Device | One running core with its own private state for the vault. Two browser tabs share one device (one leader worker, P0-S1) |
| Vault document | The `yrs::Doc` holding the path map. One per vault |
| Note document | The `yrs::Doc` holding one note's text. One per note |
| Entry | The nested `Y.Map` for one file or folder in the vault document |
| Register | One key of an entry, whose value is one `Any` holding the field and its metadata |
| Remembered register | The `name` or `parent` this device read last for an entry whose key is absent in its vault document, read in its place until the write that replaced it arrives ([Absent registers](#absent-registers), P1-02p) |
| View | The deterministic function from the vault document to paths, used by every device |
| Repair | A write a device makes because the view found a clash; the same on every device |
| Genesis | The first update of a note document: one insert of its first text |
| Genesis id | The 53-bit client id of that insert, derived from the text |
| First text | The text a note's genesis inserted |
| At its genesis | A note document whose state vector holds only its genesis id and whose delete set is empty: nothing has happened to it since its genesis |
| First path | The path a note was created at. A note entry with a genesis keeps it in its `first` key, written once with the entry (P1-02s), so it is **known** for the note's whole life. An entry a format-3 core made has no `first`; its first path is then read from its registers (P1-02i): known when the file's `name` and `parent` still hold the values they were created with (each `base` 0), no folder its `parent` chain names was renamed or moved after the file was made (a `name` or `parent` with `base` above 0 and a `rev` at or above the file's), and the view shows the file at exactly the path those registers give: it is that path. A rename or move of the file, or of a folder above it since the file was made, by a user or by a repair, written or only decided by the view, leaves such an entry's first path unknown |
| Lineage | A random id for one local Yjs history of a note, sent to the editor (core-api.md) |
| Merge base | The note document's state, as one update v1, from which both the file and the document descend: normally the document as of the last moment its text equalled the file's. "Base" below |
| Tail | The updates committed to a note document since its base. The document is its base plus its tail; it is **dirty** when the tail is not empty |
| Candidate | The document's state when a file write was prepared, kept until the write is recorded |
| Envelope | What the file has that the text does not: a BOM and the line ending of each line |
| Canonical text | The file decoded as UTF-8, BOM removed, every line break written as `\n` |
| Merge by hunks | The text merge of [Merging two texts by hunks](#merging-two-texts-by-hunks) |
| Scratch merge | Applying a change from the base as a concurrent Yjs edit, made on a scratch copy of the base |
| Provisional | A device's state for a vault before it attaches to sync, or for a vault never synced |
| Creator, joiner | The device that first attaches a vault to sync, and every device that attaches later |

## Invariants

P1-02b and P1-02c test these. P4-12 tests them again with sync.

| # | Invariant |
|---|---|
| I1 | Convergence: devices that have exchanged all their updates, repairs included, have the same view and the same text for every note |
| I2 | No doubled text: every run of characters in a note was inserted by exactly one edit. Two devices never make the same text edit, except that genesis inserts are identical by construction and merge into one. The one known exception is the limit shown in E26a (d) |
| I3 | No lost text: text survives unless an edit deleted it. A delete or a merge never removes text written concurrently with it |
| I4 | Byte identity: a file the core did not edit keeps its bytes. An edit changes only the bytes of the lines it touched |
| I5 | Every device can hold every visible path: after repairs, no two visible entries share a parent and a name (case-folded on devices whose storage ignores case) |
| I6 | Every `FileId` the core ever returned still resolves, through at most a few aliases, to a file or a tombstone |
| I7 | A note document's text never contains `\r` |

## The vault document

### Shape

One `yrs::Doc` per vault, created with `OffsetKind::Utf16`, `skip_gc: false` and a
fresh client id, by the same rule as note documents ([Client ids](#client-ids)). Its
roots:

```text
files:   Y.Map<FileId string, Y.Map>     // one entry per file ever tracked
folders: Y.Map<FolderId string, Y.Map>   // one entry per folder ever tracked
meta:    Y.Map { format: 4 }             // 1 until P1-02e: file merges in `state`;
                                         // 2 until P1-02l: one delete in `state`;
                                         // 3 until P1-02s: no `first`
```

A file entry. Each register's value is one `Any`, so a field and its metadata are always
written together and win or lose together:

| Register | Value | Written by | Meaning |
|---|---|---|---|
| `kind` | `"note"` or `"attachment"` | the creator, once | Never changes. An extension change across `.md` is a delete plus a create |
| `name` | `[name, rev, base, by]`, or `[name, rev, base, by, rw]` | create, rename, repair | The file name with its extension, exactly as on disk |
| `parent` | `[FolderId or "", rev, base, by]`, or with `rw` | create, move, repair | The folder the file is in; `""` is the vault root |
| `state` | `["live"]` | the creator, once | Format 2 kept one delete here, `["trashed", gone]` or `["deleted", gone]`; format 3 reads such a value as the delete under the key `state`, and taking it away writes `["live"]` (P1-02l) |
| `del:<client>` | `["trashed", gone]` or `["deleted", gone]`, and for an entry held as bytes `["trashed" or "deleted", gone, seen]` | a delete, once per delete; removed when the delete is taken away | One **delete**, keyed by the client id of the writer's vault document (P1-02l). `gone`: for a note, the note document's state vector (`StateVector::encode_v1`, a buffer) when it was deleted; for an entry held as bytes (an attachment, or a note held as bytes), the hash its `blob` register held on the deleting device, never its disk record's hash (P1-02h), with that register's `seen`: together they name a **version**. A key whose value does not decode is not a delete |
| `first` | string | the creator, once, in the insert of the entry; never written again | A note with a non-null `genesis`: the path it was created at, as the creating flow names it (`"Projects/Ideas.md"`): `create_note`'s path, the scanned file's path, the path of the file a note made at an old entry's place is at (E22 b), a join's copy's path, or the joiner's own first path for an entry a join adds (step 5). Absent on other entries, and on entries a format-3 core made; one that is not a string holding a vault path reads as absent. Step 3 of [Matching](#matching) reads it (P1-02s) |
| `genesis` | number or null | the creator, once, when the document is made | Notes: the genesis id (below 2^53, exact in a JS number). Null while the note's first text is empty, and for a note held as bytes |
| `blob` | `[hash, size, seen]` | attachments and notes held as bytes: create, change | SHA-256 of the content, its size in bytes, and the hashes the writer had seen for this file, newest first, at most 8 |
| `merged:<FileId>` | `[born, keeper born]` | a twin merge, once per keeper; never removed | A **mark**: this file was merged into the file the key names ([Twin groups](#twin-groups)). `born` and `keeper born` are the two entries' `rev` when the merge was decided; both were untouched then, so each is the `rev` its entry was created at, which never changes. A file merged into two keepers (on two devices) has two marks |

The metadata in `name` and `parent`:

| Item | Meaning |
|---|---|
| `rev` | A Lamport counter: one more than the highest `rev` of any register the writer had seen |
| `base` | The `rev` this register held when the writer replaced it; 0 at creation. `base` 0 means the register was never written after the entry was created. One create writes another: a join adds a note with `base` 1 on a register the joiner wrote, its `name` when it renamed the note, its `parent` when it moved it, as if renamed or moved ([Matching](#matching), step 5; P1-02i, P1-02s) |
| `by` | `"user"` or `"repair"` |
| `rw` | The link rewrites made with this rename or move (P1-08a): a map from each rewritten note's `FileId` to `[client, from, to]`, the core's client id in that note's document and the clock range its rewrite used |

The `rev` of an entry is the larger of its `name` and `parent` revs; the view uses it.

An entry is live when it has no delete. Otherwise each delete is read on its own
([Deletion and tombstones](#deletion-and-tombstones)). Worked examples written before
P1-02l show a delete as `state ["trashed", gone]` or `state ["deleted", gone]`, and a
resurrection or a restore as `state ["live"]`: format 3 writes the first as a
`del:<client>` key and the second by removing the keys it takes away.

A folder entry has `name`, `parent` and `state` (`["live"]`, `["deleted"]`, `["merged",
into]`), with the same meaning. A folder's merge stays in its `state`: a folder holds no
text, and a merge that a concurrent delete overwrites is decided again when the folder
shows again with a live child (view step 3).

Rules for writing it:

1. An entry is inserted once, by the device that minted its id, with
   `MapRef::insert(txn, id, MapPrelim::from([...]))`. No device inserts an entry under an
   id it did not mint, and none uses `Map::get_or_init` on `files` or `folders`: two
   concurrent inserts of one key keep one nested map and drop the other with all its
   fields.
2. All writes of one user action go in one `TransactionMut`, so they reach other devices
   as one update. They share one `rev`.
3. Repairs use `Map::try_update`, which writes nothing when the register already holds an
   equal `Any` (arrays compare element by element; checked), so a repair seen twice adds
   nothing.
4. Entries are never removed from the maps in v1. Tombstones keep their registers. A
   delete's key is removed when the delete is taken away (by a restore, a resurrection, a
   change of bytes that settles it, or a later delete that covers it), with
   `MapRef::remove`, which removes only the item this replica holds for it. A delete's key
   is always inserted, never written with `try_update`: an equal value would write no new
   item, and a removal of the old item made at once would take the new delete away too.
5. A core that reads `meta.format` higher than its own `FORMAT` opens the vault
   read-only. Format 2 (P1-02e) moved file merges out of `state` into marks; a core that
   writes format 2 raises a format-1 document with its first vault transaction. Only
   tests made a format-1 file `state` `["merged", into]`: twins need two devices, or one
   vault moved from storage that keeps case to storage that ignores it (`Note.md` and
   `note.md` created with one text), and sync is not built. Format 2 reads such an entry
   as `["live"]` with a mark to `into` whose `born` is unknown for the loser and 0 for
   `into`, and writes nothing for it: the two stay one group, and `into` stays its
   keeper whichever id is smaller. Format 3 (P1-02l) keeps every delete under a
   `del:<client>` key. It reads a format-2 delete in `state` in place, by its hash alone
   (it has no `seen`), with no migration: no format-2 vault has been synced. Format 4
   (P1-02s) adds `first` to a note entry with a genesis. It reads a format-3 entry, which
   has none, by its registers, in place, with no backfill when it raises the format: two
   devices raising one vault could write two values, and `first` is written once.
6. A mark (`merged:<FileId>`) is written only by a twin merge, inserted only when its key
   is absent (`try_update` would replace a different value), and never removed or
   written again: it is not a register whose value a later write replaces. A delete, a
   restore, a resurrection or another merge leaves it as it is. A key whose suffix is not
   a `FileId` is not a mark; a value that does not decode is a mark whose `born` values
   are unknown, ordered after every known one. Both `born` values are the `rev` the
   entries were created at: every create writes `name` and `parent` at one `rev` with
   `base` 0 (a join's note added with its `name` or `parent` at `base` 1 is never
   untouched, so it is never merged), every later write of either has `base` 1 or more, a
   merge is decided only
   while both entries are untouched, and a repair earlier in the same fixed point makes
   an entry touched. The core asserts this at the write in debug builds.

At 10,000 notes with 30-character names, the encoded vault document is about 2.27 MB
without `first` (update v1, measured with `yrs` 0.28.2), and renaming every note once
adds about 0.1 MB. `first` (P1-02s) adds about 52 bytes a note at the root and about 69
bytes a note one 17-character folder deep: 2.79 MB with it at the root, and 2.96 MB one
folder deep. P4-14
measures first sync with it.

### Absent registers

Registers are replaced, never removed (rule 4), yet one can read as absent. Yjs applies an
update's delete set on its own, and an update carries its sender's whole delete set even
when it is made against a state vector ahead of the receiver's, and so holds none of the
structs the receiver lacks. A device that gets the delete set of a write before the write
has the old value deleted and no new one: the key is absent until the write arrives. The
old value cannot be read back, since GC dropped it. `kind` and marks are never replaced,
so they arrive with their entry. The others are read so (P1-02k):

- **An absent `state` reads as `live`**, a file's and a folder's. A `state` is replaced by
  a delete of an entry that showed on the writing device, or by a restore, a resurrection
  or a change that brings back one that did not. So the entry either showed here too, and
  keeps its path and its file until the delete arrives, as if nothing had come, or comes
  back a little early. The one exception is a delete of an entry that the writer showed as
  brought back and this device did not (its register said trashed): here it shows until
  that delete arrives, and its file comes back from `.trash/` and goes again. Repairs the
  view makes meanwhile are those of any partial state ([The view](#the-view)). Left out of
  the snapshot instead, as before P1-02k, the entry freed its path in the view while its
  file was still there: a note created at that path, and a `write_file` of that file's
  bytes, put the old note's text into the new one (strict run 19564).
  Since P1-02l a file's `state` is written once, at creation, and replaced only to take a
  format-2 delete away, so this case is a folder's or that one.
- **An absent `del:<client>` key is no delete** (P1-02l). A key is removed when its delete
  is taken away, so an early delete set only takes it away early, as above. A key is
  replaced only by a later delete of the same client, made where the entry showed: the
  earlier delete did not apply there, so a later write had answered it (a note's item past
  `gone`, or a version that won the `blob` register over the one it named), and it
  applies nowhere once that write arrives.
- **An absent `name` or `parent` reads as the register this device read last**, its
  **remembered** register (P1-02p). The value, `rev`, `by` and `rw` are the ones it read
  before the delete set came. Its `base` reads as at least 1: a write replaced it, so the
  entry is not untouched, and it is never merged as a twin. `base` has one other reader,
  the join, which reads the shared vault document with nothing remembered. The entry keeps
  its path until the write arrives, and so do the files under a folder, as if nothing had
  come. Repairs the view makes meanwhile are those of any partial state
  ([The view](#the-view)).

  The device keeps its remembered registers in private state. They are stored in the
  transaction that stores the update that made them absent, so a restart reads them too.
  One is dropped when its key holds a value again: the write that replaced it, or a write
  made here meanwhile (a rename, a move, a repair), which races that write as any
  concurrent write does. So a device whose write never arrives (its author and every
  device that holds it are lost) is not stuck: the entry keeps its old path, and any
  rename, move or repair made here gives the key a value again.

  An entry this device never read whole has none: the delete set came with the entry or
  before it (Yjs held it back until the entry came), or a join has just replaced the
  document. Such an entry is left out, and reads as an entry that has not arrived. It
  never showed here, so no file of this device is at its path (the random runs check
  this). That holds for the entry itself only. An entry that shows here can be moved into
  a folder left out so, by another device's write that arrives first: it then shows
  nowhere and its file stays at its old path until the write arrives, as under any folder
  that has not arrived ([The view](#the-view)).

  Left out instead, as before P1-02p, the entry freed its path while its file was still
  there. A note created at that path, and a `write_file` of that file's bytes, put the old
  note's text into both notes once the rename arrived (Known limit 24 before P1-02p).
- **An absent `blob` reads as none** (E34d).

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

1. **Merged entries.** A folder with `state` `merged` stands for the entry in its
   `into`, followed to the end. If `into` links form a loop, the member with the smallest
   `(rev, id)` is treated as live. Files joined by marks form **twin groups**: every
   member of a group stands for the group's keeper, its member with the smallest
   `(born, id)` ([Twin groups](#twin-groups)). A file that no mark joins to another is a
   group of one.
2. **Cycles.** Follow each folder's `parent`, each step resolved through `into` as in
   step 1, to the root. If a chain loops, the folder in the loop with the greatest
   `(rev, FolderId)` is treated as a child of the root.
3. **Visible folders.** A folder is visible when its state is `live`, or when any live
   file or folder is under it. A deleted folder with a new child shows again (E12).
4. **Visible files.** A file is visible when it is its group's keeper, its state is
   `live` and it has a visible parent. A member's own `name`, `parent` and `state` are
   kept but not read.
5. **Clashes.** Visible siblings (same resolved parent) clash when their names are equal,
   or, on a device whose storage ignores case (`StorageCaps::case_insensitive`), when
   their `VaultPath::key()` (NFC plus case folding) is equal. Files and folders share
   the namespace. In each group the **keeper** is chosen in this order: a folder before a
   file, then the smallest `(rev, id)`. Each other member is merged into the keeper when
   it is eligible (next section), and otherwise renamed to the first free
   `stem N.ext` with N from 1 (`Plan 1.md`, `Projects 1`). Free means that no visible
   sibling has the same key, on every device, including those whose storage keeps case,
   so that every device picks the same N. Losers are taken in `(rev, id)` order. A file
   merge joins the two groups; the clash's keeper is the keeper of the group it makes
   ([Twin groups](#twin-groups), "Why `born`").
6. **Paths.** A path is the names from the root joined with `/`.

The core does not run these steps over the whole vault after every change. It keeps the
view with what it was computed from, and computes again only what the change's entries
can reach: their sibling sets, the folder level when a folder changed, the written groups
when a mark changed (P1-02f). The result is the one the steps above give, and in debug and
test builds a full computation checks it after every change.

Before step 1, each delete of a file is read on its own. A delete **applies** while it
still deletes the entry: for a note, while this device finds its document edited no
further than the delete's `gone` ([Deletion and tombstones](#deletion-and-tombstones));
for an entry held as bytes, while its `blob` register holds the version the delete names.
An entry with deletes none of which applies counts as live (a **resurrection**). The note
half is a fact of this device; the bytes half is read from the vault document alone, so
every device decides it the same way, whether or not it holds any of the bytes. An entry
that a delete still hides is trashed, or deleted for good when one of the deletes that
apply is for good. A twin group's member is not looked at: its deletes are not read. An
entry brought back is live for the files too, even while it shows nowhere because its
folder has not arrived: its file is kept, as for any live entry.

Steps 1, 2 and 5 are written back as repairs: `state` for a folder merge, a mark for a
file merge, `parent` set to `""` for a cycle, `name` for a rename, each register write
with `by: "repair"`, a new `rev`, and `base` set to the register's previous `rev`. A
delete that can never apply again (**settled**) is taken away: its key is removed. A
note's delete is settled once this device finds the note edited past it; an entry held as
bytes' once its `blob` proves it descends from the version the delete names
([Attachments](#attachments), rule 6). A settled delete is taken away also while another
delete keeps the entry hidden. A delete that does not apply and is not settled stays, and
the view shows the entry with nothing written. Step 3 is not written back.

How repairs are written:

- A device computes the view and its repairs to a fixed point in memory, then writes
  them in one transaction. Before writing it waits a random 0 to 2 seconds (from `Env`),
  computes the view again, and writes only what is still needed, so that a hundred
  devices that see one clash do not all write.
- A merge of two notes is decided from the vault document alone, but written only by a
  device that holds both note documents ([When a clash is merged](#when-a-clash-is-merged)).
  Every other repair has all its inputs in the vault document.
- **Termination.** Each round of the fixed point merges an entry, breaks a cycle, or
  renames clash losers. A merge lowers the number of visible entries (a file merge joins
  two groups, and the loser's group no longer shows). A cycle break moves a
  folder to the root, where it cannot be in a cycle, and changes no live count. A rename
  lowers the number of clashing entries and makes no new clash, because its name is free
  by key among the visible siblings. The triple (live entries, folders in cycles,
  clashing entries) falls in lexicographic order, with live entries counted as visible
  ones, so the rounds stop. Devices with the
  same state reach the same fixed point, and `try_update` turns their equal writes into
  nothing, so once updates stop flowing no device writes again. A repair made from a
  partial state may be replaced by a later one; it is still a register write, and the
  last state decides.

**While a merge waits for a note document**, the view already treats the loser as merged:
the keeper holds the path, and the loser has none. A device that holds the keeper's
document writes the keeper's file at the path and does not write the loser's file. A
device whose own file for the loser is already at the path (it created it) leaves that
file alone; edits to it still go to the loser's document, and are carried into the
keeper by the merge. There is no timeout after which the loser is renamed `Name 1.md`
instead: that would be a different repair from the one other devices make (E5).

### When a clash is merged

| Clash between | Merged when | What the merge does |
|---|---|---|
| Two folders | always | The loser gets `state ["merged", keeper]`. Its children are not rewritten: the view resolves them through `into`, so a concurrent move of one of them is not undone |
| Two notes | both have the same non-null `genesis`, and both `name` and `parent` registers of both have `base` 0 (neither was ever renamed or moved, so both were created at this path) | A device holding both note documents, and able to write, applies the loser's state to the keeper's document (`encode_diff_v1` of the loser against the keeper's state vector) and writes the mark `merged:<keeper>` on the loser, in one commit, as soon as both documents are here (not with the repairs, after their jitter). Applying it twice changes nothing, so any number of devices may do it. Text only ever follows a written mark: a rename of either twin before the mark ends the clash and nothing is merged; nothing after it brings the loser back, neither a rename nor a write to its `state` |
| Two attachments | same `hash`, and all four registers have `base` 0 | The loser gets the mark `merged:<keeper>` |
| Anything else | never | The loser is renamed `stem N.ext` |

The `base` 0 condition keeps two different notes made from one template, renamed into
one path, from being merged into one text. Notes merged this way share a genesis, so
merging their histories is ordinary concurrent editing of one document: nothing is
doubled. Edits that reach the loser's document after the merge (a device that had not
seen it yet) are applied to the keeper too, by any device that holds both documents: the
loser's diff against the keeper's state vector is applied every time, since a delete adds
nothing to a state vector and is carried only that way (an empty diff is no commit). A
loser waiting for the keeper's document keeps standing for it on disk: when the keeper is
renamed, the loser's file moves to the keeper's new path. [Twin groups](#twin-groups)
says what a merge joins, which entry keeps the path, and what concurrent writes do.

### Twin groups

A merge is decided from what one device knows, and its text cannot be taken back: once
the loser's items are in the keeper's document, the two must show as one note for ever,
or the loser's text shows twice. P1-02c's random runs found two ways this broke while a
merge was a value of the loser's `state` register (Known limits 8 and 9 before P1-02e):

- **Twins decided apart** (seed runs 11677 and 16775 from 10,000). Notes are created at
  one path on A, B and C. B, knowing B's and C's, merges C's into B's and renames B's; A,
  knowing A's and C's, merges C's into A's. Each device chose the keeper among the twins
  it knew. C's `state` kept one of the two marks, and C's text was in A's note at the old
  path and in B's note at the new one. No rule that picks one keeper can avoid this: a
  device cannot know that no other twin exists, and a merge cannot wait for one.
- **A mark overwritten** (seed runs 10651 and 11384). B merges A's twin into its own note
  while A, which has not seen the merge, trashes its note and restores it, or deletes it
  and an edit past the delete brings it back. The `state` register keeps one value, so
  `live` could win over `merged`: A's note was visible again, its text in B's note too,
  and a rename of either kept them apart.

The rules:

1. **A merge is a mark of its own.** The loser gets the key `merged:<keeper id>` with
   the value `[born, keeper born]`. Only a twin merge writes a mark, nothing removes one,
   and no write to `state` touches it. A file merged into two keepers on two devices
   keeps both marks: the keys differ, so Yjs keeps both writes.
2. **A twin group** is a set of files joined by marks, in either direction, directly or
   through other files. A file that no mark joins to another is a group of one. A mark
   whose other entry has not arrived joins nothing yet: the file carrying it stays
   visible, the entry it names is not here, and nothing shows twice.
3. **Its keeper** is the member with the smallest `(born, id)`, ids compared as their
   canonical strings, as in the view's order. A member's `born` is read from the marks
   that join it: a mark gives the `born` of both its ends (should two disagree, the
   smallest counts). Every other member stands for the keeper: it has no path, its id
   resolves to the keeper (`FileIdReplaced`), and its sessions move to the keeper (E41
   c). The group's path and state are the keeper's.
4. **Text.** Every member's document is applied to the keeper's (`encode_diff_v1`
   against the keeper's state vector) by any device holding both, after every
   vault-document change, as a twin merge's loser is now. For text the group is the one
   the written marks make, and the keeper is that group's; a merge the view decided and
   nobody has written moves no text. When the text applied to a trashed or deleted
   keeper is past its `gone`, the same step computes the view again, so the keeper comes
   back at once and not with the next change.
5. **Files.** On a device where the keeper has no file, a member's file stands for it:
   it moves to the keeper's path, and once the member's text is in the keeper its disk
   record (with its envelope, and for a note its base) becomes the keeper's. The file
   keeps its bytes and line endings, and Obsidian sees a rename, not a delete and a
   create (E5a on B).

Written groups only grow: marks are never removed. The view's groups also hold the merges
it decided and nobody has written, and such a merge dissolves when a twin is renamed
before its mark is written; so a group in the view can shrink, but only by merges that
moved no text.

**Why nothing is doubled.** Every character is an item of the document it was typed in.
It is copied only from a member of a written group to that group's keeper, always as the
same item, which Yjs keeps once, so every document that holds it is in the written group
of the document it was typed in. Written groups only grow, so a document stays in that
group for ever, and a group shows as one note. Once the devices have exchanged their
updates and written the merges they decided, every item shows at most once. Twins share
their genesis, so a group's documents are concurrent edits of one document, as two
twins' are (E5).

**Why `born`.** `born` never changes, so a rename of a member never moves the group to
another keeper. A clash merges only untouched twins, whose `rev` is the `rev` they were
created at, so the clash order `(rev, id)` and the group order `(born, id)` agree: every
mark points from a later member to an earlier one, the keeper of a clash is the keeper of
the group its merge makes, and the group's keeper never carries a mark to another member
(a member some device merged away never shows again). When a group gains a member that
comes first, that member becomes the keeper, and the old keeper's document, which holds
the others', is applied to it. The `born` values come from the marks, so the entries need no new
field; the marks that join a member all give it the same `born`, since each was written
while the member was untouched.

What concurrent writes do to a group, on a device that had not seen the merge:

| Write | Result |
|---|---|
| A member is renamed or moved | Dropped: the group has its keeper's path, as a loser's rename always was. This includes a twin that was the keeper on its own device and is not the group's keeper: in E5a, B's rename is dropped when A's twin comes first (or A's note moves to B's new name when B's twin comes first). Known limit 10 |
| A member is trashed, deleted or restored, or an edit past its delete would bring it back | Nothing changes: a member's `state` is not read, and no resurrection is written for it. Its edits are applied to the keeper (E5b) |
| A member is edited | The edit is applied to the keeper |
| A link in a member is rewritten by a rename (P1-08a) | The rewrite reaches the keeper with the member's other items, and its `rw` range counts for the keeper too: the keeper's edits past `gone` leave out the `rw` ranges of every member of its group, so the rewrite does not bring a trashed group back (E7a) |
| The keeper is trashed or deleted | The group is in the trash or deleted, unless a member brings edits past the keeper's `gone` with it: they make the keeper come back (an edit wins over a delete), in the step that applies them |

So in a group of twins decided apart, a delete made before the devices met stands when it
was made on the twin that comes first and no other member holds an item past its `gone`,
so it deletes nothing anyone else typed; made on any other twin it is always dropped
(Known limit 11). Either way no text is doubled.

`restore` of a member acts on its keeper: the keeper comes back if it is trashed or
deleted, and otherwise the call answers `NotFound`. Every other call that takes a
`FileId` already resolves a member to its keeper. A trash view lists keepers only.

Considered and not used: a register only a merge writes, apart from `state`, which the
issue proposed for the overwritten mark; it keeps one keeper per loser, so it fixes the
overwrite but not twins decided apart. Waiting until every twin is known: no device can
know that. Taking a merge back: the loser's items cannot be withdrawn from the keeper's
document. Giving the group the `name` and `parent` registers with the greatest `rev`
among its members, so that a member's rename is kept: the keeper of a clash would then
not always be the keeper of the group it makes, and "untouched" would become a property
of the group; the dropped rename is Known limit 10 instead. Copying a member's delete
onto the keeper: it would fight the resurrection of a keeper whose members hold edits
past it, and a user's later restore of the keeper would be trashed again for ever. A
`born` field on every entry: the marks carry it, so no entry needs a migration. A
`resurrected` warning when a member is trashed or deleted and its keeper is live: the
member's own `state` is never written again, so the warning would come back at every
open.

### Operations

| Operation | Writes, in one transaction |
|---|---|
| Create a note at `a/b/c.md` | A folder entry for each missing folder, a file entry (`kind`, `name` and `parent` with `base` 0 and `by: "user"`, `state ["live"]`, `genesis`), and the note document's genesis |
| Rename or move a file | `name` and/or `parent`, each `[value, rev, base, "user"]`, with `rw` when links were rewritten |
| Rename or move a folder (`rename_folder`) | The folder's `name` and/or `parent`, with `rw`. Entries under it are not touched |
| Delete a file | `del:<client> ["trashed", gone]` or `["deleted", gone]` (with `seen` for bytes); the deletes it covers are removed |
| Delete a folder (`delete_folder`) | The folder's `state ["deleted"]`, and every visible entry under it, as for a single delete |
| Restore from trash | Every delete of the entry this device holds is removed; clash rules apply at the old path. Only an entry a delete still hides can be restored. A twin group's member is not restored on its own: the call restores its keeper |
| Change an attachment | `blob [hash, size, seen]` |

The API refuses a create, a rename or a restore onto a visible sibling's name, on every
backend and whatever its flags, as storage.md's collision rule says: a name equal to a
sibling's is `alreadyExists`, and a name whose key (NFC plus case folding) equals a
sibling's is `invalid`/`nameCollision`. The entry itself is not its own sibling, so a
case-only rename is allowed. The API also refuses a move of a folder into itself or its
own subfolder (`Invalid`). Clashes and cycles come only from concurrent writes and outside
changes. A trashed or deleted entry holds no path, so a new note may take it.

Each transaction on the vault document produces events from the change in the view:
`EntryCreated`, `EntryRenamed` (path changed), `EntryDeleted` (left the view),
`FileIdReplaced` (merged) and the folder events, with the transaction's origin.

### Case and Unicode

Vaults move between storage that ignores case and Unicode normalization (macOS, Windows,
Android shared storage) and storage that does not (Linux, OPFS). The rules:

1. Names are stored exactly as the storage reports them. Import never renames a file.
2. On every storage, the API refuses to create a name, or to rename or restore into a
   name, whose key a sibling holds (storage.md's collision rule: `alreadyExists` when the
   names are equal, `invalid`/`nameCollision` when only the keys are). Names that clash
   by key arrive only from outside the app or from other devices; the UI warns about
   them through `VaultPath::portability()`.
3. Names that clash only by key are repaired only by a device whose storage ignores case,
   since only it cannot hold both. Exact clashes are repaired by every device. A vault
   used only on Linux may keep `Foo.md` and `foo.md` (E13).
4. A case-only rename is a rename of the same entry. Inside the app the storage backend
   does it, in two steps through a temporary name where the file system needs that. A
   case-only rename made outside the app is matched by key and file identity (E14).
5. A name the local storage cannot hold at all (`a:b.md` made on Linux, synced to
   Windows) is written under a device-local substitute name, kept in the local record and
   never synced. P2-04 picks the substitution.

### Changes to paths made outside the app

A scan or a watch batch can show files gone from some paths and new files at others.
The core matches them, in this order:

1. By file identity, when `FileStat` carries one (inode and device, or the Windows file
   id): same identity, new path, is a move of the same entry.
2. By content: a vanished file and a new file with the same SHA-256, when each is the
   only one with that hash among the vanished and the new files of the batch. Two
   vanished files with one content and no identity are not paired (storage.md's open
   question 6).
3. Otherwise a vanished file is an outside delete (written as `trashed`, so other
   devices keep a copy in their trash) and a new file is a new entry with a new
   `FileId`.

When every visible entry under a folder moved under one new folder with the same relative
paths, the core writes one folder rename instead of a move per file.

A batch that would delete more than 50 files and more than 20% of the vault's files, or
every file of a vault of more than 3, or anything when the whole listing came back empty,
is held: nothing is written, a `Warning` with code `massDeleteHeld` is sent, and the UI
asks.
An unmounted drive, an emptied sync folder, or a cloud provider that evicted its files
must not delete a vault on every device (E16). The `fs` backend (P2-04) reports
cloud placeholders, such as iCloud's `.name.icloud` files, as present.

## The note document

### Shape and options

```rust
let mut options = Options::with_guid_and_client_id(
    lineage.to_string().into(),                 // the local lineage, a UUID
    ClientID::new(fresh_client_id(env, &stored_updates)),   // see Client ids
);
options.offset_kind = OffsetKind::Utf16;
options.skip_gc = false;
let doc = Doc::with_options(options);
let text: TextRef = doc.get_or_insert_text("markdown");
```

| Choice | Value | Why |
|---|---|---|
| Root | one `Y.Text` named `markdown` | The editor binds to `ydoc.getText('markdown')`. No other root in v1: frontmatter is part of the text |
| Offsets | `OffsetKind::Utf16` | Item lengths in `yrs` are UTF-16 code units whatever the setting; with `Utf16`, `Text::insert` and `Text::remove_range` take the same units as CodeMirror |
| GC | on (`skip_gc: false`) | Deleted text is dropped at commit and replaced by `ItemContent::Deleted(len)`; ids and lengths stay, which is all a merge needs. Deleted items under a deleted type become GC blocks, but a root `Y.Text` is never deleted |
| Client id | see [Client ids](#client-ids) | |
| Guid | the lineage | Only `yrs::UndoManager` and subdocuments read it. No subdocuments are used. `Options::with_guid_and_client_id` is used because `Options::with_client_id` draws a guid from `fastrand` |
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
| `"local"` | `Agent` | An accepted proposal of an agent tool (P3-06a, agent-tools.md): applied by the core with merge by hunks. The `yrs` tag stays `"local"`; nothing reads it |

### Client ids

1. Every `Doc` the core makes, the vault document included, gets 53 random bits from
   `Env::fill_random` each time it is loaded. `Doc::new` and `ClientID::random` draw
   from `fastrand`, which `ManualEnv` cannot seed.
2. A drawn id is drawn again when it is already in the document's state vector (which
   includes every genesis id in it), read from the stored base and tail with
   `encode_state_vector_from_update_v1` before the `Doc` is built. A genesis id is
   therefore never used to write.
3. A client id is never stored. If one were, a restored backup or a copied private
   state would write new items under it at clocks other replicas already hold, and they
   would skip those items as known: text lost without an error.
4. Only a client that writes enters the state vector. Loading, reading and syncing add
   nothing; an editor session that never types adds nothing.
5. A scratch document (the scratch merge, the join's edit) gets its own fresh id each
   time, never the note document's. Its items would otherwise take clocks
   the document has already used.

### Genesis

```text
genesis_id(text) = u64::from_be_bytes(first 8 bytes of
                     SHA-256("robsidian/genesis/v1\0" || utf8(text))) >> 11
genesis(text)    = in a scratch Doc with client_id = genesis_id(text), OffsetKind::Utf16,
                   whose only root is the Y.Text "markdown":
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

A genesis id is shared by every note that starts from the same text, and by every device
that starts one. That is safe because the items it names are the same everywhere:

1. `genesis(t)` is a single `Text::insert(0, t)` into an empty scratch document whose only
   root is `markdown`: one item, client `genesis_id(t)`, clocks `0..len16(t)`, no left or
   right origin, content `t`. Nothing in it depends on the device, the time or the `yrs`
   version; the update encoding only serializes it.
2. It is applied once, to a note document whose state vector is empty, when the note's
   entry is created (in a provisional vault, also when a lazy or a rebuilt document is
   made, and the entry's `genesis` is written then). It is never applied to a document
   that has items. A note held as bytes that becomes UTF-8 is therefore a new entry
   (E22).
3. Nobody writes under a genesis id ([Client ids](#client-ids), rule 2).
4. Different first texts give different ids, unless two of them collide in 53 bits: about
   1 in 9 * 10^15 per pair of different first texts for one note. Accepted.
5. Any change to how the genesis is built (the domain string, the hash, the shift, the
   root name, the single insert) changes the domain string to `robsidian/genesis/v2`, so
   two builds never put different items under one id.

P1-02b pins the golden update for `# Plan\n- one\n` (genesis id 1921648015257371):

```text
01019bded4daa8f7b403000401086d61726b646f776e0d2320506c616e0a2d206f6e650a00
```

and checks it against `yjs` 13.6 as done here (checked with `yjs` 13.6.33): `yjs` reads the
text back, its state vector holds the 53-bit id exactly, a deletion of genesis characters
puts the id in the delete set and syncs to another replica, `Y.UndoManager` undoes over
it with a 53-bit session client, and `yjs` encodes the same document to the same bytes.

**Lazy documents.** While a vault is provisional, a note never edited in the app may have
no stored document: its document would be `genesis(file text)`, and is made when first
needed (an edit, a rename with link rewrites, attaching). An outside change before then
changes the text it will start from, and the entry's `genesis` follows. Once a vault is
attached, every note has a stored document. P1-02b may skip lazy documents.

### Lineage

The lineage (core-api.md, `DocSnapshot.lineage`) names one local Yjs history of a note.
It is a random UUID, minted when the core creates a local history, stored with the
document in private state, never synced. It changes only when the core replaces its
local document instead of merging into it:

| Event | Lineage |
|---|---|
| Import, `create_note`; in a provisional vault, rebuild of a damaged document from its file (an attached vault downloads it again) | new |
| Remote updates, outside changes, repairs, link rewrites | unchanged |
| Attaching to sync, rule R0 (the local history holds only the shared genesis) | unchanged |
| Attaching to sync, rules R1 to R3 (the shared document is taken) | new |
| This note merged into another (it was the loser) | sessions move to the keeper's document and lineage |
| A new leader worker on the web loads the document from private state | unchanged |

An editor that receives `Reset` with the lineage it has keeps its `Y.Doc` and resyncs by
state vector; with another lineage it replaces its `Y.Doc` (E41).

## Text on disk

### Decoding and encoding

A `.md` file's bytes become canonical text and an envelope:

1. A leading UTF-8 BOM (`EF BB BF`) is removed and recorded.
2. The rest must be valid UTF-8. If a new file's bytes are not, the note is **held as
   bytes**: an entry with `genesis` null and a `blob` register, no document, read-only,
   synced like an attachment, with a `Warning` (`notEditable`). If those bytes later
   become UTF-8, the entry is trashed and a new note is created at the same path (E22).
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
| Base | The merge base, one update v1. Its text is the base text |
| Tail | The updates committed since the base, in order. Dirty means not empty |
| Candidate | While a file write is pending: the document's state when the bytes were encoded, and how many tail updates it covers ([Writing the file](#writing-the-file)) |

The base is a state that both the file and the document descend from. After every file
write and every merge that leaves the document's text equal to the file's, it is the
document as of that moment. After a merge by hunks that leaves in-app edits pending, the
base stays where it was until the write that follows at once; it is still an ancestor of
both.

### Detecting a change

The core looks at a file when a watch event names it, when a scan finds its stat
different from the disk record, and when a write with `WriteCondition::Unchanged(stat)`
fails with `StorageError::Changed`. Watch events for one path are coalesced for 300 ms of
quiet before the read, so an editor that saves in several writes is read once.

### Merging a change

Given the file's new bytes:

1. If their SHA-256 equals the disk record's, only the stat changed. Record it. Stop.
2. Decode. If the bytes are not UTF-8, a note that has a document is read-only until they
   are UTF-8 again; its document is kept, and the next UTF-8 version is merged into it as
   an outside change. Stop. Never overwrite the file.
3. If the new text equals the document's current text, record the new disk record, a new
   base (the document's state) and an empty tail. Stop. This is the case of the core's own
   write seen again (E24), of a write cut off by a crash (E25), and of a change another
   device already made and synced (E26a).
4. If the vault is attached and online, fetch the note's pending remote updates (P4-02,
   with a bounded wait), apply them, and go back to step 3 once. A change carried to this
   device by another tool that also syncs the folder (Dropbox, iCloud, Syncthing, git) is
   then usually already in the document, from the device where it was made (E26a).
5. If the document is not dirty, its text is the base text. Diff the current text to the
   new text and apply the operations in one transaction with origin `"disk"`. New base:
   the document's state; the tail stays empty (E18).
6. Otherwise the document has edits the file does not have. Merge by hunks:
   `merge_text(base text, document text, new text)`.
   - If it succeeds, apply its hunks (there may be none) to the document in one
     transaction with origin `"disk"`. If the document's text now equals the new text,
     the new base is the document's state and the tail is emptied. Otherwise the base is
     kept and the file is written at once with the merged text (E26a).
   - If a hunk conflicts, make the **scratch merge**: a scratch `Doc` with a fresh client
     id, the base applied to it. Check that the base's text, encoded with the disk
     record's envelope, has the disk record's SHA-256. Diff the base text to the new
     text, apply the operations to the scratch document, and apply
     `scratch.transact().encode_diff_v1(&base_state_vector)` to the note document with
     origin `"disk"` (E19). Yjs integrates the outside change as if it were concurrent
     with the pending edits: both survive, and where both inserted at one place, the order
     follows Yjs's order of the two clients (E20). New base: the scratch document's
     state, which the document now contains; the tail is unchanged. The file is written
     at once with the merged text.
7. **Record, once.** The update from step 5 or 6, the new base (or the kept one) with the
   tail, and the new disk record are committed in one private-state transaction. The
   update goes to sessions and the sync outbox only after that commit. If the commit
   fails, the document is loaded again from private state. A crash can then lose the
   whole merge, which runs again on the next open, but never keep the update without its
   record, which would make the next open apply the change a second time (E19a).

If the base cannot be read, or its text does not match the disk record in step 6 (private
state damaged, or the base kept by a merge by hunks whose write has not happened yet),
the core does not make a scratch merge: it keeps the document as it is and writes the
file's text as a conflict copy next to it, with a `Warning`.

Every outside change becomes an edit in the note document, whether or not the note is
open, because sync carries only the documents.

`write_file` onto the path of a note goes through the same steps with its bytes as the
new file and origin `"local"` (E23). Agent tools never call it (agent-tools.md). A caller builds the bytes from the file
as it is, so a change made to it outside the app and not merged yet is merged first (with
step 4), without writing the result, and the lock is held through the write. The bytes
are then merged by hunks against the file's text, not the base: the base is behind the
file while a merge by hunks waits for its write, and against the base the outside change
would come in a second time; a flush in between would make the in-app edits look like
text the caller removed. When the base is behind and the merge conflicts, the bytes go to
a conflict copy (Known limit 7) rather than to a scratch merge from that base.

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

### Merging two texts by hunks

`merge_text(base, onto, other)` finds the changes `other` made since `base` that `onto`
lacks. It is used for outside changes (step 6: `onto` is the document, `other` the file)
and when attaching (R2: `onto` is the shared text, `other` the joiner's).

1. If `onto` equals `other`, there is nothing to apply.
2. Diff `onto` to `other` with the note's diff. A **hunk** is a maximal run of removals
   and insertions between two equal runs: a range X of `onto` and the range Y of `other`
   that stands in its place. Either may be empty.
3. Diff `base` to `onto` and `base` to `other`. Each run of these diffs stands for a
   range of the base. A range of one side is **unchanged** on that side when it lies
   inside one equal run of that side's diff; an empty range (a point) is unchanged when
   no base text was removed at that point and the point is not strictly inside an
   insertion. Either way it holds one base range unchanged. A point of a side **can
   stand for** a base point: the one it maps to, or, where base text was removed at it,
   any point from before to after the removal.
4. For each hunk: X unchanged, Y changed, and both ends of Y can stand for the ends of
   X's base range: take Y. Y unchanged, X changed, and both ends of X can stand for the
   ends of Y's base range: keep X. Anything else: the merge **conflicts**, and the caller
   falls back. A hunk with text on one side only is judged at each place it can be
   shifted to over the equal text around it (an insertion of `ab` before `a` is one of
   `ba` after it; at most 256 characters each way, never past its neighbours), since
   the two diffs from the base may place one insertion on either side of that text
   (E28b); one place decides, and two places that decide differently conflict.
5. The hunks taken are applied to the `onto` document in one transaction, at their UTF-16
   positions in `onto`, in ascending order with a running offset.

Text that both sides hold is equal in the diff of step 2 and never forms a hunk, so a
change both sides made identically (one outside change, diffed in on two devices) is kept
once, however the two diffs from the base happened to align it (E28b). The merge never
puts both sides' versions of one place next to each other; at such a place it conflicts.
Judged from the hunk's ranges alone, as first built, a change one side made right at a
hunk's edge let the hunk's two sides stand for different places of the base: the merge
dropped a delete, undid one, or put a hunk in whole although part of it was there already
(P1-02c's random runs). The base ranges of step 4 make those hunks conflict.
A conflict is always safe: the outside change falls back to the scratch merge, the join
to a conflict copy.

### Writing the file

The file write follows storage.md's op log, with P1-02a's records:

1. If the text, encoded with the envelope, has the disk record's SHA-256, there is
   nothing to write: commit a new base (the document's state) and an empty tail, and the
   envelope the bytes decode with into the disk record.
2. Encode it with the envelope.
3. **Op log step 1**, one private-state transaction: the `FileOp::Write { file_id, path,
   old_hash, new_hash }` entry (`old_hash` from the disk record), and the candidate: the
   document's state (`encode_state_as_update_v1(&StateVector::default())`) and the number
   of tail updates it covers. The old base is kept.
4. **Op log step 2**: `Storage::write(path, bytes, WriteCondition::Unchanged(disk_record
   .stat))`. On any storage error nothing was written (storage replaces a file
   atomically): drop the entry and the candidate, so that no later recovery judges the
   file by this write's hashes and candidate. On `StorageError::Changed`, merge the
   outside change first, then start again. A new file (`old_hash` none) whose path a file
   the core does not track holds gets no entry: the flush finds that file first and
   imports it, since a crash after a refused write would leave an entry whose recovery
   took that file for the note's own write changed outside.
5. **Op log step 3**, in memory as soon as step 2 returns, committed with the next
   private-state transaction: the new disk record (the returned `FileStat`, `new_hash`,
   the envelope the written bytes decode with), the candidate as the new base, the tail updates it covers dropped, the
   entry and the candidate removed.

Recovery at open, for a `Write` entry left over (storage.md's table, with P1-02a's
columns):

| The file's hash | Meaning | Action |
|---|---|---|
| `old_hash` | Crashed before step 2 | Drop the entry and the candidate. The document is dirty, so the file is written again as a new op, with the document as it is now (E25 b) |
| `new_hash` | Crashed before step 3 | Step 3: the candidate becomes the base (E25 a) |
| No file, `old_hash` was set | Removed between steps, or lost by a non-atomic backend | As for `old_hash` |
| Anything else | An outside edit raced the write, before or after it | The base for the merge is whichever of the old base and the candidate has a text nearer the file's: fewer grapheme clusters inserted plus deleted by the note's diff, a tie going to the candidate. Merge the file as an outside change against it, then write the merged text as a new op (E25 c, d) |

A tie goes to the candidate because the window after the write (until step 3 is
committed) is longer than the window before it. Both candidates are kept until step 3 is
committed, so the choice is always possible.

On the web, where P0-S1 keeps the files in the same SQLite database as the private state,
steps 3 to 5 are one transaction and no op-log entry is written (storage.md's colocated
path).

## The genesis rule

### Creator and joiners

A vault on a device is provisional until the device attaches it to sync. A vault that is
never synced stays provisional, which costs nothing beyond the first texts below.

1. **The creator** is the first device to attach the vault to sync. It uploads its vault
   document and its note documents as they are (lazy documents are made first). Its ids
   become the shared ids.
2. **A joiner** is a device that attaches a vault it already holds to a vault that is
   already synced (or a device that lost its private state and attaches again). It never
   uploads its provisional vault document. It downloads the shared vault document and
   every note document, plans the join with the function below, and applies the plan.
   Its provisional vault document is then dropped and replaced ids are kept as local
   aliases. Its local `VaultId` is never replaced: it keys the device's private state, and
   the account side names the shared vault with its own id (P4-01). While it attaches, the joiner
   first applies everything open editors have sent and writes every note's file. The UI
   holds open editors read-only until it is done (P4-08): an update made against a
   document the join replaces is refused with `lineageChanged`.
3. **After attaching**, a note's history is created by the device that creates the note,
   with a content-addressed genesis, so that two devices creating a note from the same
   text create the same history.

Matching is done by the joiner on the decrypted vault document. The server never sees
paths, names, ids or genesis ids, and never decides a match.

**First texts.** While a vault is provisional, each note's private-state record keeps its
first text from the moment its document moves past its genesis (written in the same
transaction as that first change). A document at its genesis has its first text as its
text. The first texts are dropped once the vault is attached. R2 needs them.

### Join as a function

```rust
/// Pure: no I/O. Ids, client ids and the date in conflict-copy names come from `env`,
/// so a seeded `ManualEnv` gives the same plan every time.
fn plan_join(local: &Provisional, shared: &Shared, case: CaseMode, env: &dyn Env)
    -> Result<JoinPlan>;

struct Provisional {
    snapshot: Snapshot, view: View,          // the provisional vault, scanned
    notes: BTreeMap<FileId, LocalNote>,      // every note with a document, live or not
    records: BTreeMap<FileId, Record>,       // each file here: its hash and size
}
struct LocalNote { state: Vec<u8>, first: Option<String> }  // first: None at genesis
struct Shared { vault: Vec<u8>, notes: BTreeMap<FileId, Vec<u8>> }

struct JoinPlan {
    vault: Vec<u8>,                          // one update to the shared vault document
    notes: BTreeMap<FileId, NotePlan>,       // by shared id
    local: BTreeMap<FileId, LocalPlan>,      // by local id
    folders: BTreeMap<FolderId, FolderId>,   // local folder -> shared folder
    copies: Vec<ConflictCopy>,               // R3 and file copies, in path order
    trashed: Vec<FileId>,                    // step 6
    rules: BTreeMap<FileId, (Rule, Vec<Applied>)>,
}
enum NotePlan {
    KeepLocal { local, apply },              // R0: apply the shared state; lineage kept
    Take { local, rule, base, tail, applied }, // R1, R2: the base and tail to store
    TakeWithCopy { local, copy },            // R3: the local text is in `copies`
}
enum LocalPlan { Matched(shared), Copied { alias, copy }, Kept, Dropped(Option<alias>) }
```

The joiner commits a plan in one private-state transaction: the vault document replaced
by the shared one with the plan's update; each matched note's document kept under the
shared id (R0) or taken (R1, R2: the base and tail the plan names); every other shared
document stored as received; each note copy's document; disk records re-keyed or given to
the copies; the local aliases; folder ids; the list of copies; and `attached`. Files then
follow the view through the op log, as after any remote change: a copy's file is the
local file, moved to the copy's name with its bytes and envelope, and the shared notes'
files are written after it, an R3 note's in the envelope its local file had. A crash
before the commit leaves the provisional vault as it was, and the join runs again from
the start; one after it is finished by the op log and the after-change step at open. No
step changes a file that private state does not already describe, so there is no
half-applied plan to resume and no edit is made twice (decision 16).

The join is refused, retryably (`busy`), while a note cannot be written first or a
matched shared note's document has not arrived.

### Matching

1. Scan the local storage, so that the provisional state is current (before planning).
2. Match each local file to the visible shared file at the same path (exact, then by key).
   Only visible entries are matched, so a twin group meets the join through its keeper.
   Step 4 runs this again, by name, for the files in a folder it pairs through notes
   (P1-02o).
3. Among the files still unmatched on both sides, match a local note to a shared note
   with the same non-null genesis when each is the only one with it on its side, unless
   both [first paths](#words-used-here) are known and differ (by key). A note's first
   path is its `first`, or for an entry a format-3 core made, the one its registers show.
   Two notes created at two paths are two notes, even when they started from one text,
   as notes made from one template do, whatever was renamed or moved since (E32b). A note
   and its own copy were created at one path, so they are matched however either side
   renamed or moved it, or a folder above it (E32, E32a, E32c). An entry without `first`
   that was renamed or moved has an unknown first path, and the pair is matched.
   [Why step 3 compares first paths](#why-step-3-compares-first-paths) says what this
   gives up. For its `name` and `parent` registers, one at a time:
   - local `base` 0 (the joiner never changed it): adopt the shared value; the joiner's
     file moves (E32a);
   - local `base` above 0 and shared `base` 0 (only the joiner changed it): write the
     joiner's value onto the shared register as a user rename (E32);
   - both above 0: the shared value stays, and the joiner's file moves.
4. Match folders by path (exact, then by key). Then pair the folders still unmatched on
   both sides through the notes step 3 matched (P1-02o). A matched note whose two first
   paths are known, and whose `parent` neither side wrote (`base` 0 on both), is still in
   the folder it was made in on each side. Both folders were then at the folder of its
   first path, so they are one folder: a vote. The vote goes on to the folders above, one
   level at a time, while the registers show they were above the note when it was made.
   A local folder and a shared folder are paired when every vote of each names the other.
   A local folder still unmatched in a paired folder is matched to the child of the paired
   shared folder with its name (exact, then by key), and so on below. For a folder paired
   through notes, its `name` and `parent` registers are read as step 3 reads a note's, the
   parent mapped through the plan: the joiner's value is written only where only the
   joiner changed it. Local folders still unmatched are created, with `base` 1 on a
   register the joiner wrote, as step 5 adds a note. Then step 2 runs again in each pair
   made through notes or below one: a local file still unmatched is matched to the
   unmatched visible shared file of its name in the paired folder. That is how
   attachments, notes with an empty first text, notes held as bytes and notes whose first
   text another note has too follow their folder (E32c, E32e).
   [Why step 4 pairs folders through notes](#why-step-4-pairs-folders-through-notes) has
   the walk up and says what this gives up.
5. Local files still unmatched are added as new shared entries with their own ids. A note
   among them with a genesis takes the joiner's first path as its `first`, so a later
   joiner reads where it was created (P1-02s). It is added with `base` 1 on a register
   the joiner wrote: its `name` when the joiner renamed it, its `parent` when the joiner
   moved it, so that `base` stays true for step 3's registers and the twin merge. The
   other register stays at `base` 0, so that a later joiner's rename or move of the note
   is still written there (step 3). A note the joiner knows no first path of (an entry a
   format-3 core made, renamed or moved since) gets no `first`, and also `base` 1 on its
   `parent` when neither register changed and a folder above it renamed after it was
   made, a repair or the view moved it, so that its first path stays unknown (P1-02i).
   Shared files not matched are written to local storage.
6. A note the joiner deleted while provisional is matched to a shared note by the path it
   had (by its name in the paired shared folder when the folder its `parent` names was
   paired through notes or below one) and its genesis. If that shared note's document is at its genesis, the joiner
   trashes it in the shared vault (E33). If the shared note was edited, the delete is
   dropped: an edit wins over a concurrent delete. A note deleted while provisional is
   never uploaded: its document and record are dropped, its file stays in `.trash/`, and
   when it was matched its id is an alias of the shared note.
7. For each matched note, apply the first rule that fits. In these comparisons a null
   genesis stands for the empty text. The shared document, its text and its state are
   the note's merged with every member of its written group (the marks in the vault
   document): what the twin merges give it. A merge the view decided and nobody wrote
   moves no text ([Twin groups](#twin-groups), rule 4), so the keeper's own document is
   read then.

| Rule | When | What the joiner does | Lineage |
|---|---|---|---|
| R0 | Local and shared `genesis` are equal and not null, and the local document is at its genesis | Keep the local document and apply the shared state to it. It holds nothing the shared one lacks, so it uploads nothing (E27) | kept |
| R1 | Local text equals shared text | Take the shared document. Nothing to diff (E28a, E29) | new |
| R2 | A common base is known, and `merge_text(base, shared text, local text)` does not conflict. The base is: the first text, when the genesis ids are equal; the shared text, when `genesis_id(shared text)` equals the local genesis (the shared note still holds the joiner's first text); the local text, when `genesis_id(local text)` equals the shared genesis (the joiner holds the shared note's first text, so its file is an ancestor of the shared note). Genesis ids are content-addressed, so the bases known are one text, except when each side's text is the other side's first text: no base is known then | Take the shared document and apply the hunks taken as one update with origin `"sync"`, made on a scratch copy with a fresh client id. There may be none (E28, E28b, E28c, E30, E30a). The stored base is the base's state, which the shared document holds | new |
| R3 | Otherwise | Take the shared document at the path, and create a new note `stem (conflict YYYY-MM-DD).md` holding the local text, the date being today's UTC date (E28c, E31) | new |

A join sends one `Warning` (`conflictCopy`) with its first copy's path, in path order, and
its result lists every copy. The list is kept in private state, and the warning is sent
again at each open until the copies are acknowledged.

Files without a document (attachments, notes held as bytes): an equal `hash` takes the
shared entry; otherwise the shared one stays and the local file becomes a conflict copy of
its own kind. A matched pair where one side is a note with a document and the other is
bytes gives a copy of the local file in its own form too. Until P4-09 brings the shared
bytes, the path of a copied file is empty on the joiner.

### Why R0 is limited to a local history at its genesis

Merging histories is right only when the two histories share nothing but the genesis
items. A folder synced by another tool breaks that: A and B import the same vault on
Monday, Dropbox delivers Tuesday's edit to both folders, and each device diffs it in
under its own client id. The two histories now hold the same text as two different
items, and merging them doubles it (checked: `"Hello world\nTuesday\nTuesday\n"`, E28a).
So R0 keeps the local history only when it holds nothing past the genesis. Every other
case goes through texts: R1 takes the shared text when it is equal, and R2 merges by
hunks, where the text both sides hold is common and kept once (E28b).

### Why the literal two-way diff is not enough

The plan first stated the rule as "every other device diffs its local file in as an
edit". Read literally, as a diff from the shared text to the local text, it loses the
shared side's changes whenever both sides edited before attaching. A imports `Hello
world\n` and makes it `Hello brave world\n`; B imports the same file and makes it `Hello
world!\n`. B's two-way diff against the shared text removes `brave ` (checked: the result
is `"Hello world!\n"`). R2 with the first text as base keeps both (checked: `"Hello brave
world!\n"`). The two-way diff is correct only when the shared text is the joiner's first
text, which is one case of R2.

### Why step 3 compares first paths

Two devices that import one vault create each note at the same path from the same text,
and step 2 matches them there. Step 3 is for notes whose paths differ at the join. When
the two are one note, a side has usually renamed or moved it, or a folder above it, since
it was created at one path on both. When they were created at two paths they are two
notes: most often two notes made from one template on two devices, each under its own
name (E32b). Before P1-02i step 3 paired those too: the joiner's file moved to the shared
note's name, R0 or R2 made one note of the two, and a note was gone although no text was.

So step 3 compares the two notes' first paths. Since P1-02s a note entry with a genesis
keeps its first path in `first`, written once with the entry, and a rename, a move, a
folder renamed above the note or a repair leaves it as it is. Two notes from one template
created at two paths are kept apart whatever moved since, on either side; a note and its
own copy are matched however each side moved it. In detail:

- **Equal first paths.** Two notes whose first paths are known and equal by key are
  matched: they were created at one path.
- **Notes the join adds.** The join adds a joiner's unmatched notes to the shared vault as
  new entries (step 5), with the joiner's own first path as their `first`. A later joiner
  reads it there: a note it holds as it was imported is matched to the one the first
  joiner renamed, and another note from the same template is kept apart. The entry is
  added with `base` 1 on a register the joiner wrote, its `name` when the joiner renamed
  the note, its `parent` when the joiner moved it, so that `base` stays true: step 3's
  registers read it, and a later joiner's rename of a note the first joiner also renamed
  leaves the first joiner's name (E32's third case), while its rename of a note the first
  joiner only moved is written onto the shared `name`, still at `base` 0. The cost: an
  entry with `base` 1 is not untouched, so it is never merged as a twin
  ([When a clash is merged](#when-a-clash-is-merged)), and a clash with an entry of the
  same genesis renames the newer one `Name 1.md` instead. That happens when two joiners
  add one renamed note at one path at the same time, and inside a single join when two
  of the joiner's notes whose paths are equal by key face one shared note: step 2 matches
  one, and the other, if it carries the mark, is added beside it and renamed. A note the
  joiner did not rename or move, under a folder renamed after it was made, gets no mark
  (P1-02i marked its `parent` only to hide its first path).
- **Entries a format-3 core made** have no `first`. Their first path is read from the
  registers, as P1-02i did: `base` 0 along the note's path shows that it was created at
  the path it has, the twin merge's `base` 0 condition read the other way
  ([When a clash is merged](#when-a-clash-is-merged)). Where its registers no longer say
  where it was created, the first path is unknown and step 3 pairs as before.
  - A folder renamed or moved changes the paths of the notes in it without touching
    their registers (E32c), so its registers count, but only when written at or after
    the note's own `rev`: a note made in a folder renamed before it was made was created
    at the path it has. Revs are Lamport counters, so this is exact for a provisional
    vault, which one device wrote.
  - Repairs count as moves, whether written or only decided by the view. The path the
    view shows is compared with the path the registers give exactly, not by key, so a
    file under a folder merged into one named in another case counts as moved. This
    depends on the joiner's storage: a joiner whose storage ignores case sees a clash in
    `a.md` and `A.md`, a rename, and matches the renamed note, where a joiner whose
    storage keeps case keeps it apart. Only the joiner plans, so no two devices disagree.
  - A step 5 entry whose first path the joiner did not know gets no `first` and keeps it
    unknown with `base` 1 on its `parent` also when neither register changed, as P1-02i
    did.

What it gives up is a note whose two copies were created at two paths although they are
one note. It shows twice:

- **Renamed outside the app before a device imported the file.** That device created the
  note at the new path, as a template's note is created under its own name. This covers a
  vault opened at two different roots on two devices (one device's vault is a folder of
  the other's), and a vault reorganized outside the app on one device before its first
  import: then every note whose first text no other note has, which step 3 matched before
  P1-02i, shows twice. Keeping notes apart only when their file names differ by key would
  match those, and would join two notes made from one template under one name in two
  folders; it is left for later.
- **Renamed in the app, and carried by another tool before the other device's import**
  (Known limit 28). A renames `a.md` to `b.md`; a folder-sync tool carries the file to B
  before B imports it, so B creates it at `b.md`. Step 2 matches them at `b.md` unless
  one of them moves again before the join; then their first paths are `a.md` and `b.md`.
  P1-02i matched such a pair, as A's first path was unknown.
- **Renamed outside the app after the import, when the scan reads it as a delete and a
  create**: until P2-04 matches moves by file identity or content, and where that cannot
  pair the files (two vanished files with one content). The entry at the old path is
  trashed and a new one is created at the new path, at its first path (E32d). The join
  treats them as the delete and the create they were recorded as. On the joiner, step 6
  finds the tombstone: a shared note at its genesis is trashed and the rename stands
  (before P1-02i the joiner's file moved back to the old name); an edited one stays, as
  an edit wins over a delete, and both names show. On the creator, the shared entry at
  the old path is a tombstone, and the joiner's copy joins as a note of its own (Known
  limit 14), where step 3 used to match it with the new entry: both names show, and two
  copies edited on both sides stay two notes, where R2 used to merge them.

No text is lost in any case: the user sees the note twice and deletes one. The other way
round, two notes from one template created at one path on two devices (each made as
`Untitled.md` and renamed apart) have one first path, and are matched into one note, as
the twin merge would merge them had they met at that path.

**Crash windows.** None is added. Step 3 reads `first`, the registers and the views of
the two vault documents. `first` is written in the transaction that inserts its entry and
never again. A rename or move commits its registers with its op-log rows before any file
moves, and recovery at open finishes the moves, so no file is at a new path while its
registers still hold the old one. The plan is pure and is committed in one transaction,
as before; step 5's `first` and `base` 1 are part of the plan's one vault update. A crash
before the commit plans again from the same state and decides the same, and after it
step 3 does not run again.

### Why step 4 pairs folders through notes

Two devices that import one vault each create its folders, each under its own
`FolderId`. Step 4 matches them by path. A folder renamed or moved on one side before the
join is at two paths. Before P1-02o it was split: the joiner's folder joined as a folder
of its own. Only the notes step 3 matched followed the shared folder, and when the joiner
had made the rename they went back to the old name. Everything else stayed in the
joiner's folder and showed twice: attachments, notes with an empty first text, notes held
as bytes, and notes whose first text another note has too (Known limit 23 before P1-02o).

A folder has no genesis and no `first`, and its registers say only that it was renamed,
not what it was before. The notes in it say more. A note step 3 matched is one note: one
genesis and one first path. When neither side wrote its `parent` (`base` 0 on both),
each side's folder is the one it was made in, and both were at the folder of its first
path then. So the two folders are one folder, however either was renamed or moved after.

A wrong pair costs more than a split. A split shows entries twice, and the user deletes
one. A wrong pair renames the joiner's folder to an unrelated folder's name and puts its
files there, on every device. So where the evidence is not exact, step 4 does not pair.

**The walk up.** A vote goes on to the folders above the note, one level at a time. It
follows the registers, as a first path read from the registers does:

- It starts at the folder the note's `parent` names, and goes on through each folder's
  own `parent`. A level votes for the visible folder that one resolves to through folder
  merges, so that two notes in the two halves of a merged folder vote for one folder.
- A level holds only while the view shows the entry below it in that folder. A repair the
  view decided counts, whether or not it is written.
- A level holds only while the folder's `name`, when never written (`base` 0), is the
  first path's name at that depth, by key. A folder never renamed still has the name it
  had when the note was made. The walk stops at the first path's depth.
- The walk goes past a folder only when it is its own visible folder, not merged into
  another. The keeper's registers say nothing of where a merged folder was.
- It goes past a folder only while that folder's `parent` was not written since the note
  was made. On the joiner, one device wrote the provisional vault, so `base` 0 or a `rev`
  below the note's is exact: a folder moved before the note was made did not move it, as
  P1-02i's bound says for first paths. On the shared side, several devices wrote it, and
  a `rev` is a Lamport counter: a move at a lower `rev` may come after the note was made.
  There the walk goes past a `parent` at `base` 0 only.

A join keeps `base` true on the folders it adds: a register the joiner wrote is added
with `base` 1, as step 5 adds a note's. Without it, a folder an earlier joiner renamed or
moved would read as never written: a later joiner's walk would go through it, and its
rename would be written over the earlier joiner's.

The rules:

- **Paths first.** Folders are matched by path as before, and only folders unmatched on
  both sides are paired through notes. A folder that the other side made at the old name
  keeps it: the joiner's folder is matched to it by path, and a note that names the
  renamed folder is no vote. A vote stops at the first folder matched by path on either
  side.
- **Votes before names below a pair.** Below a folder paired through notes, every pair
  through notes is made before the folders left are matched by name. Say the creator
  renamed `Projects`, moved `Projects/2025` to the root, and made a new `2025` in the
  renamed folder. The joiner's `2025` holds a note made in it, so it goes with the moved
  one. A vote is a note made in the folder; a name is only a name. At the top, a path
  comes first, since a join where no folder was renamed must plan as before.
- **Every vote agrees.** A note gives one vote for each level it reaches. A local folder
  and a shared folder are paired when all the votes of each name the other. Votes that
  disagree come from a folder that holds notes made in two folders of the other side,
  each at that path at some time. No rule picks one, so neither is paired.
- **Known first paths only.** A note whose first path is not known on a side (an entry a
  format-3 core made, renamed or moved, or under a folder renamed after it) is no vote:
  step 3 matched it because nothing kept it apart, not because it was made at one path.
- **Below a pair, by name.** A local folder still unmatched in a paired folder is matched
  to the child of the paired shared folder with its name, and so on below. Step 2 then
  runs again in each such pair: a local file still unmatched is matched to the unmatched
  visible shared file of its name in the paired folder. Each kind keeps its rules: equal
  bytes take the shared entry, other bytes become a conflict copy, and notes take R0 to
  R3. Matching by the paired folder's id and the names in it says what a path in the plan
  would, with less to go wrong.
- **Step 3 first.** Under a folder renamed on one side, a local note is offered to step 3
  first (a shared note with its genesis, anywhere), and only then to the note of its name
  in the paired folder. With known first paths the two agree. With an entry a format-3
  core made they can differ: step 3 may match it to a note elsewhere.
- **Registers as step 3's.** A folder paired through notes has its `name` and `parent`
  read as step 3 reads a note's, the parent mapped through the plan. A rename or move
  only the joiner made is written onto the shared folder as a user rename, as E32 writes
  a note's name. One only the creator made is adopted, and the joiner's folder moves, as
  in E32a. When both made one, the shared value stays. A folder matched by path, or by
  name below a pair, keeps its registers, as a file matched by path does. A name the
  joiner writes can land, with the creator's parent, on a folder already there; the two
  merge (E11), as sync would merge them after the same two writes. A `parent` the joiner
  writes can close a cycle with a move the creator made; the view breaks it at the
  greatest `rev`, which is the join's write, so the creator's move stands.
- **Step 6 reads the pair too.** A note the joiner deleted in a folder paired through
  notes, or below one, is looked for by its name in the paired shared folder. So E33
  holds in a folder renamed on one side.
- **A rename to the client.** A folder paired through notes changes id, and often path,
  at once. The join keeps the joiner's folder in the last events' view under the shared
  id, so a client hears `FolderRenamed`, not a delete and a create.

Step 2's rule holds for these files as at any path: a joiner's note and a shared note of
one name in a paired folder are matched whatever their first paths. Say one side made a
note from a template in the folder before its rename, and the other made one from the
same template, under the same name, after the rename. They were created at two paths,
and step 3 keeps them apart, but they meet at one path after the join, and step 2
matches them, as it matches any two notes at one path. Left to step 5, the twin merge
would join them there anyway: both are `base` 0 with one genesis.

Pairs made through notes are written nowhere. The vault document is unchanged: no key,
and `meta.format` stays 4. A later joiner pairs its folders the same way, through the
notes in the shared vault, the entries an earlier join added included: step 5 gives them
their `first` and keeps their `parent` at `base` 0 unless the joiner moved the note.

Links are not rewritten. The joiner rewrote its own notes when it renamed the folder, and
those texts arrive through R0 to R3. A link in a note only the creator holds that names
the folder by its old path stays as it is, as after E32.

The join reads the provisional vault's snapshot as it is (P1-02p). A remembered register
there reads as the joiner's write (`base` 1), as for notes: a note whose `parent` it is
gives no vote, and step 4 writes or adds it as the joiner's rename or move. The walk up
reads a remembered folder `parent` with the `rev` it was read with. The write that
replaced it is later and unknown, so on the joiner's side such a `parent` can pass the
`rev` bound although it was written after the note, as it can for a first path read from
the registers. A provisional vault gets no updates, so it holds none in practice. The
shared vault is read with nothing remembered: an entry with an absent register is left
out, and gives no vote.

What it gives up is a folder no note speaks for, and one rare wrong pair above a
renamed shared folder (Known limit 30). A folder of attachments alone, or of notes with
an empty first text, is matched by path only, as before P1-02o, and split. So is a
folder whose votes disagree, one whose other side made a folder at its path, and a folder
above where the walk stops. So is a folder renamed outside the app, the most common way,
until P2-04.

**Crash windows.** None is added. The pairs are read from the two vault documents, through
`first` and the registers, and the plan is pure. The plan's folder pairs re-key the
joiner's folder records in the join's one transaction, as path pairs did. The files then
follow the view: the joiner's folder is renamed on its storage with everything in it,
through the op log. A crash before the commit plans again from the same state; a crash
after it is finished by recovery at open.

### When a `FileId` is replaced

1. **In bulk, when a device attaches to a synced vault.** Each local file matched in steps
   2 or 3 takes the shared id. These local ids were never uploaded. The joiner keeps a
   local alias from each old id to the new one: the shared entry it was matched to (for
   R3 and a file copy, the shared entry at the path; for a tombstone, the shared note step
   6 found). An alias is one step and is never removed: a vault is joined once.
2. **At any later time, when two files created at one path are merged** (the view's merge
   rule): the same daily note created offline on two devices (E5), or the same
   attachment added on two. The loser's id may already be uploaded. Its mark
   (`merged:<keeper>`) is the synced alias: every device resolves it to its group's
   keeper. When a group gains a member that comes first, the old keeper's id is replaced
   by that member's too (E5a).

Never otherwise. Each replacement sends `FileIdReplaced { old, new }`, before any message
keyed by the new id, and a `Reset` to sessions of the old id, except after R0: the
joiner's document keeps its lineage under the new id, and its sessions go on (E27).
Every API call that takes a `FileId` resolves it first through the local aliases to its
entry, then through that entry's twin group to the keeper, and fails with `NotFound` only
when neither finds a live or trashed entry (E17).

## Deletion and tombstones

| Case | Rule | Example |
|---|---|---|
| Delete, trash mode | `del:<client> ["trashed", gone]`. Every device moves its local file into its own `.trash/` (Obsidian's folder; a clash there gets ` N`) | E6 |
| Delete, permanent | `del:<client> ["deleted", gone]`. Every device removes its local file | |
| Two deletes at once | Both are kept, each under its writer's key, and each is read on its own: the entry is hidden while one applies, and deleted for good when one that applies is for good. A delete that one made before a change and one after it give one answer whichever key sorts first (P1-02l) | |
| A later delete over an earlier one | It removes the deletes it covers: for a note those whose `gone` its own `gone` contains, for an entry held as bytes those that name its version or one its version settles. Others stay: a delete waiting for the change it saw (E34d) must still apply when that change arrives | |
| Delete outside the app | Written as `trashed`, so other devices keep a copy | E15 |
| Rename and delete at once | The delete wins: `state` is not touched by a rename. The trashed entry keeps the new name, which a restore uses | E6 |
| Edit and delete at once | The edit wins. A device whose note document has items past a delete's `gone` (some client at a higher clock in its state vector than in `gone`) removes that delete's key, and the note comes back with a `Warning` (`resurrected`) when no delete is left that applies. Any device may do it; a removal made twice is one | E7 |
| A delete made at once with a resurrection | The delete stands: the resurrection removes only the deletes it answers, by key, and the new delete has its own (P1-02l) | |
| A restore and a delete at once | The delete stands: a restore removes the deletes it saw | |
| A rename's link rewrite and a delete at once | The delete stands. Items listed in an `rw` range for this note (`[client, from, to]`) are not counted as past `gone`; for a twin group's keeper, neither are those listed for any member of its group, since a rewrite in a member reaches the keeper with the same item ids | E7a |
| Other automatic edits and a delete at once | L3 fixes, the application of a twin merge and a join's edit do bring the note back: the last two carry user text, and L3 fixes are rare | |
| A twin merged while it is deleted, trashed or restored, or edited past its delete | The merge stands: the mark is not in `state`, and a member's `state` is not read. Its edits go to the keeper; a delete of the keeper itself stands unless they are past it ([Twin groups](#twin-groups)) | E5b |
| An edit that only deletes text, at the same time as the delete | Deleting text adds no item and does not move the state vector (checked), so the note stays deleted | |
| Attachment changed and deleted at once | The change wins. A delete of an entry held as bytes whose `blob` is not the version the delete names does not apply, so the entry is live in the view on every device when no other delete applies, with a `Warning` (`resurrected`); the delete is taken away when the change descends from the version it named; the device that wrote the new bytes keeps its file. Trash and permanent deletes alike ([Attachments](#attachments), rule 6) | E34a |
| A delete that saw a change reaches a device before that change | The device's `blob` is not the one the delete saw (it changed the bytes itself, or still has the version that change replaced), so its hash is not `gone` and the view shows the entry for now; `gone` is not in that `blob`'s `seen`, so nothing is written. When the change arrives and wins the register, its hash is `gone` and the delete stands; bytes of the device's own that lost become its copy | E34d |
| Attachment changed on one device, and changed and then deleted on another | The delete names the other change's hash, and that change won the `blob` register: the entry stays deleted. The first change lost the register to a write that had not seen it, so its device keeps its bytes as a conflict copy, as in E34, instead of trashing or removing them ([Attachments](#attachments), rule 3) | E34b |
| A note whose file is not UTF-8 any more, deleted for good on another device | Its record is suspended: those bytes are in no document, and the delete named only the note's text. The device that holds them keeps them as a conflict copy, `stem (conflict YYYY-MM-DD).md`, a note held as bytes made as E34's copies are; when the copy cannot be written, the file stays where it is. A delete to the trash moves the file into `.trash/` as for any note, and a delete for good made on that device removes it with the delete (P1-02m) | E22a |
| A device receives a delete while its file has an outside change not yet merged | It merges the change first. That change is past `gone`, so the note comes back; for an entry held as bytes the merge writes its `blob`, whose hash is then not `gone`, and it comes back too | E34a |
| Restore from trash | Every delete of the entry this device holds is removed; the file moves back; clash rules apply | |
| Folder delete and a new file in it at once | The new file stays; the folder shows again (view step 3) | E12 |

`gone` is written only from the note document as the deleting device holds it in full:
everything in its private state and everything applied in memory. A device that does not
hold the note's document yet (the first download of an attached vault is still running)
downloads it first; offline, the delete is refused with a retryable error (`busy`,
`syncPending`) (E6a). A `gone` taken from a partial document would make every edit the
device had not loaded look concurrent and bring the note back.

Before removing or trashing a file because of a remote delete, a device checks that the
file's SHA-256 still matches its disk record; a changed file is merged first, which for
an entry held as bytes writes its `blob` (and takes away the deletes its version settles,
rule 6 of [Attachments](#attachments)) and so brings it back. A file held as bytes is then removed
or trashed only when its disk record's hash is the `blob` register's or in its `seen`:
bytes the delete's replica named, or bytes a change it named had replaced. Any other file
is bytes no other device has seen, and becomes a conflict copy; when the copy cannot be
written, the file stays where it is (P1-02h). A local delete of an entry held as bytes
merges an outside change of its file first, so its `gone` names the bytes the user has.
A note's file whose record is suspended (not UTF-8 any more) holds bytes no document has,
so a delete for good from another device makes it a copy held as bytes rather than
removing it; `delete` and `delete_folder` remove it after their commit when the delete is
made on this device and the file still matches its record (E22a, P1-02m). A twin group's
member whose record is suspended is kept the same way when it leaves the view: its text is
in the keeper, but those bytes are not, so its file becomes a copy held as bytes beside the
keeper instead of being removed (P1-02r).

In v1 tombstones are never removed from the vault document, and a device keeps the note
document of a trashed note so that it can be restored. A device may drop the document of
a permanently deleted note; if the note comes back, it downloads the document again, so
P4-02 keeps the history of tombstoned notes. Tombstones are purged only when P4-02 can
tell that every device has seen the delete; until then they and their documents grow. A
twin group's member is not a tombstone while its keeper is live, whatever its own
`state`: its document is kept until it has been applied to the keeper on every device.
An entry that carries a mark, or that a mark names, is never purged: in E5a, purging
`f:c` would split `{f:a, f:b, f:c}` into two visible notes that share text.

## Attachments

Every file whose extension is not `md` (compared without case) is an attachment.

1. An attachment has a file entry with `kind: "attachment"` and a `blob` register, and no
   Yjs document. Renames, moves, deletes, folders and clashes follow the same rules as
   notes.
2. A change to its content, inside or outside the app, writes `blob [hash, size, seen]`:
   SHA-256 (streamed for large files), the size, and `seen`: the hash it replaced
   followed by that value's own `seen`, at most 8 hashes.
3. Concurrent changes: the register settles on one writer. A device whose write lost
   knows it when the register holds another hash and its own hash is not in the winner's
   `seen` (the winner had not seen its version). It writes its bytes as a new attachment
   `stem (conflict YYYY-MM-DD).ext` (UTC date). Only it holds those bytes for certain, so only it
   does this (E34). A winner that wrote more than 8 times after seeing the loser's version
   causes one needless conflict copy, never a lost version. The device knows its write
   from its disk record, which holds the hash of the bytes it wrote or read: after every
   vault change, a visible file with no document whose record's hash is neither the
   register's nor in its `seen` becomes the copy. Its record and file move to the copy's
   entry, so the check fires once, and the original's path stays empty there until P4-09
   fetches the winner's bytes. Bytes fetched from another device are not this device's
   writes: P4-09 marks their records so that they make no copy. The check covers every
   file held as bytes that has a record here, whatever its entry's state: a visible
   entry, a trashed or deleted one (whose file would otherwise go to `.trash/` or be
   removed, E34b), and a twin group's member, against its keeper's `blob` (rule 4). The
   copy is made next to its entry: at the entry's path when the entry is visible, else in
   the folder its `parent` register names, under its `name` register. A deleted folder
   then shows again, as with any new file in it (E12).
4. Two attachments added at one path with the same hash are merged with a mark (E35). A
   member whose bytes its device changed after the merge, before it saw the merge, is
   hidden with the member; that device keeps its bytes as a copy, as in rule 3. Until the
   mark is written the merge is the view's, and on a device where the keeper has no file
   the member's file stands for it ([Twin groups](#twin-groups), rule 5). When the keeper
   is trashed or deleted before the mark, the merge dissolves and the member shows again
   at that path: a trashed or deleted attachment whose file is at the path of a visible
   attachment with the same hash and no file here gives that file back to it. The file
   stays where it is, and is neither moved into `.trash/` nor removed; the keeper has no
   file on that device, as under Known limit 19, and its bytes are the member's (P1-02n).
5. How the bytes travel is P4-09's. P4-02 must not use the plain SHA-256 to address blobs
   on the server, where it would let the server confirm a guessed file.
6. Changed and deleted at once, the change wins (P1-02h, P1-02l). A delete of an entry
   held as bytes names a **version**: as its `gone`, the hash its `blob` register holds on
   the deleting device, and that register's `seen` with it, whether or not the bytes have
   arrived there. The delete applies while the `blob` register holds that version, hash
   and `seen` alike. A `blob` that is another version was written by a change the delete's
   replica did not hold, a change back to the bytes it named included (a new version, with
   a longer `seen`). When no delete of the entry applies, the view counts it as live on
   every device, with a `resurrected` warning, like a note edited past its delete (E34a).
   A delete is **settled**, and taken away, when the `blob` proves it descends from the
   version the delete named: from some place in `seen` where it holds `gone`, `seen` is
   the delete's chain (`gone` followed by the delete's `seen`, with repeats next to each
   other dropped, as a write does) to the chain's end, or to the end of a `seen` cut at
   eight. A `seen` that ends early proves nothing: that `blob` may be older than the
   version named (the advisor's B1). Otherwise the device may not hold yet the change the
   delete saw (E34d), and taking the delete away would undo a delete that saw it; the view
   shows the entry with nothing written, and the delete stays. A format-2 delete, which
   has no `seen`, names its version by the hash alone and is settled when `gone` is in
   `seen`, as P1-02h read it. A change of bytes takes away, in its own transaction, the
   deletes its new version settles. The device that wrote the new bytes keeps its file
   where it is. A device that removed or trashed its file has none until P4-09 fetches
   the bytes, as for any change made elsewhere. Where the change lost the `blob` register
   to a write the delete's replica named, the delete applies, and rule 3 keeps the losing
   bytes as a conflict copy on the device that wrote them (E34b). So a delete removes only
   bytes its replica named, or bytes a change it named had replaced. On a device whose
   bytes are stale, those can be bytes its user never saw (P4-09's row). Two writes of the
   same bytes over one version make one version (`seen` drops the repeat), and a delete
   whose version comes back after the same nine hashes again applies to it: both are
   bytes the delete named. The cut at eight errs the other way too: after nine or more
   writes that alternate two versions, a delete of the last reaching a device one write
   behind finds a `seen` that starts as the delete's chain does, so it counts as settled
   and is taken away there (E34d's order; the advisor's review 2, N2).

## Links and renames (P1-08a)

The text of a link is note text. Rewriting links is an edit to other notes' documents,
which sync carries separately from the rename in the vault document. The rules keep any
text edit from being made by two devices:

1. **L1.** Links are rewritten only by the device where the user renamed or moved the
   file or folder, at that moment, as edits with origin `"local"`: one transaction per
   rewritten note. Only the path segment that changed is rewritten (`Foo` in `[[Foo]]` or
   `[[Work/Foo|alias]]`; `Work` for a folder rename), and it is replaced whole with
   `remove_range` and `insert`, never diffed character by character. Notes that are
   trashed or deleted are skipped. The register written by the rename records the
   rewrites in `rw`: for each rewritten note, the core's client id in that note's
   document and the clock range the rewrite used. The device also keeps a private
   journal (P1-08c): the registers its rename wrote, and for each rewritten span, the ids
   of the characters it inserted, the file the link names, the path it named and the
   link's path as written. L1 needs the renaming device to hold every live note's
   document, which P4-02 guarantees for an attached vault; until the first download is
   complete, a rename with link updates is refused like a delete (`syncPending`).
   Two more rules come with L3 (P1-08c). **Carry-forward**: a rename with link updates
   also rewrites this device's own journal spans for the moved file that stand in a link
   the rename leaves alone and that does not name the file (a rewrite still waiting for
   L3, or one whose loser's mend has not come): it rewrites the link as that span wrote
   it. **Guard**: a link that holds characters this device's journal lists for another
   visible file, or a rewrite a clash repair's register lists, and that names some other
   file now (for a repair's, a file of the name the repair moved its file away from), is
   left alone: a concurrent rename or the repair moved one of the two, and L3 mends it.
   A rename that replaces a repair's name register keeps the rewrites it lists in the
   rename's journal entry, and the guard goes on reading them there; a new rename of the
   file takes them into its own entry. A register's own `rw` guards nothing else: it
   also lists links to other files the rename rewrote so that they keep naming them.
   **Wait**: a rename that would edit a note in which a register lists a rewrite that has
   not arrived here yet is refused as `busy`, retryable: it could read a link as it was
   before that rewrite. **Inherit**: the register a rename with link updates writes lists
   its own rewrites, and, for each note it did not rewrite, the range the registers it
   replaces list there: those characters were written for this entry. A rename without
   link updates lists none. A new rename of an entry drops this device's older journal
   entries for it: it read every link anew.
2. **L2.** A device never rewrites links because of a rename it received. If it did, two
   devices would insert the same new name and the link would read `[[BarBar]]`.
3. **L3.** After every change of the vault document, the device reads each journal
   entry whose context changed (its registers, its twin group's keeper, the documents
   and paths its spans read). A rename **holds** while every register it wrote still
   holds that write and its file is its group's keeper; otherwise it is **displaced**.
   It is **lost** when a user's write whose `base` is lower than its `rev` displaced it
   (that write had not seen it), or when its file is a member of a group whose keeper is
   another entry (Known limit 10). Each span is read in the document of its note's
   written group keeper (a member's characters are the same items there), and only spans
   whose inserted characters all still stand, side by side, inside one link's path:
   - **Twins** (Known limit 12 before P1-08c): two spans of one rename from two notes in
     one link, written in two twins before the mark that joins them. All but one are
     deleted: the span of the keeper's own document first, else the smallest note's.
   - A displaced rename first waits until each note listed in the `rw` of the registers
     that stand has reached the end of the range given there, so that it sees those
     rewrites. Then, in each span whose link does not name the file:
     - **A register that replaced its write lists its own range for the note**: a repair
       (E38), or a later rename that inherited the range because it could not rewrite
       those characters. That register stands for its rename, so it rewrites its own
       characters from the link as it wrote it to the file's path now (`Roadmap` to
       `Roadmap 1`).
     - **The link holds a rewrite listed by a user's write that stands** (E37): it
       replaces its own characters with what makes the link name the file with the
       winner's characters (nothing at all first), else deletes them.
     - **The link holds a rewrite a repair carries for another rename**: it deletes its
       own; that rename mends the rest.
     - **Other characters came into the link** since it wrote it (another rewrite whose
       write no register lists any more, or the user's): only a fill that makes the link
       name the file is made.
     - **The link is as it wrote it**: when lost, it replaces its own characters with the
       file's segment now (E37's `Z`, E5a's dropped rename); otherwise nothing. A later
       write may have seen the rename, and that device chose what its links say.
   - A span whose text is no longer exactly its own inserted characters (the user edited
     the link, or another rewrite replaced it) is left alone and leaves the journal.

   L3's edits are made with origin `sync`, like a repair's, one transaction per note,
   committed with the journal entry as it becomes (decision 16); the characters they
   insert are spans of the same entry. A note not visible, not here yet or suspended is
   skipped until that changes.
4. **L4.** A link written to the old name on another device while the rename happened is
   not rewritten by anyone. It shows as unresolved, as it would in Obsidian, and the index
   (P1-04a) reports it (E39). There is no redirect from old names in v1.

The journal is kept for 90 days after the rename reached the server (P4-02 can say when).
Until P4-02, an entry is dropped when none of its spans stands any more and it keeps no
repair's rewrites, its entry leaves the vault document, or a join replaces the vault. Three or more concurrent renames
of one note, each rewriting the same link, are fixed only on a best-effort basis: the link
can end with two names or none, and the index reports it as unresolved. The review
accepted this; link rewrites are not held until the rename has reached the server.

A rename with link rewrites touches several documents, which no single Yjs transaction
covers. P1-08a writes the plan of the rename to private state before the first write, and
commits each note's rewrite with its progress mark (decision 16), so that a restart
finishes the plan without rewriting a note twice.

As built (P1-08a): every note's rewrite and the rename itself are committed in one
private-state transaction, which gives the same guarantee without a plan row: a crash
leaves the rename with all its rewrites or none. L1, L2, L4, `rw` and the E7a rule are
built; the journal and L3 (E37, E38) are not, and are row P1-08c, before sync is
switched on (link-resolution.md, "Rewriting links", "Not done here").

As built (P1-08c): the journal, L3, the carry-forward and the guard, as above. The rename
writes its journal entry in its own transaction. A repair carries the `rw` of the register
it replaces. [Changes made by P1-08c](#changes-made-by-p1-08c) lists what differs from the
first version of L3.

Obsidian running on the same folder (desktop) rewrites links for renames made in
Obsidian. The core sees those as outside changes: a move matched by identity, and edits to
the linking notes. Nothing is rewritten twice.

## Undo (P1-05a)

1. Undo lives in the editor: a `yjs` `Y.UndoManager` on the editor's `Y.Text`, driven by
   `yUndoManagerKeymap` from `y-codemirror.next`. P1-05a leaves CodeMirror's `history()`
   extension out, so that only one undo stack exists (P0-S4 kept it under a keymap of
   higher precedence). It tracks the editor's own transactions (the binding's
   `YSyncConfig` origin).
2. `Y.UndoManager` tracks transactions with a `null` origin by default
   (`trackedOrigins = new Set([null])` in `yjs` 13.6). The editor applies every update from
   the core with its own origin, a unique object never added to `trackedOrigins`:
   `const CORE = Symbol('robsidian-core')`, `Y.applyUpdate(doc, update, CORE)`. Checked
   with `yjs` 13.6.33: when another tab's text arrives with `CORE`, undo removes only the
   editor's own text; when it arrives with `null`, undo removes the other tab's text too.
3. Everything the core sends is therefore off the stack: other tabs, outside changes,
   sync, repairs, link rewrites. The exception is an accepted agent edit (point 6). Undo removes only text this editor
   inserted and puts back only text this editor deleted (E40). Undoing a delete inserts new
   items with the old text, so the core's GC of deleted text does not affect undo.
4. A `Reset` with the same lineage keeps the editor's `Y.Doc`, so its undo stack survives.
   With a new lineage the `Y.Doc` and its stack are replaced (E41).
5. The core runs no `yrs::UndoManager` in v1. A rename is undone by renaming back. If a
   later row needs one (P3-06a, P3-09), it passes `undo::Options { timestamp, .. }` from
   `Env`: `UndoManager::new` and `Options::default` are not built for `wasm32`.
6. An accepted agent edit (`Vault::accept_edit`, P3-06a, or `accept_edit_hunks`, P3-09),
   applied by the core with API origin `Agent` and `yrs` tag `"local"`, can be undone with
   the editor's undo (P3-09). The editor applies an update with origin `Agent` with
   `ACCEPTED`, an origin its `Y.UndoManager` tracks, after `stopCapturing()` and followed by
   another, so one accept is one undo step. The undo is a local edit that goes to the core
   with `applyUpdate`; the accepted update itself is never sent back. The core still runs no
   undo manager. See agent-tools.md, "Origin and undo".
7. As built (P1-05a, `apps/web/src/editor/yjs/`): the editor's `Y.UndoManager` starts with
   `trackedOrigins` empty and `yCollab` adds its own sync origin, so not even a `null`
   origin is tracked. `Y.UndoManager` groups only by time, so a new undo step also starts
   when the CodeMirror user event changes (typing, then a paste), as CodeMirror's history
   does. The editor commands `editor:undo` and `editor:redo` go to this manager, and to
   CodeMirror's history only in single-file tabs, which keep `history()`. The in-memory
   stand-in vault uses the same binding over a `Y.Doc` per path.

## What is stored where

### Places

| Data | Where | Synced | Source of truth for |
|---|---|---|---|
| `.md` files and attachments | The vault folder (`VaultConfig.files`): a real folder natively, OPFS SQLite rows on the web (P0-S1) | as note documents and blobs | What a note says and what Obsidian sees |
| Vault document: a base update plus a tail of updates | Private state (`VaultConfig.state`), keyed by `VaultId`, outside the vault folder | yes | Ids, names, folders, tombstones |
| Per note: lineage, base, tail, candidate (while a write is pending), first text (provisional vaults) | Private state | the updates are | History and merging |
| Per file: local path, disk record (stat, version token, identity, SHA-256, envelope) | Private state | no | What this device last read or wrote |
| Remembered registers: the `name` or `parent` this device read last for an entry whose key is absent (P1-02p) | Private state, one `dm_meta` row, stored with the vault update that made them absent | no | Where the entry is on this device until the write that replaced the key arrives |
| The link-rewrite journal: for each rename or move with link rewrites, the registers it wrote, its spans, and the rewrites of a repair it replaced (P1-08c) | Private state, one `dm_journal` row per rename, stored in the rename's transaction and with each L3 mend | no | What L3 may mend: the characters this device's renames wrote |
| Local aliases, pending multi-document operations, join progress, the op log | Private state | no | |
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
   decides (P0-S1 measured 2.4 ms per commit). Edits the core derives from texts are
   committed with their records instead (decision 16).
2. The file is written after the debounce, as in [Writing the file](#writing-the-file).
3. On open, the op-log recovery runs first (storage.md). Then each note is checked
   against its disk record: same stat and not dirty, nothing to do; same stat and dirty,
   write the file; different stat, merge as an outside change. The document is the base
   plus the tail, applied in order (E26).

### Compaction and garbage collection

1. The stored document is its base plus its tail. The base moves only when a file write
   or a merge is recorded; it is then encoded again from the document, with GC applied.
   There is no other compaction base.
2. When the tail passes 500 updates or 1 MiB, it is replaced by one update made with
   `merge_updates_v1`. The updates a pending candidate covers are merged on their own, so
   that its count stays right. The base is left alone, because it must stay the state the
   file was last merged against.
3. Yjs GC is on: deleted text is dropped at commit. What stays per deleted run is an id
   and a length.
4. A synced document is never started again from its current text to make it smaller.
   Devices that are behind hold items that point at the old ids, and a fresh start would
   double their text. P4-02 snapshots are merged updates (`merge_updates_v1`) of the same
   history.
5. GC is a local setting: a replica with GC off merges with replicas with GC on, but does
   not get text deleted before it saw it. Note history (P5-07a) can therefore choose
   `skip_gc: true` on one device, or keep text versions, without changing this note.
6. Each client id that ever wrote stays in the document's state vector, about 10 bytes
   each. A new client per load per device, plus one per editor session that types, adds
   up over years of daily edits. P1-16b measures it (open questions).

## Worked examples

Names used below: devices A and B. In the vault document, A's session client is 101 and
B's is 202. In note documents, A's client is 11 and B's is 22, and where both insert at one
place from the same state, A's text comes first. For two writes of one register made from
the same state, the higher client wins, so B's value wins; in general the rules and the
tests read the register instead of predicting the winner. `f:x` is a `FileId`, `d:x` a
`FolderId`, `g(t)` the genesis id of `t`. A register is written `name ["Bar.md", 5, 4,
user]` for `[value, rev, base, by]`. Unless a case says otherwise, A and B start with the
same synced state, work offline, and then exchange all updates. The results marked
"checked" were run against `yrs` 0.28.2 and `similar` 3.2.1 in a throwaway program, and
the `yjs` ones against `yjs` 13.6.33.

Each example names, in brackets, the row whose tests cover it. Examples marked [P1-02b]
are the cases the note assigns to P1-02b; those marked [P1-02d] (attaching and
attachment conflicts, split from P1-02b) are that row's; the others need a later row.

### Path map

**E1. Create a note in a new folder.** [P1-02b]
Before: an empty vault on A, highest `rev` 0.
Operation: `create_note("Inbox/Idea.md", "# Idea\n")`.
After: one vault transaction inserts `d:in {name ["Inbox", 1, 0, user], parent ["", 1, 0,
user], state ["live"]}` and `f:id {kind note, name ["Idea.md", 1, 0, user], parent
[d:in, 1, 0, user], state ["live"], genesis g("# Idea\n")}`. The note document applies
`genesis("# Idea\n")`: one item, client `g("# Idea\n")`, clocks 0 to 6. The file
`Inbox/Idea.md` holds the 7 bytes `# Idea\n`. Events: a folder-created event,
`EntryCreated` with origin `Local`.

**E2. Concurrent renames of one note.** [P1-02b]
Before: `f:n {name ["Foo.md", 4, 0, user]}`.
Operations: A renames it to `Bar.md` (`name ["Bar.md", 5, 4, user]`); B renames it to
`Baz.md` (`name ["Baz.md", 5, 4, user]`).
After: the register holds `["Baz.md", 5, 4, user]` on both (checked). A moves its file
from `Bar.md` to `Baz.md` and sends `EntryRenamed {from "Bar.md", to "Baz.md", origin
Sync}`.

**E3. Rename and move of one note at once.** [P1-02b]
Before: `f:n {name ["Foo.md", 4, 0, user], parent ["", 4, 0, user]}`, folder `d:ar
"Archive"`.
Operations: A renames it to `Qux.md`; B moves it to `d:ar`.
After: `name ["Qux.md", 6, 5, user]` (A's) and `parent [d:ar, 6, 4, user]` (B's), each with
its own metadata: the file is `Archive/Qux.md` on both. The two writes are different
registers, so both stick (checked).

**E4. Two notes take one path.** [P1-02b]
Before: `f:a {name ["Plan.md", 3, 0, user]}`, highest `rev` 8 on B, 6 on A.
Operations: A creates `Roadmap.md` (`f:r`, `rev` 7, `genesis g("# Roadmap\n")`). B
renames `f:a` to `Roadmap.md` (`name ["Roadmap.md", 9, 3, user]`).
After: both are visible at `Roadmap.md`. The keeper is the smaller `(rev, id)`: `f:r`
(7). `f:a` is not eligible for a merge (its `name` base is 3, and another genesis), so a
repair writes `f:a name ["Roadmap 1.md", 10, 9, repair]`. Files: `Roadmap.md` (A's new
note) and `Roadmap 1.md` (the old Plan). Both devices compute the same repair; the second
write is equal and changes nothing. Each device sends `EntryRenamed` for `f:a` and a
`Warning` (`collisionRenamed`).

**E5. The same daily note created on two devices.** [P1-02b]
Before: the folder `Daily` exists; the daily template fills to
`T = "# 2026-12-02\n\n## Log\n\n## Tasks\n"`.
Operations: A creates `Daily/2026-12-02.md` from `T` as `f:da` with `rev` 4; B creates it
as `f:db` with `rev` 6. Both have `genesis g(T)` and `base` 0 in both registers. A types
`- call Ana\n` after `## Log\n`. B appends `- [ ] buy milk\n`.
After: the two clash. Same non-null genesis and all bases 0: merged. Keeper `f:da` (`rev`
4 is smaller than 6). A device holding both documents applies `f:db`'s state to `f:da`'s
document: the text is `"# 2026-12-02\n\n## Log\n- call Ana\n\n## Tasks\n- [ ] buy
milk\n"` (checked; applying it twice gives the same). `f:db` gets the mark
`merged:f:da [6, 4]`, in the same commit; `f:db`'s `state` stays `["live"]`. B
sends `FileIdReplaced {old f:db, new f:da}`, and B's editor on `f:db` gets `Reset` with
the keeper's lineage. One file on each device. Without the shared genesis the merged text
would hold `T` twice.
While B has A's vault update but not yet `f:da`'s document, the view gives the path to
`f:da` and `f:db` has none; B's own file at the path stays as it is, B's edits still go to
`f:db`'s document, and the merge carries them over when `f:da`'s document arrives. A, in
the same position, does not write `f:db`'s file. Neither renames anything to
`2026-12-02 1.md` while it waits.

**E5a. Three twins decided apart.** [P1-02e]
Before: no `a.md` anywhere. Devices A, B and C each create `a.md` from `#\n` while
offline: `f:a`, `f:b` and `f:c`, each with `rev` 1, `base` 0 and `genesis g("#\n")`; as
strings, `f:a` < `f:b` < `f:c`.
Operations: C sends B its state, then types `J1t` in `f:c`. B sees `f:b` and `f:c` clash:
keeper `f:b`. B applies `f:c`'s state to `f:b` and writes `merged:f:b [1, 1]` on `f:c`,
then renames `f:b` to `c.md` (`name ["c.md", 2, 1, user]`). A and C exchange: A sees `f:a`
and `f:c` clash, keeper `f:a`; A applies `f:c`'s state, `J1t` with it, to `f:a` and
writes `merged:f:a [1, 1]` on `f:c`.
After all exchange: `f:c` holds both marks. The group is `{f:a, f:b, f:c}`, keeper `f:a`
(`(1, f:a)` comes first). The note is `a.md` on every device: `f:b`'s rename is dropped.
`f:b`'s document, with B's edits and `f:c`'s items, is applied to `f:a`'s; `J1t` is one
item in all three documents, so `f:a` holds it once. B sends `FileIdReplaced {old f:b,
new f:a}` and `EntryRenamed` for `f:a` from `c.md` to `a.md`, and B's file `c.md`, where
`f:a` has no file of its own, moves to `a.md` with its disk record (its envelope, a BOM or
CRLF line endings, is kept). Had `f:b` come first, the
note would be `c.md` on every device, and A would see its note renamed. Before P1-02e,
`f:c`'s `state` kept one mark, and `J1t` was in `a.md` and in `c.md`
(`three_twins_decided_apart_double` doubled it in 1 of its 8 seeds).

**E5b. A merge and a restore at once.** [P1-02e]
Before: A creates `b.md` from `#\n` (`f:x`, `rev` 1) and types `Q1s`; B creates `b.md`
from `#\n` (`f:y`, `rev` 1); `f:y` < `f:x`.
Operations: A sends B its state. B merges: keeper `f:y`; B applies `f:x`'s state to `f:y`,
writes `merged:f:y [1, 1]` on `f:x`, and renames `f:y` to `c.md`. A, which has not seen the
merge, trashes `f:x` (`state ["trashed", ...]`) and restores it (`state ["live"]`).
After the exchange: `f:x`'s `state` is `["live"]` and its mark stands, so `f:x` is a
member of `{f:x, f:y}`, keeper `f:y`: one note, `c.md`, with `Q1s` once. Before P1-02e,
A's `["live"]` could win over B's `["merged", f:y]` in the one `state` register, and `b.md`
and `c.md` both held `Q1s` (`twin_mark_overwritten_by_a_restore_doubles` doubled it in 3
of its 8 seeds). The same holds when A deletes `f:x` and an edit made elsewhere is past
its delete: no resurrection is written for a member, and the edit goes to `f:y`.

**E6. Rename and delete at once.** [P1-02b]
Before: `f:x {name ["Old.md", 2, 0, user], state ["live"]}`, text `Draft\n`.
Operations: A renames it to `New.md`. B deletes it in trash mode: `state ["trashed",
<B's state vector of f:x>]`, and moves its file to `.trash/Old.md`.
After: `name ["New.md", 3, 2, user]`, `state ["trashed", ...]`. A has no edits past
`gone`, so the delete stands: A moves `New.md` to `.trash/New.md` and sends `EntryDeleted
{origin Sync}`. A restore on either device brings it back as `New.md`.

**E6a. A delete before the note's document has arrived.** [P4-12]
Before: B attached to a synced vault a minute ago; the first download is still running
and `f:x`'s document has not arrived.
Operation: the user deletes `x.md` on B.
After: online, B downloads `f:x`'s document first and writes `gone` from it. Offline,
`delete_file` fails with `busy`/`syncPending`, and the UI says the note is still
arriving.

**E7. Edit and delete at once.** [P1-02b]
Before: `f:x {name ["Draft.md", ...]}` with text `Draft\n`; its state vector is
`{g("Draft\n"): 6}`.
Operations: B deletes it (`state ["trashed", {g: 6}]`). A appends `more\n` (client 11,
clocks 0 to 4).
After: A's document has client 11 at clock 5, past `gone` (checked). A takes the delete
away (P1-02l: it removes B's `del:` key) and sends a `Warning` (`resurrected`). B receives
A's text update and the removal, and writes `Draft.md` back with `Draft\nmore\n` from its kept document. If B had
already dropped the document, it downloads it again.

**E7a. A link rewrite and a delete at once.** [P1-08a]
Before: note `f:x` holds `See [[Foo]].\n` (state vector `{g: 13}`); `f:n {name ["Foo.md",
4, 0, user]}`.
Operations: A renames `f:n` to `Bar.md` and rewrites `f:x` with client 11, clocks 0 to 2
(`name ["Bar.md", 5, 4, user, {f:x: [11, 0, 3]}]`). B deletes `f:x` (`gone {g: 13}`).
After: `f:x`'s state vector has client 11 at clock 3, past `gone`, but clocks 0 to 2 of
client 11 are listed in the rename's `rw`, so nothing counts: `f:x` stays trashed. Had A
typed in `f:x` as well, it would come back.

**E8. Folder rename while a note is created in it.** [P1-02b]
Before: `d:w {name ["Work", ...]}`, `f:a {name ["a.md", ...], parent [d:w, ...]}`.
Operations: A renames the folder to `Job`: one write, `d:w name ["Job", ...]`. B creates
`Work/meeting.md`, which resolves `Work` to `d:w`: `f:m parent [d:w, ...]`.
After: `Job/a.md` and `Job/meeting.md` on both. With path strings, `meeting.md` would have
stayed in a new `Work/` folder.

**E9. Folder rename while a note in it is renamed.** [P1-02b]
Before: as in E8.
Operations: A renames the folder to `Job`; B renames `Work/a.md` to `Work/b.md`.
After: `Job/b.md`. The writes are on two entries.

**E10. Folder moves that form a cycle.** [P1-02b]
Before: `d:x {name ["X", ...], parent ["", 2, 0, user]}`, `d:y {name ["Y", ...], parent
["", 3, 0, user]}`.
Operations: A moves `Y` into `X`: `d:y parent [d:x, 10, 3, user]`. B moves `X` into `Y`:
`d:x parent [d:y, 11, 2, user]`.
After: the parents form a loop. The member with the greatest `(rev, id)` is `d:x` (11),
so a repair writes `d:x parent ["", 12, 11, repair]`. Both devices have `X/Y/`. B, which
had `Y/X/`, moves `X` to the root and then `Y` into it.

**E11. The same folder created on two devices.** [P1-02b]
Before: no `Projects` folder.
Operations: A creates `Projects/a.md` (`d:pa`, `rev` 5); B creates `Projects/b.md`
(`d:pb`, `rev` 6).
After: two visible folders named `Projects` clash. Folders always merge: `d:pb state
["merged", d:pa]`. `f:b` keeps `parent d:pb` and shows under `d:pa`: `Projects/a.md` and
`Projects/b.md` on both. A later move of `f:b` by B is not undone, because no repair
rewrote it.

**E12. Folder delete while a note is created in it.** [P1-02b]
Before: `d:w "Work"` with `f:a`.
Operations: A deletes the folder: `d:w state ["deleted"]`, `f:a state ["trashed", ...]`.
B creates `Work/new.md` (`f:n parent [d:w, ...]`).
After: `d:w` is deleted but has a live child, so it shows. Both devices have
`Work/new.md`; `a.md` is in each trash. A sends a folder-created event with origin
`Sync`.

**E13. Names that differ only in case.** [P1-02b, with a memory storage that ignores case]
Before: on Linux (case-sensitive storage), a vault with `Foo.md` and `foo.md`.
Operations: (a) Linux imports it. (b) Later a Mac attaches to the synced vault.
After (a): both are imported unchanged: `f:1 {name ["Foo.md", 1, 0, user]}`, `f:2 {name
["foo.md", 1, 0, user]}`. Linux storage can hold both, so no repair.
After (b): the Mac's storage ignores case, so the two clash there. Keeper `f:1` (smaller
id at equal `rev`); the Mac writes `f:2 name ["foo 1.md", 2, 1, repair]`, the first name
free by key. Linux renames its file to match.

**E14. Case-only rename outside the app.** [P2-04]
Before: on a Mac, `f:x {name ["foo.md", ...]}`.
Operation: the user renames it to `Foo.md` in Finder.
After: the watch event (or a scan) shows `Foo.md` with the same key and the same file
identity as `f:x`: `f:x name ["Foo.md", ..., user]`, `EntryRenamed {origin Disk}`. Not a
delete and a create.

**E15. A move outside the app.** [P2-04]
Before: on A, `f:a {name ["a.md", ...], parent ["", ...]}`; the app is closed.
Operation: the user moves `a.md` into `Archive/` in a file manager.
After: the scan on open finds `a.md` gone and `Archive/a.md` new, with the same file
identity (or, without identity, the same SHA-256 and no other file with it). It writes a
folder entry `d:ar "Archive"` if there is none and `f:a parent [d:ar, ...]`. If two
identical files moved and there is no identity, they are a delete (as `trashed`) plus a
create with new ids.

**E16. Mass disappearance.** [P2-04]
Before: a 5,000-note vault on an external drive.
Operation: the drive is unmounted while the app runs; a rescan finds 0 files.
After: more than 50 files and more than 20% would be deleted, so nothing is written. A
`Warning` (`massDeleteHeld`) is sent and the UI asks. Without the guard, every synced
device would trash the vault.

**E17. An old id after a merge.** [P1-02b; the alias half: P1-02d]
Before: after E5, on B, the editor still holds `f:db`.
Operation: `read_text(f:db)`.
After: `f:db` has the mark `merged:f:da`, so the call reads `f:da`, its group's keeper,
and returns the merged text. On a device that attached in bulk, the local alias table
answers the same way for its old ids.

### Outside changes

**E18. An outside change with nothing pending.** [P1-02b]
Before: the file and the base are `Tea 🍵 time\n`; the document is not dirty.
Operation: another editor saves `Tea 🍵🍪 time\nok\n`.
After: step 5. The diff gives `insert(6, "🍪")` and `insert(13, "\nok")` in UTF-16 units
(checked; `🍵` counts 2, and the common suffix `\n` stays in place). In UTF-8 bytes the
positions would be 8 and 17. One transaction with origin `"disk"`; `NoteChanged {origin
Disk}`; a new base.

**E19. An outside change while in-app edits are not yet written.** [P1-02b]
Before: the base text is `Hello world\nSecond line\n`. The editor has inserted `dear ` at 6
(client 11), so the document is `Hello dear world\nSecond line\n`, dirty.
Operation: another editor saves `Hello World!\nSecond line\n`.
After: step 6. The merge by hunks conflicts: the document's `dear w` and the file's `W`
stand at one place and both changed (checked). The scratch merge (scratch client 23)
diffs the base to the file: `remove_range(6, 1)`, `insert(6, "W")`, `insert(11, "!")`
(checked). Applied to the document, the text is `Hello dear World!\nSecond line\n`
(checked). The core writes that to the file at once. A two-way diff from the document's
text would have given `Hello World!\nSecond line\n` and lost `dear ` (checked).

**E19a. A crash between a merge's update and its record.** [P1-02b, with `crash_after`]
Before: as in E19.
Operation: suppose the scratch merge's update were stored in the tail and the process died
before the new base and disk record were stored, which step 7 rules out.
After: on the next open the file still differs from the old disk record and the base is
still `Hello world\nSecond line\n`. Step 6 runs again; the merge by hunks conflicts
again (checked), and a second scratch merge with a fresh client inserts `W` and `!` a
second time: `Hello dear WWorld!!\nSecond line\n` (checked). With step 7, the update,
the base and the disk record are one transaction: after a crash either none of the merge
is stored, and it runs once on the next open, or all of it is, and step 1 or 3 stops it.

**E20. An outside change and an in-app edit at one place.** [P1-02b]
Before: the base text is `Hello\n`. The editor has inserted ` there` at 5 (client 11), not
yet written.
Operation: another editor saves `Hello!\n`.
After: the merge by hunks conflicts (` there` against `!`, checked), so the scratch merge
runs with scratch client 23. Both insertions follow `o`; the result is `Hello there!\n`
(checked). With scratch client 7 it would be `Hello! there\n` (checked). Either way, both
texts are there once.

**E21. Line endings, BOM and the final newline.** [P1-02b]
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
- (f) [P1-02j] The other way: the core wrote `N1w\n`, and another tool converts it to
  `N1w\r\n`. No edit and no write; the envelope becomes `{eol: CRLF}` and is kept, across a
  restart too, so appending `B6e\n` writes `N1w\r\nB6e\r\n`. Deleting `\nB6e\n` then
  writes `N1w`, a file with no line break, whose envelope is `{eol: LF}`: a line break added
  later, here or on another device, writes `N1w\n`.

**E22. A file that is not UTF-8.** [P1-02b]
Before: `old.md` holds the bytes `63 61 66 E9 0A` (`café\n` in Latin-1).
Operations: (a) the core finds it. (b) Later another tool saves it as UTF-8 `café\n`.
After (a): `f:o {kind note, genesis null, blob [h, 5, []]}`, held as bytes, read-only,
with a `Warning` (`notEditable`). No document; the core never writes the file.
After (b): one vault transaction writes `f:o state ["trashed", h]` and creates `f:o2
{name ["old.md", ...], genesis g("café\n")}`, whose document starts from
`genesis("café\n")`. Every device keeps the Latin-1 bytes in its trash. If two devices
see (b) (a folder also synced by another tool), their two new entries are twins (same
genesis, all bases 0) and merge as in E5. Writing a genesis into `f:o`'s missing document
instead would let two devices give one note two different first texts.

**E22a. A note whose file is not UTF-8 any more, deleted for good elsewhere.** [P1-02m]
Before: `f:x {name ["x.md", ...], state ["live"]}`, a note whose document holds `a\n`,
with its file on A and B.
Operations: another tool saves A's `x.md` as `café\n` in Latin-1 (hash `h`). A's record is
suspended with `h`: the note is read-only there with a `notEditable` warning, its document
keeps `a\n`, and nothing is synced. B deletes `x.md` for good (`state ["deleted", sv]`).
After: no item of the document is past `gone`, so the delete stands. A's record is
unchanged, but its bytes are in no document and on no other device: A makes `x (conflict
2026-12-02).md`, a note held as bytes (`genesis null, blob [h, 5, []]`), moves its file
there and warns `conflictCopy`, as in E34. B shows the copy and has no file until P4-09
fetches `h`. Before P1-02m, A removed the file, the only copy of those bytes. With a delete
to the trash, A moves its file into `.trash/` and makes no copy. Had A deleted the note
itself, the delete removes A's file with it and nobody makes a copy: its user deleted that
note on the device that holds those bytes. A file changed again since its record is merged
first, as before any delete, and one that could not be removed then (a failed removal, or
a crash between the commit and the removal) becomes the copy.

**E23. `write_file` onto an open note.** [P1-02b]
Before: as in E19 (`dear ` not yet written).
Operation: `write_file("x.md", "Hello World!\nSecond line\n", overwrite: true)`.
After: as in E19, with origin `"local"`: `Hello dear World!\nSecond line\n`. The call does
not replace the note's history, and the open editor keeps its text.

**E24. The echo of the core's own write.** [P1-02b]
Before: the core has written `v2` (hash `h2`) and recorded the stat `s2`.
Operation: the watcher reports the change.
After: the stat equals `s2`, so nothing happens. If the stat differs (a file system that
rounds times) and the hash is `h2`, only the stat is recorded. No edit, no event.

**E25. A crash around the file write.** [P1-02b, with `crash_after`]
Before: the base and the file are `a\n`; the document is `a\nb\n` (dirty). The flush has
committed op-log step 1: `Write {old_hash h("a\n"), new_hash h("a\nb\n")}` and the
candidate, the document's state.
- (a) The process dies after the file write, before step 3. On open, the file's hash is
  `new_hash`: step 3 makes the candidate the base and records the disk record. No edit.
- (b) It dies before the file write. The file's hash is `old_hash`: the entry and the
  candidate are dropped, and the file is written again as a new op.
- (c) After the write, another editor changes the file to `a\nbc\n`, then the process dies.
  On open the hash matches neither. Distances: 3 from the old base, 1 from the candidate
  (checked), so the candidate is the base. Against it the document is not dirty: step 5
  gives `insert(3, "c")` and `a\nbc\n` (checked). Taking the old base, as storage.md's
  row says today, the merge by hunks conflicts (checked) and the scratch merge gives
  `a\nb\nbc\n` (checked): the line the core had written, twice.
- (d) As (c), but the editor changed `b` to `B`: distances 2 and 2 (checked), a tie, so the
  candidate: `a\nB\n`.

**E26. A restart replays the base and the tail.** [P1-02b]
Before: base `B0` with text `x\n`; tail `[u1, u2]`, where `u1` is `insert(1, "y")` and
`u2` is `insert(2, "z")`; the file holds `x\n` and matches the disk record; dirty.
Operation: the core opens the vault.
After: the document is `B0` with `u1` and `u2` applied: `xyz\n`. The stat matches and the
document is dirty, so the core writes `xyz\n`; when the write is recorded, the base is the
document and the tail is empty. Had the file changed too, the core would merge it against
`B0` as in E19.

**E26a. The vault folder is also synced by another tool.** [(a) to (c): P1-02b with the
fetch stubbed, and P4-12; (d): not tested, a known limit]
Before: A and B are attached and synced, and Dropbox also syncs the folder. Base `Milk\n`
on both. The user edits the file in Obsidian on A: `Milk\nEggs\n`. A merges it (step 5,
client 11) and uploads. Dropbox carries the file to B.
- (a) B is online. Step 4 fetches A's update, and B's text is now `Milk\nEggs\n`, equal to
  the file (checked): step 3, no edit.
- (b) The fetch also brings `Bread\n`, which C typed after A's update: the document is
  `Milk\nEggs\nBread\n`, the file `Milk\nEggs\n`, dirty. The merge by hunks takes nothing
  (checked: no hunk), and the file is written with `Milk\nEggs\nBread\n`. A scratch merge
  would have given `Milk\nEggs\nBread\nEggs\n` (checked).
- (c) The user typed `Jam\n` in Obsidian on B after Dropbox delivered: the file is
  `Milk\nEggs\nJam\n`, the document after the fetch `Milk\nEggs\n`, dirty. The merge by
  hunks takes `insert(10, "Jam\n")`: `Milk\nEggs\nJam\n` (checked). A scratch merge would
  have given `Milk\nEggs\nEggs\nJam\n` (checked).
- (d) Known limit: B's sync is down while Dropbox works. Step 4 cannot fetch, and B is not
  dirty, so step 5 diffs `Eggs\n` in with its client 22. When B reconnects, both
  documents hold `Milk\nEggs\nEggs\n` (checked), and the user deletes one line. The same
  holds for two twin notes (E5) that both received one change through another tool before
  they met. Content-addressing outside edits would avoid it but is not safe: a change in
  the diff library or in Unicode data between versions would put different items under
  one client id.

### Attaching to sync

The examples call `plan_join` and check the plan, then apply it.

**E27. The same vault on two devices, no edits.** [P1-02d]
Before: A and B each imported the same Obsidian vault while offline. On both, `Plan.md`
holds `# Plan\n- one\n`; A has `f:a1`, B has `f:b1`, both `genesis g(...)` =
1921648015257371.
Operations: A attaches as the creator. B attaches as a joiner.
After: B matches `Plan.md` by path. The genesis ids are equal and B's document is at its
genesis: R0 (checked). B's document already holds every shared item, and B uploads
nothing for this note. B records the alias `f:b1 -> f:a1` and sends `FileIdReplaced`; its
lineage, and its open editor, stay. The text is `# Plan\n- one\n` on both, once.

**E28. The same vault, both edited one note before attaching.** [P1-02d]
Before: as in E27 with `Hello world\n` (same genesis on both). A made it
`Hello brave world\n`; B made it `Hello world!\n`.
Operations: A attaches; B attaches.
After: both documents are past the genesis and the texts differ: R2 with the first text
`Hello world\n` as base. The merge by hunks keeps A's `brave ` and takes B's `!`: one
update on the shared document, `insert(17, "!")`. Both have `Hello brave world!\n`
(checked).

**E28a. The same outside change on both devices before attaching.** [P1-02d]
Before: A and B imported `Hello world\n` on Monday (same genesis). On Tuesday the user
edited the file in Obsidian elsewhere, and Dropbox delivered `Hello world\nTuesday\n` to
both folders; A diffed it in with client 11, B with client 22.
Operation: A attaches; B attaches.
After: R1: the texts are equal, and B takes the shared document (checked). The text is
`Hello world\nTuesday\n`. Merging the two histories, as R0 did before the review, gives
`Hello world\nTuesday\nTuesday\n` (checked).

**E28b. The same outside change, and different edits, before attaching.** [P1-02d]
Before: as in E28a; then A typed `brave ` (`Hello brave world\nTuesday\n`) and B typed `!`
(`Hello world!\nTuesday\n`).
Operation: A attaches; B attaches.
After: R2 with base `Hello world\n`. `Tuesday` is common to both texts, so it is no hunk;
the merge keeps `brave ` and takes `!`: `insert(17, "!")`, and the text is `Hello brave
world!\nTuesday\n` (checked). This works although the two diffs from the base place the
`Tuesday` insertion differently (one as `\nTuesday` before the final newline, one inside
`!\nTuesday`). Merging the histories gives `Hello brave world!\nTuesday\nTuesday\n`
(checked).

**E28c. Two different additions at one place.** [P1-02d]
Before: as in E28a, and B also added `Call Ana\n` after `Tuesday\n`.
Operation: B attaches.
After: R2. `Call Ana\n` is B's only hunk, at a point A did not change: `insert(20, "Call
Ana\n")`, text `Hello world\nTuesday\nCall Ana\n` (checked). Had B's file instead held
`Hello world\nWednesday\n`, both sides would have changed one place, `Tuesday` against
`Wednesday`: the merge conflicts (checked), and R3 keeps A's text with B's as a conflict
copy.

**E29. The joiner's text equals the shared text.** [P1-02d]
Before: A imported `v1` and edited it to `v2`; Dropbox carried `v2` to B before B imported,
so B's genesis is `g(v2)` and A's is `g(v1)`. Neither changed it since.
Operation: B attaches.
After: R1. B replaces its document with the shared one (new lineage; an open editor gets
`Reset` and reloads). No edit. The file's bytes do not change.

**E30. The shared note still holds the joiner's first text.** [P1-02d]
Before: A imported `# Plan\n` and edited it to `# Plan\n- a\n` (shared). Dropbox carried
that to B before B imported it (B's genesis `g("# Plan\n- a\n")`), and B then added
`- x\n`.
Operation: B attaches.
After: R2: `genesis_id` of the shared text equals B's genesis, so the base is the shared
text. Every hunk is B's: `insert(11, "- x\n")`, and the shared text is `# Plan\n- a\n-
x\n` (checked). If A had changed the shared text again in the meantime, the base would not
be known and R3 would apply.

**E30a. The joiner holds the shared note's first text.** [P1-02d]
Before: B imported `# Plan\n` and edited it to `# Plan\n- a\n`. Dropbox carried that to A
before A imported it, so the shared genesis is `g("# Plan\n- a\n")`; A then added `- b\n`.
Operation: B attaches.
After: R2: `genesis_id` of B's text equals the shared genesis, so B's file is an ancestor
of the shared note and the base is B's text. Every hunk is A's; nothing is applied
(checked: no operations). B takes `# Plan\n- a\n- b\n`. No conflict copy.

**E31. No common base.** [P1-02d]
Before: A imported `Plan.md` as `v1` and edited it to `v1a` (shared). B's copy had been
edited in Obsidian to `v1b` before B imported it (genesis `g(v1b)`).
Operation: B attaches on 2 December 2026 (UTC).
After: R3 (checked). B's file becomes `Plan (conflict 2026-12-02).md`: it is moved, with
its bytes and envelope, and its disk record goes to the copy, a new note holding `v1b`
with its own id and genesis. Then B takes the shared document at `Plan.md` and writes its
file (`v1a`) in that envelope. One `Warning` (`conflictCopy`) names the copy, and the
join's result lists every copy. Nothing is lost and nothing is doubled. The join commits
in one transaction: a crash before it leaves B provisional and the join runs again; one
after it is finished by the op log at open. A link `[[Plan]]` in another note is not
rewritten: the copy is a new entry, not a rename.

**E32. A note renamed by the joiner before attaching.** [P1-02d]
Before: shared `f:a {name ["Ideas.md", 1, 0, user], genesis g1}`. B imported the same file
and renamed it to `Ideas 2025.md` while provisional (`name ["Ideas 2025.md", 2, 1, user]`;
its document is still at its genesis `g1`; no other note has `g1` on either side).
Operation: B attaches.
After: no path match; step 3 matches by genesis. R0 for the document. B's `name` base is
1 and the shared one is 0, so B writes its name onto the shared entry as a rename: `f:a
name ["Ideas 2025.md", 2, 1, user]`. One note, not two.

**E32a. A note renamed by the creator, not by the joiner.** [P1-02d]
Before: A imported `Ideas.md` and renamed it `Ideas 2025.md` before attaching (shared
`name ["Ideas 2025.md", 2, 1, user]`). B imported the same file and did not rename it
(`name ["Ideas.md", 1, 0, user]`).
Operation: B attaches.
After: step 3 matches by genesis. B's `name` base is 0, so B adopts the shared name: it
moves its file to `Ideas 2025.md` and writes nothing to the entry. Writing B's name would
have undone A's rename. Had both renamed it, the shared name would stay and B's file
would move to it.

**E32b. Two notes from one template under different names.** [P1-02i]
Before: A imported `Meeting Ana.md` and B imported `Meeting Bob.md`, both holding the
template text `# Meeting\n## Notes\n` (genesis `g3`). No other note has `g3` on either
side. Each entry's `first` is the path it was imported at.
Operation: A attaches; B attaches.
After: no path match. Step 3 finds `g3` once on each side, but the first paths `Meeting
Ana.md` and `Meeting Bob.md` are known and differ, so the notes are not matched. Step 5
adds B's note to the shared vault with its own id: no alias, no `FileIdReplaced`, and B's
file stays where it is. Both devices show both notes, each with the template text. Had A
added `- Ana\n` and B `- Bob\n` before attaching, each note would keep its own line.
Before P1-02i, B's file moved to `Meeting Ana.md` and the two became one note: by R0, or
by R2 with both lines in it (Known limit 17). Had B renamed its note `Plan.md`, moved it,
or renamed a folder above it before attaching, the first paths would still differ and the
notes would still be two (P1-02s); before P1-02s they became one note (Known limit 22).

**E32c. A folder renamed on one side before attaching.** [P1-02i, P1-02o]
Before: A and B imported `Projects/Ideas.md` (genesis `g1`). A renamed the folder
`Projects` to `Work` (the folder's `name` base is above 0); the note's own registers are
untouched on both sides.
Operation: A attaches; B attaches.
After: B's folder `Projects` does not match the shared `Work` by path, and the note does
not match by path either. Step 3: both notes' `first` is `Projects/Ideas.md`, so they are
matched (before P1-02s: A's first path was not known, since a folder above the note was
renamed). Neither side moved the note since it was made, so step 4 pairs B's `Projects`
with `Work` through it (P1-02o). B's folder `name` is `base` 0, so B adopts `Work`: its
folder moves to `Work` with the note in it. One note, in one folder `Work`. Had B renamed
the folder instead, B's `Work` would be paired with the shared `Projects` the same way,
and B's name written onto it as a rename, as E32 writes a note's name: one folder `Work`
on both devices, and nothing moves on B. Before P1-02o the folder was split (Known limit
23): B's `Projects` stayed on both devices, here with nothing left in it; and when B had
renamed the folder, B's file moved back to `Projects/Ideas.md`, leaving B's `Work`
behind. Had A renamed the folder before it imported `Ideas.md` into it, A's first path
would be `Work/Ideas.md`: the two notes are kept apart, nothing votes, and B's `Projects`
joins as a folder of its own.

**E32e. A folder renamed on one side, with what step 3 does not match.** [P1-02o]
Before: A and B imported a folder `Projects` holding `Ideas.md` (`ideas\n`, genesis
`g1`), `plot.png`, `Empty.md` (empty, so its genesis is null), `Bin.md` (bytes that are
not UTF-8, so it is held as bytes), `t1.md` and `t2.md` (one text, so one genesis), and
a folder `Assets` with `logo.png`. A renamed `Projects` to `Work`.
Operation: A attaches; B attaches.
After: step 3 matches `Ideas.md` alone: `Empty.md` has no genesis, `Bin.md` has no
document, and `t1.md` and `t2.md` share theirs. Step 4 pairs B's `Projects` with `Work`
through `Ideas.md`, and then B's `Projects/Assets` with `Work/Assets` by its name in the
pair. Step 2 runs again in both pairs and matches the rest by name: equal hashes take
the shared entries, `Empty.md` is R1, and `t1.md` and `t2.md` are R0. B's folder moves
to `Work` with everything in it, and B's client hears `FolderRenamed`. Both devices show
one folder `Work`, with `Assets`, and each of the seven files once. The same holds when
the folder was moved into a folder both have, instead of renamed. Had B renamed the folder, B's name `Work` would be written
onto A's folder, and nothing would move on B. Had `plot.png` differed, B's bytes would be
a conflict copy next to it in `Work`. Before P1-02o, `Projects` stayed on both devices
with `Assets` and the six files step 3 did not match, and each showed twice.

**E32d. A rename outside the app read as a delete and a create.** [P1-02i]
Before: A and B imported `Ideas.md` (genesis `g1`). On B, the file was renamed to `Ideas
2025.md` outside the app, and B's scan read that as a delete and a create, as it does
until P2-04 matches moves by file identity or content, and after it where that matching
cannot pair the files: it trashed `Ideas.md` and created `Ideas 2025.md` with a new id,
its registers at `base` 0, genesis `g1`.
Operation: A attaches; B attaches.
After: step 3 finds `g1` once on each side, at the known first paths `Ideas 2025.md` and
`Ideas.md`: no match. Step 6 matches B's tombstone to A's `Ideas.md` by path and genesis;
that document is at its genesis, so B trashes it (E33). B's `Ideas 2025.md` joins as a
new note. Both devices show one note, at `Ideas 2025.md`. Had A edited `Ideas.md`, it
would stay and both names would show. Had the rename been made on A instead, A's
`Ideas.md` would be a tombstone, and B's `Ideas.md` would join as a note of its own beside
A's `Ideas 2025.md` (Known limit 14); had A edited its `Ideas 2025.md` and B its
`Ideas.md`, each keeps its own edit, in two notes. Before P1-02i, step 3 matched the two
live notes: in the first case B's file moved back to `Ideas.md`, undoing the rename; in
the last the note showed once, at `Ideas 2025.md`, with both edits merged by R2.

**E33. A note deleted on one side before attaching.** [P1-02d]
Before: shared `f:o {name ["Old.md", ...], genesis g2}`, whose document is at its genesis.
B deleted its copy (genesis `g2`) while provisional.
Operation: B attaches.
After: step 6: the shared document is at its genesis, so B writes `f:o state ["trashed",
...]`. Had A edited `Old.md`, B's delete would be dropped and `Old.md` would appear on B.

### Attachments

**E34. An attachment changed on two devices.** [P1-02d]
Before: `f:p {name ["plot.png", ...], blob [h0, 1000, []]}`.
Operations: A saves a new version (`blob [h1, 1200, [h0]]`); B saves another (`blob [h2,
900, [h0]]`).
After: the register holds B's value. A sees that it holds `h2`, not the `h1` it wrote,
and that `h1` is not in the winner's `seen`: the winner had not seen A's version. A
creates `plot (conflict 2026-12-02).png` (the UTC date) with its bytes (`h1`). B does nothing. Had B seen
`h1` and then saved twice (`blob [h3, ..., [h2, h1, h0]]`), A would find `h1` in `seen` and
do nothing; comparing only the hash replaced, as the first draft did, would have made a
needless copy.

**E34a. An attachment changed and deleted at once.** [P1-02h]
Before: `f:p {name ["plot.png", ...], state ["live"], blob [h0, 1000, []]}`, with its file
on A and B.
Operations: A saves a new version (`blob [h1, 1200, [h0]]`). B deletes `plot.png` for good
(`state ["deleted", h0]`) and removes its file.
After: `f:p` keeps both writes, `blob [h1, 1200, [h0]]` and `state ["deleted", h0]`. `h1`
is not `h0`, so the view shows `plot.png` on both devices, with a `resurrected` warning on
each device whose view brings it back, and since `h0` is in the `blob`'s `seen`, the
repair task takes the delete away (any device may; a removal made twice is one). A device
that gets that removal with the change sees the entry return without a warning. A keeps its file with `h1`. B has no file until
P4-09 fetches `h1`. Before P1-02h, A found its disk record unchanged, confirmed the delete
and removed `h1`, the only copy. Had A saved `h0` again before the removal (an undo), its
`blob [h0, ..., [h1, h0]]` is another version than the delete's `(h0, [])`, which does not
apply to it, and the write takes the delete away, which it settles.
The same holds when B's delete reaches A before A's change was merged (an outside change
A had not scanned yet): A merges it before it would remove the file, which writes the
`blob`, and the entry comes back. With a delete to the trash, B's file comes back from
`.trash/` with `h0`, which is in the register's `seen`, until the fetch replaces it. Had B
received `h1` before deleting, `gone` would be `h1`, the delete would stand, and A would
remove its file: B's delete saw those bytes.

**E34b. An attachment changed on one device, and changed and then deleted on another.** [P1-02h]
Before: as in E34a.
Operations: A saves `h1` (`blob [h1, 1200, [h0]]`). B saves `h2` (`blob [h2, 900, [h0]]`)
and then deletes `plot.png` for good (`state ["deleted", h2]`).
After: if B's `blob` wins the register, its hash is `h2`, the hash `gone` names, and the
entry stays deleted. A's record holds `h1`, which is neither `h2` nor in its `seen`
(`[h0]`): A's write lost to one that had not seen it. A makes `plot (conflict
2026-12-02).png` with `h1`, as in E34, instead of removing its file. If A's `blob` wins,
`h1` is not `h2`, and the entry comes back as in E34a with A's bytes; `h2` is not in its
`seen`, so nothing is written, and the delete stays while the view shows the entry. Either way B's `h2` is gone, since B deleted it, and A's `h1` is kept.

**E34c. A twin attachment changed while its keeper is deleted.** [P1-02h]
Before: E35's merge, written by A: `f:a` and `f:b` hold `img.png` with `h1`, and `f:b`
carries the mark `merged:f:a`.
Operations: A deletes `img.png` for good (`f:a state ["deleted", h1]`). B, which has seen
neither the mark nor the delete, saves a new version of its `img.png` (`f:b blob [h2, ...,
[h1]]`).
After: `f:b` is a member, so its own `state` and `blob` do not decide the view, and the
keeper's `blob` hash is its `gone`: the group stays deleted. B's record holds `h2`, neither
the keeper's hash nor in the keeper's `seen`, so B makes `img (conflict 2026-12-02).png`
with `h2` (rule 3 and P1-02d's point 12), in the folder the keeper's `parent` register
names, here the root. Before P1-02h the copy needed the keeper's path in the view, and B
removed `h2`.

**E34d. A delete reaches a device before the change it saw.** [P1-02h]
Before: as in E34a, on A, B and C.
Operations: A saves `h1` (`blob [h1, 1200, [h0]]`) and sends it to B only. B deletes
`plot.png` for good (`state ["deleted", h1]`). C, which saved `h2` meanwhile (`blob [h2,
900, [h0]]`), receives B's delete before A's `h1`.
After, on C: `blob [h2, 900, [h0]]` and B's delete of `(h1, [h0])`. That is not C's
version, so C's view shows `plot.png`, with a `resurrected` warning, but `h1` is not in
`seen`, so C takes nothing away. When A's write reaches C and wins the register, the hash is `h1`, the delete
stands, and C's `h2`, which lost the register to a write that had not seen it, becomes C's
conflict copy (E34b). Had C taken the delete away, B's delete, which saw `h1`, would be
undone everywhere. Had C's user deleted `plot.png` meanwhile, C's delete would name
`(h2, [h0])` and leave B's in place, which it does not cover: whichever write wins the
register, one of the two deletes applies (P1-02l). If C's `h2` wins instead, the entry stays shown with nothing written,
and A keeps `h1` as its copy (E34). A Yjs update carries its sender's whole delete set, so
a device still at `h0` that gets B's delete this way loses A's `h0` item with it and has no
`blob` at all: the delete stands, and its `h0` file, in the `seen` of the version B
deleted, is removed. A sync that relays each transaction on its own can bring B's delete
without that deletion; such a device shows the entry with nothing written, like C, until
`h1` arrives.

**E35. The same attachment added on two devices.** [P1-02d]
Before: no `img.png`.
Operations: A and B each add `img.png` with the same bytes (`hash h1`, all bases 0).
After: they clash, same hash, all bases 0: merged, the mark `merged:f:a` on `f:b`. With
different bytes, B's would become `img 1.png` (or A's, by `(rev, id)`).

### Links

**E36. A rename that rewrites links.** [P1-08a]
Before: `f:n {name ["Foo.md", 4, 0, user]}`; note `X` holds `See [[Foo]].\n`.
Operation: A renames `f:n` to `Bar.md` with `update_links`.
After: in `X`'s document, one transaction: `remove_range(6, 3)`, `insert(6, "Bar")`, made
by A's client 11 at clocks 0 to 2. In the vault document: `f:n name ["Bar.md", 5, 4,
user, {X: [11, 0, 3]}]`. A's journal: path `Bar.md`; span in `X` = ids `11:0..3`.

**E37. Concurrent renames that both rewrote one link.** [P1-08c]
Before: as in E36. Note `Z` also holds `[[Foo]]`, but B has not received `Z` yet.
Operations: A renames to `Bar.md` and rewrites `X` and `Z`. B renames to `Baz.md` and
rewrites `X` (`name ["Baz.md", 5, 4, user, {X: [22, 0, 3]}]`).
After the exchange: the register holds `Baz.md`; `X` reads `See [[BarBaz]].\n` (checked);
`Z` reads `[[Bar]]`. A's register no longer holds A's write, and the winner's `base` 4
is lower than A's `rev` 5: lost to a concurrent rename. A waits until
`X` has client 22 at clock 3, then: in `X` the span also holds `Baz`, so A deletes its own
`Bar` (`See [[Baz]].\n`, checked); in `Z` the span holds only A's text, so A replaces it
with `Baz`. B does nothing. Without L3, `X` would stay broken; without L2, both devices
would rewrite again.

**E38. A clash repair moves a renamed note.** [P1-08c]
Before: `f:b {name ["Draft.md", 6, 0, user]}`; note `Y` holds `[[Draft]]`.
Operations: A creates `Roadmap.md` (`f:r`, `rev` 7). B renames `f:b` to `Roadmap.md`
(`name ["Roadmap.md", 9, 6, user]`) and rewrites `Y` to `[[Roadmap]]`.
After: the keeper is `f:r` (rev 7); a repair writes `f:b name ["Roadmap 1.md", 10, 9,
repair, {Y: B's range}]`, carrying the `rw` of the write it replaces. B's register no
longer holds B's write, and the repair carries B's `rw`, so B replaces its own `Roadmap`
in `Y` with `Roadmap 1`: `[[Roadmap 1]]` (checked). Without this, `Y` would link to A's
new note. Until B's mend arrives, a rename of `f:r` with link updates on A leaves `Y`'s
link alone: B's characters in it are listed for `f:b` (the guard).

**E39. A link to the old name, written during a rename.** [P1-08a]
Before: `f:n {name ["Foo.md", ...]}`.
Operations: A renames it to `Bar.md` and rewrites the links it has. B writes a new note
with `[[Foo]]`.
After: B's `[[Foo]]` is not rewritten by anyone (L2, L4). It is an unresolved link on both
devices, reported by the index. If a note named `Foo.md` is created later, it resolves to
that note, as in Obsidian.

### Undo and sessions

**E40. Undo with other writers.** [P1-05a]
Before: a note with `a\n`, open in tabs T1 and T2.
Operations: T1 types `x` after `a` (`ax\n`). T2 types `y\n` at the end (`ax\ny\n`). The
file is written. Another editor changes `a` to `A` in the file: the outside change gives
`Ax\ny\n`. Then T1 presses undo.
After: T1's `Y.UndoManager` holds only T1's insert of `x`: T2's update and the outside
change reached T1 from the core with the `CORE` origin. Undo deletes `x`. Both tabs show
`A\ny\n`. (The `yjs` check of Undo rule 2 is this case without the outside change.)

**E41. Lineage: resync or reset.** [P1-05a]
- (a) On the web, the leader tab closes and another tab's worker takes over (P0-S1). It
  loads the document from private state; the lineage is the stored one. Editors receive
  `Reset` with the same lineage, apply the snapshot to their `Y.Doc`, and send back
  `encode_state_as_update(doc, snapshot.stateVector)`. Undo stacks are kept.
- (b) R1, R2 or R3 while the note is open: the new document has a new lineage. The editor
  gets `Reset`, replaces its `Y.Doc` and loses its undo stack. It has no unsent edits,
  because the joiner applied them and held the session read-only before it replaced the
  document.
- (c) E5 on B: the editor of the loser `f:db` gets `Reset` with `f:da`'s lineage and
  replaces its `Y.Doc`. Anything it sent to `f:db` after the merge reaches `f:da` by the
  merge rule (any device applies the loser's newer items to the keeper).

## Known limits

1. An outside change that reaches two devices through another tool that syncs the folder
   is merged twice when the receiving device cannot fetch first (E26a d), or when both
   devices hold it in twin notes before they merge. The text then holds it twice.
2. The merge by hunks is conservative: where both sides changed one place, it conflicts.
   A join then makes a conflict copy (E28c), and an outside change falls back to the
   scratch merge.
3. An edit that only deletes text does not bring a deleted note back.
4. Three or more concurrent renames of one note with link rewrites are best effort (L3);
   links written to an old name during a rename stay unresolved (L4). So is a link whose
   rename lost or was displaced, when L3 does not know the write that displaced it was
   concurrent (a later write with a `base` not lower than its `rev`) and no other rewrite
   is in the link: it keeps the rename's name, a single name that may not resolve. A
   rename made again without link updates, before the first rename's mend, can leave the
   two names of the first concurrent renames in a link: neither write that stands lists
   them. So can a link that a rename rewrote for one file while, on another device, a
   second file took that file's old name and was renamed with link updates: each device
   rewrote the link for its own file, and both renames stand. The same holds for a link
   that names no file, such as a lost rename's name kept as above, once another file
   takes that name: a rename of that file rewrites the link, and so can the device whose
   rename wrote it (P1-08c; the random test gives no device a name it has seen, as a
   file's or in a link).
5. Two different first texts of one note with the same 53-bit genesis id corrupt that
   note: about 1 in 9 * 10^15 per pair.
6. A provisional vault keeps the first text of every note edited in the app, until it is
   attached: up to the size of the edited notes once more.
7. After a merge by hunks that leaves in-app edits pending, a second outside change that
   arrives before the core's own write, and whose merge conflicts, becomes a conflict
   copy rather than a scratch merge. So do `write_file`'s bytes in that window. The
   write usually follows the merge at once. But when a note is deleted for good, here or
   on another device, while it has in-app edits not written and its file an outside
   change not merged, that change is merged by hunks before the file is removed; when
   it brings the note back (E7), the merged text is written by the next flush, so the
   window lasts until then. The copy holds the whole file: the text the file shared with
   the note is in both notes afterwards, and an edit in one of them, a delete included,
   does not reach the other. Text deleted in the app and not written yet is in the copy
   too (P1-02g).

Known limits 8 (three or more twins decided apart) and 9 (a `merged` mark overwritten by
a concurrent restore) were fixed by P1-02e ([Twin groups](#twin-groups)); the numbers are
not reused.

10. A rename or move of a twin made on a device that had not seen the merge, when the
    twin is not its group's keeper, is dropped: the group has its keeper's name (E5a).
    The links the rename rewrote are mended by L3 to name the group again (P1-08c).
11. A delete of a twin made before twins decided apart met is dropped when that twin is
    not its group's keeper, and the note comes back although no edit competed with the
    delete: the group errs toward keeping. Made on the keeper, it stands only when no
    other member holds an item past its `gone`.

Known limit 12 (a link rewritten in two twins before the mark that joins them read both
new names run together once the group formed, `[[yy]]`) was fixed by P1-08c: L3 deletes
all but one of the rename's spans in the link ([Links and renames](#links-and-renames-p1-08a)
and [Changes made by P1-08c](#changes-made-by-p1-08c)); the number is not reused.

13. On a device where a twin group's keeper is trashed and has no file, a member's file
    stands for nothing: it is removed, not moved into `.trash/`, as before P1-02e. Its
    text is in the keeper's document, and a restore writes the keeper's file from it. A
    member whose record is suspended becomes a copy held as bytes instead (P1-02r).
14. A note the creator deleted before attaching, which a joiner still holds unchanged,
    comes back: the shared entry is a tombstone, so the joiner's file matches nothing and
    joins the vault as a new note, which then appears on the creator. Nothing is lost.
    Step 6 of [Matching](#matching) handles only the other direction. So does a note the
    creator renamed outside the app when its scan read the rename as a delete and a
    create: the joiner's copy at the old name joins beside the creator's note at the new
    one (E32d). The second case is left to row P2-04, whose matching by file identity or
    content records such a move as a rename, which step 3 matches.

Known limit 15 (an attachment changed and deleted at once, where a permanent delete could
remove the only copy of the changed bytes) was fixed by P1-02h ([Attachments](#attachments),
rule 6, and [Changes made by P1-02h](#changes-made-by-p1-02h)); the number is not reused.

16. After R3, the envelope the shared note's file takes from the joiner's file (its line
    endings and BOM) is kept in memory only. A crash between the join's commit and the
    first write of that file leaves it with `\n` line endings and no BOM, while the copy
    keeps the user's envelope. Nothing is lost.

    It stays (P1-02j). Strict run 16164, which looked like it, is another case and not a
    fault ([Changes made by P1-02j](#changes-made-by-p1-02j)). R3's is one of several
    envelopes that no file holds yet and that wait in memory for the write that takes
    them: those of a note made by `create_note` or `write_file` from text with `\r\n` or
    a BOM, of a conflict copy, and of `write_file`'s bytes onto a note. An envelope that
    a file holds, as after an outside change, is read from that file at each write and
    needs no record. Keeping the others across a crash takes a private-state record of
    its own (the envelope and the text it was read with), dropped in the transaction of
    the write that uses it, which [What is stored where](#what-is-stored-where) does not
    have: a change of the state's layout, for a window of one crash that loses no text.
    A later row can add it.

Known limit 17 (step 3 of [Matching](#matching) paired two notes made from one template
text under different names into one note) was fixed by P1-02i
([Why step 3 compares first paths](#why-step-3-compares-first-paths)); the number is not
reused. What remained, when one of the two was renamed or moved, was Known limit 22,
fixed by P1-02s.

Known limit 18 (the file of a note that became bytes that are not UTF-8, removed by a
permanent delete made on another device although no document held those bytes) was fixed
by P1-02m ([Deletion and tombstones](#deletion-and-tombstones), E22a, and
[Changes made by P1-02m](#changes-made-by-p1-02m)); the number is not reused.

19. Known limit 13 holds for attachments too: on a device where a twin group's keeper is
    trashed and has no file, a member's file is removed, not moved into `.trash/`. Its
    bytes are the keeper's or in the keeper's `seen` (other bytes become a copy), and the
    keeper's own device keeps them in its trash. Found by P1-02h's review; it predates
    that row.

Known limit 20 (a member's file that stood for its keeper went to `.trash/` with the
keeper when the keeper was trashed before the twins' mark was written, and the member
showed again with no file) was fixed by P1-02n ([Attachments](#attachments), rule 4, and
[Changes made by P1-02n](#changes-made-by-p1-02n)); the number is not reused.

Known limit 21 (two deletes of one entry, or a delete and a resurrection, made at once,
where the one `state` register kept one of them) was fixed by P1-02l
([Changes made by P1-02l](#changes-made-by-p1-02l)); the number is not reused.

Known limit 22 (step 3 of [Matching](#matching) matched two notes made from one template
text when one of them was renamed or moved before attaching, a folder above it was after
it was made, a repair moved it, or an earlier joiner added it after a rename, because its
first path was not known) was fixed by P1-02s, which keeps each note's first path in the
vault document ([Why step 3 compares first paths](#why-step-3-compares-first-paths) and
[Changes made by P1-02s](#changes-made-by-p1-02s)); the number is not reused. What
remains is Known limit 29. An entry a format-3 core made has no `first`, and is read by
its registers as before.

Known limit 23 (step 4 of [Matching](#matching) matched folders by path only, so a folder
renamed or moved on one side before attaching was split in two, and attachments, notes
with an empty first text, notes held as bytes and notes whose first text another note
has too showed twice) was fixed by P1-02o, which pairs such a folder through the notes
step 3 matches in it ([Why step 4 pairs folders through notes](#why-step-4-pairs-folders-through-notes)
and [Changes made by P1-02o](#changes-made-by-p1-02o)); the number is not reused. What
remains is Known limit 30.

Known limit 24 (an absent `name` or `parent` left its entry out of the snapshot while its
file stayed, so a note created at that path took the old note's text) was fixed by P1-02p
([Absent registers](#absent-registers) and
[Changes made by P1-02p](#changes-made-by-p1-02p)); the number is not reused.

25. A delete that can never settle stays for good: one that names a version which lost
    the `blob` register to a write it had not seen, or one more than eight changes back,
    whose `gone` has left `seen`. It does not apply, so the entry shows; but the entry is
    then brought back by the view at every open and warns `resurrected` each time, and its
    key stays in the vault document until P4-02's purge. P1-02h took such a delete away
    with the next change of bytes; P1-02l takes away only the deletes a change settles,
    since taking away one that waits for the change it saw (E34d) would undo it. Nothing is
    lost. Found by P1-02l's review (N1). P4-02's row decides when its key may be dropped.

Known limit 26 (after a write, the disk record kept the envelope of the file as it was
before the write, so a conflicting outside change to a file with mixed line endings
became a conflict copy instead of a scratch merge) was fixed by P1-02q
([Writing the file](#writing-the-file) and
[Changes made by P1-02q](#changes-made-by-p1-02q)); the number is not reused.

Known limit 27 (a twin group's member whose record is suspended, its file bytes that are
not UTF-8, lost those bytes on a device where the keeper had its own file: its text was in
the keeper, so its file was removed, though the bytes were in no document) was fixed by
P1-02r ([Deletion and tombstones](#deletion-and-tombstones) and
[Changes made by P1-02r](#changes-made-by-p1-02r)); the number is not reused.

28. A note renamed in the app on one device, and carried under its new name by another
    tool (a folder-sync tool, or a copy of the vault) to a second device before that
    device imported it, was created at two paths: its first path is the old name on the
    first device and the new one on the second. Step 2 matches the two at the new name.
    But when either moves again before the join (a rename on the second device after
    the other tool stopped is the plain case), step 3 finds two different first paths
    and keeps them apart: the note shows twice. P1-02i matched such a pair, since the
    first device's first path was unknown. No text is lost; the user deletes one.
    Matching also when one note's first path is the other's current path would cover
    the case where only the second device moved it; a later row may add it, or keep
    every path a note has had. Found by P1-02s's review (N2).
29. Two notes from one template created at one path on two devices (each made as
    `Untitled.md` from the template, then renamed apart) have one first path, and step 3
    still makes one note of them, by R0 or R2, as the twin merge would had they met at
    that path. No text is lost. What remained of Known limit 22 after P1-02s; found by
    P1-02s's review (N1).
30. Step 4 of [Matching](#matching) pairs a folder renamed or moved on one side before
    attaching only through a note step 3 matched with two known first paths, whose
    `parent` neither side wrote, in the folder or below it. A folder with no such note is
    matched by path only, as before P1-02o, and is split: the joiner's folder joins as a
    folder of its own, and the entries in both show twice. That is a folder holding only
    attachments, notes with an empty first text, notes held as bytes, notes whose first
    text another note has too, notes moved into it, or notes a format-3 core made under it
    before it was renamed (they have no `first`). So is a folder whose notes name two
    folders of the other side (each was at its path at some time), one whose other side
    made a folder at its path, which takes it by path, and a folder above where the walk
    stops: above a folder moved on the shared side, or merged into another, or one whose
    name never written is not the first path's. A later joiner's folder is split too when
    the shared one was matched by path to a folder of another history whose `name` was
    never written: A made a `Work` of its own, B's renamed `Work` was matched to it, and
    C's `Projects` stays (`a_later_joiner_still_reads_the_first_joiners_rename`). Had A
    renamed its own folder to `Work`, the name could not be checked, and C's `Projects`
    is paired with it: one folder `Work`, which holds B's files from `Projects` too. The
    most common case is a
    folder renamed outside the app (Finder, Obsidian): the scan reads it as deletes and
    creates until P2-04, the notes get new first paths, step 3 keeps them apart, nothing
    votes, and the folder splits, as before P1-02o. In all these nothing is lost: the
    entries show twice, and the user deletes one.

    One case pairs a wrong folder above. An earlier join matched a joiner's folder by path
    to a shared folder of another history, and the shared folder above that one was
    renamed, so its name, written, cannot be checked against the first path. A later
    joiner's walk then votes its own folder above for that renamed folder. It needs a
    third device, the old path free on the shared side, and the new one free on the
    joiner. The user sees the later joiner's folder above take the shared folder's name,
    and its files move into it, on every device. Nothing is lost, but the two folders are
    one now, with both sets of files in it, and a rename renames that one folder: the user
    moves the files back out by hand. A `first` key on folders would cover these cases;
    [Changes made by P1-02o](#changes-made-by-p1-02o) says why none is added. What
    remained of Known limit 23 after P1-02o.

## Changes this note asks of core-api.md

1. `NoteIdReplaced` (`FileIdReplaced`): replace "After a note's first upload its id never
   changes" with the two cases in [When a `FileId` is replaced](#when-a-fileid-is-replaced).
   The second can retire an id that was already uploaded.
2. `DocSnapshot.lineage`: define it as in [Lineage](#lineage): local, random, stored with
   the document, never synced, new only when the core replaces the document. Same lineage
   after R0 and after a leader change; new after R1 to R3; the keeper's after a merge.
3. Paths: "Rename of a folder is a rename of each entry under it" becomes one write on the
   folder entry. P1-08a still visits each note to rewrite links. `FolderId` is internal
   and does not cross a boundary; folders cross as `VaultPath`.
4. Document sessions: replace "A note's text has one owner at a time: its Yjs document when
   one is loaded, the file otherwise" with: the note document is the text, ahead of the file
   by at most the write debounce, and an outside change is merged into it before a read
   returns.
5. Yjs client ids come from `Env::fill_random`, like `FileId`s, and are never stored;
   `Doc::new`, `ClientID::random` and `yrs::UndoManager::new` are not used in the core.
6. `Warning` codes this note uses: `collisionRenamed`, `conflictCopy` (one warning per
   join, listing every copy), `resurrected`, `notEditable`, `massDeleteHeld`.
7. Origins: repairs, merges and attaching to sync report `Sync`; `write_file` onto a note
   reports `Local`. An accepted proposal reports `Agent` (P3-06a).
8. `create_note`: its text is the genesis, so two devices that create a note with the same
   text at the same path end with one note.
9. Open question 1 there is answered: private state lives outside the vault folder.
   Open question 2 is answered: ids stay random; it is the genesis that is
   content-addressed.
10. A new error code `syncPending` under kind `busy`, retryable: a delete, or a rename with
    link updates, on an attached vault whose first download has not brought the documents
    it needs.

## Changes this note asks of storage.md

1. The `Write` recovery row "Anything else" becomes the rule in
   [Writing the file](#writing-the-file): of the old base and the candidate, the one whose
   text is nearer the file's, a tie going to the candidate. "The recorded base" alone
   doubles the text the core had just written (E25 c).
2. P1-02a adds no column to the `op_log` row: the candidate is kept in the note's record,
   keyed by `FileId`. Step 3 of a write takes effect in memory as soon as step 2 returns;
   only its commit is lazy.
3. Open question 6 there (two vanished files with one content and no identity) is
   answered: they are not paired; each is a delete, and the new files are new entries.
4. The hash function is SHA-256 over the bytes, for notes and attachments alike.

## Requirements on other rows

| Row | Needs from this note |
|---|---|
| P1-01a, P1-01b, P2-04 | `WriteCondition::Unchanged`; case-only renames on storage that ignores case; `StorageCaps::case_insensitive`; `FileStat` version token and file identity; a move matched by identity or content written to the entry's `name` and `parent` registers, as a rename in the app is, keeping the entry and its `first`, since step 3 of [Matching](#matching) reads them (P1-02i, P1-02s); watch coalescing; streamed SHA-256 for large attachments; cloud placeholders reported as present; the `Write` op-log rules above; on the web, files and private state in one SQLite transaction; device-local substitute names for names the OS cannot hold |
| P1-04a | Link resolution through the view, case-insensitive as in Obsidian; unresolved links reported, including links left by L4 and by three-way renames |
| P1-05a | Apply core updates with the `CORE` symbol origin, never `null`; leave CodeMirror's `history()` out; handle `Reset` by lineage; keep the `Y.Text` free of `\r` |
| P1-08a | L1 to L4: segment-only rewrites replaced whole, `rw` ranges in the register, trashed and deleted notes skipped, the journal with the produced path, the L3 trigger on a changed path, each note's rewrite committed with its progress mark. Built: L1, L2, L4, `rw`, E7a, one commit for the rename and its rewrites; the journal and L3 (E37, E38) are left to P1-08c, which built them |
| P1-08c | The journal and L3 (E37, E38). L3 also covers two cases of twin groups (E5a, after P1-02e): a renamed entry that became a member of a group whose keeper is another entry, whose rename is dropped, so that its own spans take the keeper's segment, as after a repair (Known limit 10); and a link rewritten in two twins before the mark that joins them arrived, which reads both new names run together once the group forms (Known limit 12). Built: the journal in private state, L3 with both twin cases, the carry-forward and the guard; a repair carries the replaced register's `rw` ([Changes made by P1-08c](#changes-made-by-p1-08c)) |
| P1-02d | Built: the join as a function and its application in one transaction, local aliases, attachment conflict copies and merges (E17's alias half, E27 to E35), as in [Changes made by P1-02d](#changes-made-by-p1-02d). E35's merge is a mark. A local alias resolves first to its entry, then through that entry's twin group. An attachment twin whose bytes a device changed after the merge, before it saw the merge, is hidden with its member, and that device writes its bytes as a conflict copy, as in E34 |
| P1-02f | Twin groups are part of the view. Written groups only grow, but the view's groups also hold merges decided and not written, which dissolve when a twin is renamed before its mark: an incremental view handles both, a mark that names an entry not arrived yet (it joins nothing until the entry comes), and a keeper switch, which gives a whole group a new path and id at once. It leaves members out of the trashed notes it looks at, and counts every member's `rw` ranges for the keeper. Built, as in [Changes made by P1-02f](#changes-made-by-p1-02f) |
| P1-02c | Random edits, renames, moves, folder operations, deletes, outside changes, imports and (once P1-02d is merged) joins across several replicas, checking I1 to I7. Outside changes are events of one device; a folder-sync tool between devices is not modelled, since E26a (d) is a known limit. Each random insert carries a unique marker token, and I2 is checked as "every marker appears at most once". With P1-02h, attachments are created and changed in the app and outside it, twins included, and deleted to the trash and for good. Every version a device wrote is in one of that device's files at the end (its entry's, or a conflict copy's), unless the same device replaced it later, a change that saw it replaced it (its device's register of its entry, its keeper or its copy named it in the `seen` of another hash after the write), a permanent delete named it as `gone`, or a delete to the trash named it and its bytes are in that device's `.trash/` (for twins, Known limit 19). A delete counts only when the writing device saw it after the write: bytes written on an entry the device already held as deleted must stay. A write that failed but whose bytes the register names was committed, and counts. No version written once is the `blob` of two visible entries, every conflict copy holds bytes its device wrote, and every attachment shown has its bytes in a visible file of some device, unless the entry was restored while a delete for good of it named them (P4-09 fetches them), or they were removed outside the app. With P1-02l the oracle reads every delete each device holds, and a run of 10,000 must reach the resurrection, written and not, the copies of a deleted entry and of a twin member, a settled delete taken away while another hides the entry, a delete of an entry brought back, and (P1-02k) a `state` read while the write that replaced it has not arrived ([Absent registers](#absent-registers)). With P1-02p a strict run of 20,000 must also reach a `name` or `parent` read as remembered, and once every update is exchanged no device remembers a register |
| P4-02 | An entry is a tombstone only while one of its deletes applies (P1-02l; for an entry held as bytes, its `blob` is the version the delete names): no purge of tombstones or of blobs may take any other entry for deleted, whatever deletes it still carries. A delete that does not apply and can never settle (Known limit 25) is not a tombstone; P4-02 decides when its key may be dropped, which is safe only once no write of the version it names can still win the `blob` register. Ids, names, first paths, genesis ids, client ids and state vectors stay inside the AEAD envelope; the creator uploads its state as it is and joiners never upload a provisional vault document; every attached device holds the document of every live note and of every member of a twin group whose keeper is live, whatever the member's own state; a fetch of one note's pending updates with a bounded wait (step 4); tombstoned notes' histories kept until purged, a member's history only once it has been applied everywhere, and an entry that carries a mark or that a mark names never purged; compaction merges updates and never restarts a history; the purge of an entry is what removes its `first`, the path the note was created at (P1-02s), and a compaction keeps it like `name`; a way to know that every device has seen an update (tombstone purge, journal expiry); blob addresses that do not reveal a plain content hash; a twin merge's mark and the keeper's update made with it are one commit, the outbox uploads a commit's vault update no later than its note updates, and the inbox applies vault updates before note updates. A device that gets the note update first shows the copied text in two notes until the mark arrives: that is transient, and P4-12 does not count it as a failure. A delayed mark strands nothing |
| P4-08 | A join through `attach_as_joiner` once the first download has brought the shared vault document and every note document. Open editors are held read-only while it runs: an update sent between its flush and the `Reset` is refused with `lineageChanged`. A join refused as `busy` is retried. The join's copies, from its result or `join_copies`, are shown and then acknowledged (`acknowledge_join`); until then each open sends their warning again. The shared vault document given to the join is whole, with no struct held back: an entry whose `name` or `parent` is absent there is left out of the plan, and a local file with its first text is not matched to it (P1-02p). Such entries are in the shared snapshot's `left_out`, so the join could refuse a document where it is not empty, to be retried (P1-02p's review 2, F4) |
| P4-09 | A disk record for bytes fetched from another device is marked as fetched, and E34's check skips it, so that only the device that wrote bytes copies them (rule 3 of [Attachments](#attachments)). The check runs wherever a file held as bytes has a record, a trashed or deleted entry's included (P1-02h), so the mark is read in `lost` itself. An entry brought back by a change (E34a) has no file on a device that removed its own until the fetch, as after any change made elsewhere. A device whose bytes are stale deletes the version its register names, which its user never saw (rule 6 of [Attachments](#attachments)): P4-09 decides whether such a device may delete for good or overwrite before it fetches, or must fetch first. A rule for a file that appears at an attachment's path while its entry has no record there: after E34's copy or a join's, the path is empty until the fetch, and embeds of it do not show meanwhile |
| P4-12 | E6a and E26a with sync; joins under dropped and repeated messages. A twin merge's copied text shown in two notes while its mark is on its way (P4-02's row) is transient, not a failure |
| S-01 | A person a note is shared with learns its genesis id, and with it can confirm a guess of the note's first text, even if that text was later deleted. The sharing spec decides whether a shared note starts a new history from its current text. A person given a vault document, or the entries of a folder, also reads each note's `first` (P1-02s): the path the note was created at, which can hold a title or a folder name the user renamed away, also one renamed before the vault was attached. S-01 treats `first` as it treats `name`, and decides whether a shared entry carries it |
| P1-02o | Built: step 4 pairs folders through the notes step 3 matched, reading each note's first path as step 3 does (`first`, or the registers for an entry a format-3 core made). No key is added for folders or attachments, and `meta.format` stays 4 ([Why step 4 pairs folders through notes](#why-step-4-pairs-folders-through-notes)) |
| P4-01 | The threat model's list of the metadata in the vault document names `first` (P1-02s): the one field that keeps a note's title, and the folder names above it, after the user renamed them out of view. It is inside the AEAD envelope like `name`, so it is plaintext only on a device that holds the vault key: a stolen or compromised device reads the titles a user renamed away, until the entry is purged. A joiner's step 5 uploads the first paths of its notes, renamed ones included. The ciphertext of a note's insert grows with its first path's length, its folders' names included, where it carried the name and a folder id before |

## Crate versions

Checked with `cargo info` on 2 December 2026. Re-check before pinning.

| Crate | Version | Used for |
|---|---|---|
| `yrs` | 0.28.2 (the latest), default features | Both documents |
| `similar` | 3.2.1, features `unicode` | The diff (lines, then grapheme clusters). `wasm32_web_time` is not needed because no deadline is set |
| `sha2` | 0.11.3 | Genesis ids, file hashes, attachment hashes |
| `unicode-segmentation` | 1.13.3 | Pulled in by `similar`'s `unicode` feature; the prefix and suffix trim on grapheme boundaries |
| `yjs`, `y-codemirror.next` | 13.6.33, 0.3.6 (as in P0-S4) | The editor (P1-05a) |

Considered and not used: `imara-diff` 0.2.0 (faster, lines only), `dissimilar` 1.0.11
(diff-match-patch with semantic cleanup, characters only, no line stage).

## Open questions

1. **State vector growth.** A fresh client id per load, and per editor session that types,
   adds about 10 bytes to each note's state vector, forever. Storing client ids is ruled
   out ([Client ids](#client-ids), rule 3). P1-16b measured it: about 9 bytes a client;
   after 2,000 sessions a note's state vector is 19.7 KB and `open_doc` takes 2.4 ms
   ([performance.md](performance.md)). Nothing is changed before sync adds clients.
2. **Conflict copy names** (`(conflict YYYY-MM-DD)`) and clash suffixes (` 1`) are not
   localized and may clash with real names; the suffix search handles the clash, not the
   meaning.
3. **UTF-16 and Latin-1 `.md` files** are read-only in v1. Decoding them, and writing them
   back in their encoding, is possible later.
4. **The mass-delete thresholds** (50 files and 20%, all of more than 3) are a guess.
   P2-04 tunes them.
5. **Accepted agent edits and undo**: P3-09 decides whether they go through the editor so
   that Ctrl-Z undoes them.

Answered by the review: three or more concurrent renames are best effort, with no held
rewrites; no redirect from old names in v1; the 53-bit genesis collision is accepted;
lazy documents only while a vault is provisional; the `base` 0 merge condition is kept,
which means a note renamed once and then met by its twin, two notes from a template that
inserts the time, and two notes whose first text is empty all end as `Name 1.md`;
tombstones are purged when P4-02 says every device has seen the delete; names one OS
cannot hold get a device-local substitute.

## Changes made by P1-02b

Building the model ([the implementation plan](document-model-impl-plan.md)) changed or
settled these points. The rest of the note is as built.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | A delete needs the note's state vector (`gone`) | When the document is not here yet, the delete fails with `Error::Busy`, retryable (code `vaultInUse` until P4-12 adds `syncPending`) | Only an attached vault before its first download meets it |
| 2 | `dm_tail` keyed by `(doc, seq)`, `seq` per document | One `seq` for all documents (a rowid table, `AUTOINCREMENT`), indexed by `(doc, seq)` | One counter needs no lookup of a document's last row; `cand_upto` and the cuts compare `seq` within one document, which stays ordered |
| 3 | `write_file`'s `modified` | Accepted and not applied yet: the file gets the storage's own time | P1-15b, which imports with file times, applies it on both write paths |
| 4 | `FileIdReplaced` when a merge is written | Sent when the loser leaves the view. Until the keeper's document arrives, reads and edits through either id go to the loser's document held here, and the keeper's file is not written (E5) | The view merges the entries before the documents are merged; the ids must keep working in between |
| 5 | `collisionRenamed` from the device that resolves a clash | Also sent by each device that receives the written repair, once per repair | Every device's user sees the rename |
| 6 | A repair of a file's parent | None: only folders form cycles, and a deleted folder with a new child shows again (E12), so a file's parent is never repaired | No case produced one |
| 7 | The test harness | Crate-internal and `cfg(test)` (`vault/testkit.rs`); the replica seam (`apply_remote`, `replica_state`, `export_since`) is crate-internal and provisional until P4-08 | It drives seams other rows will shape |
| 8 | A folder rename's and a folder delete's events | One `Folder*` event; no `Entry*` event for entries it covers | A folder of more than 1,024 files would overflow every subscription's queue (core-api.md, change 11; proposed) |

## Changes made by P1-02c

P1-02c's random runs ([the plan](document-model-impl-plan.md#fixes-from-p1-02cs-random-runs))
found these. The sections above are updated.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | A twin merge put the loser's text into the keeper at once and wrote the mark with the repairs, after a 0 to 2 s jitter | The text and the mark are one commit, at once; text follows only a written mark | A rename in between ended the clash with the text already merged: doubled |
| 2 | A loser's later edits were carried when its state vector passed the keeper's | Its diff is applied every time; a mark a delete overwrote carries once more | Deletes add nothing to a state vector |
| 3 | A waiting loser's file stayed where it was | It follows the keeper's path; the flush rests while another entry's file holds a new note's path | A renamed keeper left the loser's file behind, and the flush retried for ever |
| 4 | A folder that must move under its own path (a cycle broken differently on two devices) was refused by storage | It steps aside to a `.robsidian-move-` name in its parent first, through the op log | The folder stayed where the view no longer had it |
| 5 | A failed write (a storage error, not a crash) left its op-log row and candidate | The row and the candidate end, as for every other file operation | Recovered later against a changed file, the candidate became the base and lost in-app text |
| 6 | `write_file` took its bytes over a document without the file's unmerged outside change | The file is merged first, the bytes against the file's text | The change came in twice |
| 7 | The merge by hunks judged a hunk from its ranges | Both sides must stand for one base range | Deletes dropped or undone, text doubled |
| 8 | A new file's write began its row before it met an untracked file at its path | The path is looked at first | Recovery merged that file into the note and lost its text |
| 9 | Recovery of a `Rename` whose file changed outside left the record at the old path | The file found only at the new path is the note's, recorded there with its old stat | The scan imported it as a second note |

Row 2's "a mark a delete overwrote carries once more" is replaced by P1-02e: no mark is
overwritten any more.

## Changes made by P1-02e

P1-02e ([#195](https://github.com/radumarias/robsidian/issues/195)) fixed Known limits 8
and 9, which P1-02c's random runs had found, with the design in
[Twin groups](#twin-groups). The sections above are updated, and the two limits are gone.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | A file merge was `state ["merged", into]`, one value of the `state` register | A mark, `merged:<keeper> [born, keeper born]`, a key of its own that is never removed; a file's `state` is `live`, `trashed` or `deleted`; `meta.format` 2 | A restore, or a delete and an edit past it, could win over the mark (E5b) |
| 2 | A merged file stood for the entry in its `into`, followed to the end, with a loop rule | It stands for its twin group's keeper, the member with the smallest `(born, id)`; text goes from every member to the keeper of its written group | A twin merged into two keepers on two devices was in both (E5a) |
| 3 | A mark a delete overwrote carried the loser's edits once more | Every member's edits are carried every time; no mark is overwritten | Row 2 of P1-02c's table is no longer needed |
| 4 | `restore` of a merged loser wrote `live` | It restores the group's keeper | A member must not leave its group |
| 5 | An edit past a merged loser's delete wrote `live` on it | No resurrection is written for a member; its edits go to the keeper, which comes back when they are past its own delete, in the same step | As 4 |
| 6 | A trashed note's edits past `gone` left out the `rw` ranges listed for that note | For a group's keeper, those listed for every member too | A rewrite in a member reaches the keeper with the same item ids (E7a) |
| 7 | A loser's disk record went to the keeper only when the file was at the keeper's path already | A member's file moves to the keeper's path when the keeper has no file here, and its record follows | A rename of the twin left the file elsewhere; it was removed and the keeper's written anew, losing its envelope (E5a on B) |
| 8 | `meta.format` 1 | 2; a format-1 file `state ["merged", into]` reads as `live` with a mark that keeps `into` the keeper | Marks are a new shape of the document |

## Changes made by P1-02d

P1-02d ([#161](https://github.com/radumarias/robsidian/issues/161)) made these changes,
which settle or change the join, aliases and attachment copies as the
[implementation plan](document-model-impl-plan.md#attaching-p1-02d) builds them. They were
proposed before the code and revised after the [advisor's review](#advisor-review-p1-02d);
the sections above say the same.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | The joiner applies its plan in four steps, each with a progress mark (`dm_join`), so that a restart resumes after the last one | The plan is committed in one private-state transaction: the vault document replaced, note documents taken, kept or re-keyed, disk records re-keyed or given to the copies, aliases, folder ids, the list of copies and `attached`. Files then follow the view through the op log, as after any remote change. `dm_join` keeps only the list of copies | No step changes a file that private state does not already describe, so a crash before the commit leaves the provisional vault as it was, and one after it is finished by the op log at open. No edit is made twice, and there is no half-applied plan to resume |
| 2 | R3 and an attachment with another hash: write the copy's file after checking the local file's hash, skip a copy with the same bytes left by an earlier run, then overwrite the file at the path | The local file is the copy: its disk record goes to the copy's entry and files following the view move it to the copy's name, bytes and envelope kept. The shared note's file is then written at the path, in that envelope. A change made to the file meanwhile is merged into the copy, whose record it now has | Nothing is written twice and no check is needed. With point 1 there is no earlier run whose copy could be found (E31). The file at the path keeps the line endings and BOM the user's file had |
| 3 | `plan_join(local, shared, env) -> JoinPlan`, with `deleted` paths, local texts and file hashes in `Provisional`, and a list of files to move | `plan_join(local, shared, case, env) -> Result<JoinPlan>`. `Provisional` holds the vault's snapshot and view, each note's state and first text, and each disk record's hash; texts, genesis ids and the paths of notes deleted while provisional are read from them. The plan names, by shared id, the rule, the base and tail to store and the hunks applied; files to move follow from the view | Step 2 matches by key where storage ignores case; an update that does not decode, or a matched note whose shared document is missing, is an error |
| 4 | R2: "apply the hunks taken as one update" | The bases known are one text (genesis ids are content-addressed), except when each side's text is the other side's first text: then no base is known and R3 applies. The note's stored base is the base's state, which the shared document holds, and its tail the shared state and the hunks' update; the file is written at once | [What the core keeps](#what-the-core-keeps-for-each-note): after a merge by hunks whose write is pending, the base is an ancestor of the file and of the document. In the crossing case the two bases give different merges |
| 5 | Twin groups came after the join was written | Only visible shared files are matched, so a group meets the join through its keeper. Every decision reads the keeper's document merged with each member of its written group (the marks); a merge the view decided and nobody wrote moves no text. Members' documents are stored as received. The join's new entries have `rev` R (the shared `max_rev` + 1) and `base` 0 | A rule that read the keeper alone could keep the joiner's text over a member's (R1, R0) or trash a note a member had edited (E33). Reading an unwritten merge would put a member's text in the keeper before its mark, which a rename can then dissolve (Twin groups, rule 4) |
| 6 | "The joiner keeps a local alias from each old id to the new one" | An alias is one step, to the shared entry the old id was matched to (for R3 and a file copy, the shared entry at the path), never removed. Every call resolves the alias first and then the entry's twin group (E17) | A vault is joined once, so aliases do not chain |
| 7 | Notes deleted while provisional: only step 6 | They are not uploaded. A tombstone matched in step 6 is aliased to its shared note; every local tombstone's document and record are dropped, and its file stays in `.trash/` as a plain file | They were never shared, and a restore on the joiner reads the shared document |
| 8 | Attachments at a join: equal hash takes the shared entry, else a copy | Also notes held as bytes, compared by hash; and a pair where one side has a document and the other bytes is a copy of the local file in its own form. Until P4-09 brings the shared bytes, the path of a copied file is empty on the joiner | They have no document to compare; such a pair was otherwise refused for good |
| 9 | One `conflictCopy` warning per join, listing every copy | One warning with the first copy's path in path order; the join's result lists every copy for P4-08 to show. The list is kept until acknowledged, and each open sends the warning again | A `CoreError` holds one path. A crash after the commit would otherwise lose the warning |
| 10 | While attaching, the joiner holds open sessions read-only | R0 keeps the document and its lineage under the shared id: the session moves to it with no `Reset` and gets the shared edits as updates (E27). R1 to R3 send a `Reset`, and an update sent during the join against a replaced document is refused with `lineageChanged`. Holding the editor read-only is the UI's (P4-08) | The core refuses what it cannot apply; it has no read-only state for one session |
| 11 | E34: "A device whose write lost knows it" | Each after-change step checks every visible file with no document whose disk record's hash is neither the register's hash nor in its `seen`: the device makes the copy (a new entry with `blob [hash, size, []]`, the record moved to it, the file moved), with one `conflictCopy` warning. The original then has no record here, so it is done once | The disk record is what this device wrote or read; a device whose record is in `seen`, or that never had the bytes, makes no copy |
| 12 | P1-02d's row: whether a twin attachment member whose bytes a device changed before it saw the merge is written as a conflict copy | It is: when leaving the view, a member whose record hash is neither its keeper's `blob` hash nor in its `seen` is copied as in point 11, not removed and not standing in for the keeper | Its bytes exist only on that device |
| 13 | Nothing asked of P4-08 and P4-09 about joins and copies | P4-08's row: editors held read-only during a join, `busy` retried, copies shown and acknowledged. P4-09's row: a disk record for fetched bytes is marked as fetched and skipped by point 11's check; a rule for a file that appears at a copied attachment's path before its fetch | Only the writer holds its bytes for certain (rule 3 of [Attachments](#attachments)), and the core cannot hold an editor still |

## Changes made by P1-02g

P1-02g ([#221](https://github.com/radumarias/robsidian/issues/221)) looked at strict runs
11631 and 16981 of P1-02c's random test, which failed with "zombie: deleted … is back in
a.md" on `main` before and after P1-02e. **The test's oracle was wrong. The model is
right, and its code is unchanged.**

Both runs shrink to one device. A note has in-app edits not yet written, and its file an
outside edit left for a later scan. A permanent delete finds the file changed and merges
it by hunks first; the merged text is past `gone`, so the note comes back (E7), and the
write of that merge waits for the next flush. A second outside edit arrives before it,
its merge conflicts, and it goes to a conflict copy that holds the whole file (Known
limit 7). The markers the file shared with the note were then in both notes, and the run
deleted some of them from the copy: by an outside edit in one run, in the app in the
other. The test took that for a delete everywhere and reported the note's own markers
as deleted text come back. Nothing was deleted from the note, and nothing was lost or
doubled beyond the copy that Known limit 7 makes.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | Known limit 7: a second outside change "before the core's own write" | Also: after a delete for good that an outside change brings back, the window lasts until the next flush; the copy and its note each keep the text they shared, so a delete in one leaves the other; text deleted in the app and not written yet is in the copy | What the two runs did. It is the behaviour this note describes: the edit wins over the delete, and a conflicting change in that window goes to a copy |

The test now counts a marker that a copy held when it was made as being in two notes:
a delete from one of them leaves it in the other, where it is still checked. Its check of
deleted text also knows a renamed copy by its id, as I2 does.
`delete_in_a_conflict_copy_leaves_its_note` and
`in_app_delete_in_a_conflict_copy_leaves_its_note` replay the two shrunk runs in strict
mode; both fail with the old oracle.

## Changes made by P1-02h

P1-02h ([#225](https://github.com/radumarias/robsidian/issues/225)) builds "Attachment
changed and deleted at once: the change wins", which was Known limit 15, as rule 6 of
[Attachments](#attachments) with E34a to E34d. Proposed before the code and revised after
the [advisor's review](#advisor-review-p1-02h); the
[implementation plan](document-model-impl-plan.md#attachments-change-wins-over-delete-p1-02h)
says where each point goes.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | Only a note came back from a delete, when this device found its document edited past `gone` | An entry held as bytes whose `blob` hash is not its `gone` comes back too: the view counts it as live on every device, from the vault document alone, with a `resurrected` warning, and the repair task writes `state ["live"]` when `gone` is in the `blob`'s `seen`. A twin group's member is not looked at. Trash and permanent deletes alike | A permanent delete that raced a change removed the changed bytes on the device that wrote them, the only copy (E34a). The write waits for `seen` because a delete can arrive before the change it saw (E34d) |
| 2 | `gone` for an attachment: "its hash"; the scan's outside delete and E22 (b) by an outside change wrote the disk record's hash | Always the hash the `blob` register holds on the deleting device, as `delete` already wrote; the record's hash only for an entry with no `blob` | With rule 1 a stale record's hash in `gone` (the device had not fetched the newer bytes) would bring the entry back at once, undoing a delete the user just made; the delete is of the version the device's replica names, as a note's `gone` is its document's state vector |
| 3 | E34's check looked at visible files, and at a twin member against a keeper that is visible | Every file held as bytes that has a record here, whatever its entry's state; a copy of a trashed or deleted entry, or beside a keeper that is, goes in the folder the entry's `parent` register names, under its `name`. The check is made where the file would be trashed or removed, not only in an earlier pass: a file whose copy cannot be written stays | A change that lost the register to a write the delete saw was trashed or removed with nobody else holding it (E34b); so were a member's changed bytes when its keeper was deleted (E34c) |
| 4 | Files followed the `state` register for an entry that shows nowhere | An entry the view brought back keeps its file while it shows nowhere (its folder has not arrived), as a live one does; a member keeps its file while its keeper is neither trashed nor deleted and shows nowhere | Its file was removed as for a delete, and with it the only copy of the change (the advisor's B1) |
| 5 | A change of bytes wrote only the `blob` | On an entry whose `state` is not `live` (brought back, not written yet), it writes `state ["live"]` with the `blob` | Changing the bytes back to the version the delete named made the hash equal `gone` again, and the entry and its only file went (the advisor's B3) |
| 6 | `delete` took `gone` from the register while the file had an outside change not merged | An entry held as bytes merges its file first, in `delete` and `delete_folder` | The merge after the delete then brought the entry back with a `resurrected` warning, as if another device had changed it |
| 7 | A file a device took back from `.trash/` for an entry brought back was not checked | The step runs again, so E34's check sees it | The device's own bytes there may have lost the register; they become a copy |

What does not change: a note's resurrection, the delete-wins-over-rename rule, E34 and
E35 for visible entries, and a twin member's own `state`, which is still not read. A member
whose changed bytes its keeper's delete did not see becomes a copy; it does not bring the
keeper back, as a member's note edits would.

Considered and not used:

- **`gone` as the device's disk record hash**, so that a device holding stale bytes (the
  register names a newer version not fetched yet) could not delete a version its user
  never saw. Every such delete would come back at once, and an attachment could not be
  deleted on that device until its bytes arrive; the scan's outside delete of a stale file
  would come back too. A note's `gone` is likewise its replica's state, not what the
  editor last drew.
- **Never writing the resurrection back**, or always writing it. The view decides it
  from the vault document alone, so the write is not needed for agreement; but every
  other repair the view decides is written, and `restore` reads the register. Always
  writing it would freeze a verdict that E34d shows can be transient. It is written when
  it is final (`gone` in `seen`), which covers E34a, the common case, and an entry the
  view shows without the write is live for every flow that reads the view.
- **Reading `seen` as well as the hash.** The only case the hash alone keeps deleted
  after a concurrent change is a change that ends on the bytes the delete saw (`h0` to
  `h1` and back to `h0`): nothing is left that the delete did not see. Every other
  concurrent change leaves another hash. A `gone` that is not a 32-byte hash (none is
  written) counts as another hash, so the entry errs toward coming back.

## Changes made by P1-02j

P1-02j ([#230](https://github.com/radumarias/robsidian/issues/230)) looked at strict run
16164 of the random test, which failed I4 on `main` after P1-02h: "d2's `c 1.md` was
`N1w\r\n` and is now `N1w\n`". **The test's oracle was wrong. The model is right, and its
code is unchanged.**

The run shrinks to 16 operations on three devices. d2's `c.md` is written by the app as
`N1w\n`. An outside change of its line endings alone makes it `N1w\r\n`, and step 3 of
[Merging a change](#merging-a-change) records it with no edit and no write: the disk record
holds the CRLF envelope, and the next write would keep it (E21 f). That next write is for
an edit, though: d2 deletes the note's only line break, and the file becomes `N1w`, which
has no line break, so its envelope is `\n` ([Decoding and encoding](#decoding-and-encoding),
step 3). An edit from d0 then brings a line break back, and d2 writes `N1w\n`: a new line
takes the most common ending of the file as it is. The text was the outside writer's again,
and the test, which compared only the texts at the end, took the file for one the core had
no reason to edit. I4 holds: the core edited the file, and each write changed only the line
it touched.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | E21 (a) to (e) | (f): an outside change to CRLF alone is kept, until an edit leaves the file with no line break | What run 16164 did, written down |
| 2 | Known limit 16 | Unchanged, with why it stays | Run 16164 is not that case, and a fix is a change of private state's layout |

The test now holds a note's file to the bytes the outside writer left only until the core
writes another text at that file, for an edit made on that device or on another: from
then on, the line endings it writes follow E21 from the file as it is. A text that comes
back to the outside writer's does not bring their envelope back. A write the core makes
while the text is unchanged is still a failure.
`crlf_note_left_with_no_line_break_is_written_with_lf` replays the shrunk run, and the
whole run of the seed, in strict mode; the shrunk run fails with the old oracle.
`e21f_crlf_kept_until_no_line_break_is_left` is the case on one device, on both backends.

Considered and not used:

- **Keeping CRLF for a file left with no line break**, so that a line break added back is
  written `\r\n`: an envelope that remembers an ending the file no longer shows. A file
  with no line break records `\n` however it was made, by the core or by another tool, as
  Obsidian writes new files; a note with no line break that another tool wrote would need
  the same rule, and E21 would then depend on the file's history, not its bytes.

## Changes made by P1-02i

P1-02i ([#226](https://github.com/radumarias/robsidian/issues/226)) decides step 3 of
[Matching](#matching) for notes made from one template, which was Known limit 17.
Proposed before the code and revised after the
[advisor's review](#advisor-review-p1-02i); the
[implementation plan](document-model-impl-plan.md#join-matching-notes-from-one-template-p1-02i)
says where each point goes.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | Step 3 matched any two unmatched notes with one non-null genesis, each the only one with it on its side | Not when both [first paths](#words-used-here) are known and differ by key. A first path is known when the note's `name` and `parent` are `base` 0, no folder above it was renamed or moved at or after the note's `rev`, and the view shows the note at exactly the path its registers give | Two notes made from one template under different names became one note (E32b). A rename or move on either side, of the note or of a folder above it since the note was made, by a user or a repair, still matches (E32, E32a, E32c) |
| 2 | Step 5 added every unmatched local note with its `name` and `parent` at `base` 0 | A note whose first path the joiner does not know is added with `base` 1 on the register the joiner changed: `name` when it renamed the note, `parent` when it moved it, or when neither changed and a folder, a repair or the view did | Otherwise a later joiner reads the first joiner's renamed note as created at its new path and keeps its own unrenamed copy apart: the note shows twice on that device (the advisor's blocking point). Marking only the register that changed keeps a later joiner's rename of a note the first joiner moved, and the other way round ([advisor review 2](#advisor-review-2-p1-02i)). A marked entry is never merged as a twin: a clash with it gives `Name 1.md` |
| 3 | A rename made outside the app and read by the scan as a delete and a create: step 3 matched the new entry with the other side's note | The join treats it as the delete and the create it was recorded as. On the joiner, step 6 trashes a shared note at its genesis and the rename stands; on the creator, the joiner's copy joins as a note of its own (Known limit 14) | The registers cannot tell that entry from a template's note. P2-04's matching by file identity or content records most such moves as renames, which step 3 matches (E32d) |
| 4 | - | Known limit 22: a template's note renamed or moved on one side is still matched. Known limit 23: a folder renamed on one side before a join; it predates this row | What the rule cannot decide, and what deciding it showed |

Considered and not used:

- **The note's own `name` and `parent` alone**, as first suggested: match only when one
  of them has `base` above 0 on one side. A folder renamed or moved above a note changes
  its path without touching those registers, so every note in a folder renamed on one
  side would have shown twice (E32c). And a repair the view had decided but nobody had
  written would have counted or not as the join came before or after its write.
- **Every write of a folder above the note**, whenever it was made. A note made in a
  folder renamed earlier would have an unknown first path for good, and would still be
  matched with another note from its template (the advisor's point 3).
- **Users' writes only, not repairs.** A repair moves a note as a rename does: a cycle
  break moves a folder and everything under it, and a clash repair after a user's rename
  leaves `by: "repair"` on the register. Not counting it would show such notes twice.
- **Marking the folders step 4 adds** as well as the notes. A note under a folder the
  joiner renamed already carries the mark; marking the folder would also make every note
  made in it later unknown, which widens Known limit 22.
- **The joiner's first paths kept in private state**, as its first texts are. That would
  decide the joiner's side of Known limit 22 only: the creator's first paths are not in
  the shared vault document.
- **Matching a rename the creator's scan read as a delete and a create through its
  tombstone** (a shared tombstone with the same genesis at the joiner's path). It cannot
  tell that rename from a note deleted and another made from the same template.

## Changes made by P1-02m

P1-02m ([#233](https://github.com/radumarias/robsidian/issues/233)) fixes Known limit 18:
a note whose file is not UTF-8 any more keeps those bytes when another device deletes it
for good (E22a, and the row "A note whose file is not UTF-8 any more" in
[Deletion and tombstones](#deletion-and-tombstones)).

| # | Was | Now | Why |
|---|---|---|---|
| 1 | The file of a note whose record is suspended was removed on a delete for good, like any note's file whose record is unchanged | It becomes a conflict copy next to the entry, a note held as bytes, with a `conflictCopy` warning, as E34's copies are made (at the entry's `name`, in the folder its `parent` register names); a file whose copy cannot be written stays where it is | The delete named only the note's text. Those bytes are in no document and on no other device, and were lost |
| 2 | A delete for good made here left the file to files following the view | `delete` and `delete_folder` remove a suspended note's file after their commit, when it still matches its record | Otherwise change 1 would answer the user's own delete with a copy of what they had just deleted |

What does not change: a delete to the trash moves the file into `.trash/`, which keeps the
bytes; a file changed again since its record is merged first, so text past `gone` brings
the note back (E7). A twin group's member is not looked at: once its text is in a keeper
that has its own file here, its file is removed as before, a suspended one included
(Known limit 27, since fixed by P1-02r).

Considered and not used:

- **Keeping the file where it is, with its record.** The entry shows nowhere, so the path
  would stay held by a file no view names, a new note there could never get its file, and
  the bytes would still be on this device only. The copy is synced like any entry held as
  bytes.
- **A copy on every delete for good, this device's own included.** The user deleted the
  note where its file is; a copy would bring back what they had just deleted.

## Changes made by P1-02k

P1-02k ([#231](https://github.com/radumarias/robsidian/issues/231)) looked at strict run
19564 of the random test, which failed I2 on `main` after P1-02j: "doubled: J1v in
`a 1.md` and `a.md` on d0", with `collisionRenamed` and `resurrected`. **The model was
wrong, not the test's oracle.** The fix is [Absent registers](#absent-registers).

The run shrinks to 12 operations on three devices. d1 creates `a.md` from `J1v\nV2p\n`,
sends it to d0 and trashes it; d0 edits it, an item past the delete's `gone`. d0 then gets
an update from d2 made against a state vector ahead of d0's: it holds no structs, only
d2's delete set, which deletes the `live` item of the note's `state`, while the `trashed`
item that replaced it never comes. The key read as absent, and the snapshot left the
entry out. On d0, `a.md` was free in the view while the note's file and disk record were
still there. d0 created a new note at `a.md`, whose file waited for the old one to go, and
a `write_file` built from the file at `a.md`, the old note's text, went into the new note.
When the trash arrived, d0's edit brought the old note back (E7), it met the new note at
`a.md`, the clash renamed it `a 1.md`, and the text was in both.

So the row's question has its answer: a note brought back that meets a new note at its
path carries none of the new note's text, and the test needs no excuse for it. The text
was in both because the device wrote one note's file into another, which only the entry
left out allowed: its view and its files disagreed over a state of the vault document
that Yjs makes in the normal course.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | An entry with a register that does not decode is left out of the snapshot (the implementation plan's `model/snapshot.rs`), an absent register included | An absent `state` reads as `live`, a file's and a folder's. An absent `name` or `parent` still leaves the entry out (Known limit 24) | A register a write replaced reads as absent until the write arrives; the entry kept its file and lost its path |

`absent_state_keeps_a_note_at_its_path` replays the shrunk run, and the whole run of the
seed, in strict mode; the shrunk run fails on the code before P1-02k.
`absent_state_reads_as_live` is the rule on two replicas, for a file and a folder. The
random runs count `absent state read as live` and must reach it in a run of 10,000.

Considered and not used:

- **An oracle excuse** for a brought-back note that meets a new note at its path, as for
  Known limit 7: nothing but the entry left out put one note's text in the other.
- **Keeping the value the device read last** (its previous snapshot) for any absent
  register: it covers `name` and `parent` too, but it is a fact of the device's memory,
  lost on a restart, read for every register. It, or the path of the device's file, is
  what Known limit 24 needs.
- **Refusing a create at a path that another entry's file holds here**: it misses a note
  created there on another device, which the view puts at that path while the old file is
  still in its place.
- **An absent `state` read as trashed**: the entry leaves the view and its path is free,
  as before.

## Changes made by P1-02n

P1-02n ([#234](https://github.com/radumarias/robsidian/issues/234)) fixes Known limit 20:
a twin's file that stood for its keeper no longer goes to `.trash/` with the keeper when
the keeper is trashed before the mark that joins them is written (rule 4 of
[Attachments](#attachments)).

| # | Was | Now | Why |
|---|---|---|---|
| 1 | On a device where the view merged two attachments added with the same bytes and the keeper had no file, the member's file stood for the keeper and its record became the keeper's (`after::carry`). When the keeper was trashed before the mark was written, the merge dissolved and the member showed again, but the file went to `.trash/` with the keeper (or, deleted for good, was removed) | Files following the view, where a trashed or deleted entry held as bytes leaves the view, first look at the visible entry at its file's path: an attachment with the same hash and no file here takes the file and its record, and the file stays where it is. The check comes after the file is confirmed unchanged, before E34's copy and before the trash or the removal | The member showed with no file at its path until P4-09's fetch; after a delete for good, the bytes the member's device wrote were removed. The file holds exactly the member's bytes at the member's path, whoever's entry it was recorded under |

What does not change: a member of a group the written marks make is never visible, so a
keeper trashed after the mark takes the group to the trash as before (Known limit 19 for
a member's file there). The keeper's own device, where the file was the keeper's from the
start, gives it to the member too when the member is visible at that path with no file
there: the bytes are the same, and the keeper has none in `.trash/` on that device. The
group still dissolves, as the view's merges always did when a twin left the view before
the mark: trashing the one note a device shows leaves the member showing.

Considered and not used:

- **Writing the mark in the trashing transaction**, the row's other fix. It covers only a
  trash made on a device that holds both twins, with a vault it can write. A trash made
  on the keeper's device before it hears of the member, and one that arrives before this
  device's repair task writes the mark, both still dissolve the group with the member's
  file under the keeper. Which entry a file belongs to is decided on the device that
  holds the file, from what that device sees then, and so is the fix. It would also make
  a delete write more than the entry's `state`.
- **Remembering in the disk record that a file was carried from a member.** A change of
  the private state's layout, for a fact the path and the hash already give: a file at a
  visible attachment's path holding that attachment's bytes is that attachment's.
- **Matching on the hash alone**, so that a member renamed before the trash also takes the
  file. Its file would move to another path when the user trashed something else, and a
  member renamed before the mark leaves the merge at once: the keeper keeps the file
  while it shows, which is not this limit.

## Changes made by P1-02l

P1-02l ([#232](https://github.com/radumarias/robsidian/issues/232)) fixes Known limit 21:
the `state` register keeps one delete, so a delete that saw a change can be undone, and
one that did not can stand. Every delete is now kept, each under a key of its own, and a
write takes away only the deletes it answers. Notes had the same fault and take the same
fix (change 8): the row was widened to "Deletes, every `gone` kept" by a stated row change.
Proposed before the code and revised after the
[advisor's review](#advisor-review-p1-02l); the
[implementation plan](document-model-impl-plan.md#attachment-deletes-every-gone-kept-p1-02l)
says where each point goes.

Words used below:

- A **delete** is one user's (or one flow's) delete of an entry: its mode, to the trash or
  for good, and its `gone`.
- The **version** of an entry held as bytes is its `blob` register's hash and `seen`
  together. A delete names the version its replica held.
- A delete **applies** when it still deletes the entry: for an entry held as bytes, the
  `blob` register holds the version it names; for a note, this device's document has no
  item past its `gone` (link rewrites listed in `rw` left out, as before).
- A delete is **answered** when it does not apply, and **settled** when it can never
  apply again: for an entry held as bytes, the `blob` register proves it descends from
  the version the delete names (from some place in `seen` that holds `gone`, `seen` is the
  delete's chain, `gone` and the delete's `seen`, to the chain's end, or to the end of a
  `seen` cut at eight; a `seen` that just ends early proves nothing); for a note, as soon
  as it is answered, since items are never taken out of a state vector.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | A file entry's `state` register held one delete, `["trashed", gone]` or `["deleted", gone]`, and a restore or a resurrection wrote `["live"]` over it | Each delete is a key of its own on the entry, `del:<client>`, keyed by the client id of the writer's vault document: `["trashed" or "deleted", gone]`, and for an entry held as bytes `["trashed" or "deleted", gone, seen]`. A write that takes a delete away removes its key (`MapRef::remove`). The `state` register is written `["live"]` at creation and is otherwise read only as a delete of format 2 | Two deletes made at once both survive the merge, so the rule can read each one. A removal takes away only the item it saw: a later delete by the same client, made at once, stays |
| 2 | An entry held as bytes came back when its `blob` hash was not the hash its `gone` names | It is hidden while at least one of its deletes applies, and comes back (the view counts it live, with a `resurrected` warning) when every delete is answered. A delete names a version, the hash and `seen` together: a change back to the bytes a delete named makes another version, so it does not apply again | Two deletes, one before a change and one after it: the second applies and the entry stays deleted, whichever device's key sorts first (Known limit 21, first case). A device that saw the change and not the delete changes the bytes back: its version is not the one the delete named, and the entry stays live on every device whatever was written first (third case) |
| 3 | A resurrection wrote `state ["live"]`, which took away every delete, also one made at the same time by a user who saw the entry back | The repair task removes the keys of the settled deletes, and only those (`Repair::Undelete(id, keys)`, which was `Resurrect`). It does so also when another delete still applies and the entry stays hidden | A new delete made at once with the resurrection has its own key, which the repair did not see, so it stands (Known limit 21, second case) |
| 4 | A delete wrote its `state` over the one before | A delete removes the deletes it saw that it covers, and adds its own: for an entry held as bytes, the deletes whose version is its own or one its own descends from; for a note, the deletes whose `gone` its own `gone` contains. Other deletes stay | A delete made over an earlier one that waits for the change it saw (E34d) must not take it away: when that change arrives and wins, the earlier delete applies |
| 5 | A change of bytes on an entry that is not live wrote `state ["live"]` with the `blob` (P1-02h's B3) | It removes, in the same transaction, the deletes its new version settles (those whose version its version descends from). A delete that waits for the change it saw stays, and so does one that can never settle (Known limit 25) | B3 kept a change back to the deleted bytes from deleting the entry again. With versions it cannot: the change back is a new version |
| 6 | A restore wrote `state ["live"]` | A restore removes every delete it saw. A delete made at the same time, which the restore did not see, stands | The user restored what was in their trash; a delete they did not see is not theirs to undo |
| 7 | Trash or for good was the mode of the one delete the register kept | An entry is deleted for good when a delete for good applies, else trashed when a trash applies | Two deletes made at once in two modes give one answer on devices that hold the same state, and a trash its user did not see does not undo a delete for good. A delete needs an entry that is shown, so no device makes a delete for good over a trash it holds (the advisor's review 2, N4) |
| 8 | A note came back when this device found its document edited past `gone`, and the write took every delete away | The same rule per delete: a note comes back when every delete is answered here, and the repair removes the keys of the answered ones | The note side had the same fault, found while writing this: two deletes of a note, one before an edit and one after it, brought the note back when the register kept the first |
| 9 | `meta.format` 2 | `meta.format` 3. A core of format 3 reads a format-2 `state ["trashed" or "deleted", gone]` as one delete under the key `state`, with no `seen`, which names a version by its hash alone, as P1-02h did; taking it away writes `state ["live"]` with `try_update`. A core of format 2 opens a format-3 vault read-only (rule 5) | Only tests and vaults on one device hold format-2 deletes: sync is not built. Reading them in place needs no migration, which two devices could make twice |
| 10 | Readers of `state` took a value other than `live` for a hidden entry | Whether a delete still applies is the view's: `View.dead` holds each hidden entry and its mode, and files, `restore`, op-log recovery, join's local tombstones and the twin keeper's check read it, or `View.revived`. `FileRec::state()` sums up the deletes for tests | An entry with a delete that never settles is live, though it carries a delete (the advisor's N2) |

What does not change: a twin group's member's deletes are not read (its keeper's decide);
E34d's delete that arrives before the change it saw is shown and not written; the disk
side (a file is trashed or removed only when its record's hash is the `blob` register's
or in its `seen`); folder deletes, which have no `gone`; and the warnings, which still go
to the entries that enter `View.revived`.

Considered and not used:

- **A key per delete** (`del:<client>.<clock>`) instead of one per client. Every key is
  unique, but a session that deletes and restores one entry many times leaves as many
  keys. A client's later delete has always seen its earlier one, so one key per client
  loses nothing, as the row suggests.
- **Taking a delete away by writing `["answered"]` over its key.** Two writes of one key
  made at once keep one of them: a cancel made at the same time as the same client's new
  delete could drop that delete. A removal deletes only the item it saw.
- **The hash alone as what a delete names**, as P1-02h's `gone`. It leaves Known limit
  21's third case: a change back to the deleted bytes, made by a device that had not seen
  the delete, ends live or deleted as the resurrection was written first or not.
- **A write id in `blob`**, a unique id per change with `seen` listing ids, so that a
  delete names a write and not bytes. It is exact, but it changes the `blob` register and
  every reader of `seen`. Hash and `seen` together name the same write unless the same
  run of nine hashes comes back after the delete, which takes a user writing two versions
  back and forth at least four times against a delete made at the same time; the delete
  then applies to bytes it named. Two writes of the same bytes over one version make one
  version too, since `seen` drops the repeat (the advisor's N6): the delete applies to the
  bytes it named.
- **"Settled" as the hashes after `gone` agreeing with the delete's `seen` as far as both
  go**, the first version of this design. A `blob` older than the version named agrees
  trivially, since its `seen` ends at `gone`: a device that has the change and gets a
  delete of a later change back to the old bytes before that change back took the delete
  away (the advisor's B1). P1-02h's "`gone` in `seen`" had the same hole.
- **Every delete takes away all the deletes it saw**, as a restore does. In E34d a delete
  that waits for the change it saw would be taken away by a delete made on bytes it had
  not named, and the entry would come back when that change arrives and wins.
- **A trash wins over a delete for good made at once**, which errs toward keeping. The
  user who deleted for good would find the entry in the trash of every device.
- **Keeping notes on the one register.** Two ways to store a delete, and the note side
  keeps the fault of point 8.

## Changes made by P1-02s

P1-02s ([#246](https://github.com/radumarias/robsidian/issues/246)) fixes Known limit 22:
step 3 of [Matching](#matching) made one note of two notes from one template text when one
of them was renamed or moved before attaching, a folder above it was after it was made, a
repair moved it, or an earlier joiner added it after a rename. P1-02i read the first path
from the registers, and a rename leaves it unknown there. Now each note entry keeps its
first path in a key of its own, written once, and step 3 reads it. Proposed before the
code and revised after the [advisor's review](#advisor-review-p1-02s); the
[implementation plan](document-model-impl-plan.md#first-paths-in-the-vault-document-p1-02s)
says where each point goes.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | A note entry held no path; the [first path](#words-used-here) was read from `name` and `parent` at `base` 0, the folders above, and the view | A note entry with a non-null `genesis` has a key `first`: the path it was created at, as one string (`"Projects/Ideas.md"`), written in the `MapPrelim` that inserts the entry and never written again. It is not a register: no `rev`, `base` or `by`, and no device replaces or removes it | A rename, a move, a folder rename above the note or a repair changes `name`, `parent` or a folder's registers. None of them touches `first`, so the first path stays known for the note's whole life |
| 2 | - | Every flow that inserts such an entry writes `first`: `create_note` and `write_file` (the path given), a note copy made by an outside change, the scan's import (the file's path), a note made at an old entry's place (E22 b: the path of the file it takes, which a hidden entry still has), a join's note copy (the copy's path), and step 5 of a join (point 4). Entries without a genesis (attachments, notes held as bytes, notes whose first text is empty) and folders get none | Step 3 reads only notes with a non-null genesis. A path kept on other entries would be read by nothing, and would only keep more names (point 7) |
| 3 | Step 3 kept a pair apart when both first paths were known from the registers and differed by key | A note's first path is its `first` when it has one; otherwise it is read from the registers as P1-02i does. The pair is kept apart when both are known and differ by key, as before. Two notes from one template created at two paths are now kept apart whatever was renamed or moved since, on either side. A note and its own renamed copy have one `first`, and are matched (E32, E32a, E32c). So are two notes from one template created at one path and renamed apart (each made as `Untitled.md`): they have one first path, and stay one note, Known limit 29 | The first path is the fact step 3 needs; the registers only show it while nothing moved. Notes created at one path from one text are what the twin merge joins too |
| 4 | Step 5 added a note whose first path the joiner did not know with `base` 1 on the register the joiner changed, so that a later joiner would not take its path for its first path | Step 5 writes `first` on every entry it adds for a note with a genesis, whatever its form here: the joiner's own `first`, or the first path read from its registers for an entry a format-3 core made. A later joiner reads that. The `base` 1 on `name` or `parent` stays where the joiner really renamed or moved the note. The third case (neither register changed, but a folder above, a repair or the view moved the note) gets no `base` 1 when `first` is written. When no first path is known at all (an entry a format-3 core made, renamed since), the entry gets no `first` and the marks of P1-02i | A later joiner now reads the first path from `first`. A `base` 1 on a register the joiner did write keeps `base` true: step 3's register rule (E32, E32a) and the twin merge's untouched test read it. The third case marked a register nobody wrote, only to hide the first path. Without it, a later joiner's move of that note is written onto the shared `parent` (E32), as a move and a folder rename made at once both stick in sync (E8, E9). An entry step 5 adds at `base` 0 can now be merged as a twin with another joiner's entry at the same path, which agrees with step 2 |
| 5 | `meta.format` 3 | `meta.format` 4. A format-4 core reads a format-3 entry, which has no `first`, by the registers (P1-02i's rule), in place, with no migration and no backfill. A format-3 core opens a format-4 vault read-only (rule 5). A `first` that does not decode, or is not a valid vault path, reads as unknown and the entry still decodes: step 3 errs toward matching, as P1-02i did and as an undecodable `del:` value is read | Only tests and vaults on one device hold format 3: sync is not built. A backfill could be written twice with two values by two devices raising one vault, and the registers give the same answer for every entry not moved since |
| 6 | The twin merge's eligibility is `base` 0 on all four registers ([When a clash is merged](#when-a-clash-is-merged)) | Unchanged | Out of this row. Reading `first` there would let two notes created at one path and renamed into one path be merged; that is a change of the merge, not of the join |
| 7 | - | Privacy: `first` lives only in the vault document, inside its AEAD envelope like `name`, and is read only by step 3 on the joiner. It is not in the API (`FileEntry`), any event or warning, the search index, the op log, the disk records, logs, or anything the agent's tools read. Two things change inside the envelope. An insert carried a note's name and a folder id; it now also carries the folder path, so the ciphertext of an insert grows with the depth and names of the folders above the note. And step 5 uploads the first path of each note a joiner adds, also a title the joiner renamed away before it ever attached | No plaintext title leaves a device. Servers see only ciphertext, whose length now says a little more about the path at creation. Requirements on S-01, P4-01 and P4-02 cover who can read `first` and when it goes |

What `first` keeps that the vault document did not before: the name a note was created
under, and the names of the folders above it then, after the user renamed them. The old
`name` value is deleted and garbage collected in the current state, though the update that
wrote it stays in the log until compaction. `first` keeps it in the current state too, on
every device of the vault, until P4-02's purge drops the entry. That is inside the
end-to-end boundary, and so allowed by the fixed rule, but it is a title the user may have
renamed to hide it. S-01 must treat `first` as it treats `name` when a vault document
reaches another person, P4-01's threat model names it as the one field that keeps a title
after the user removed it from view, and P4-02's purge is what removes it
([Requirements on other rows](#requirements-on-other-rows)).

What it gives up: a note whose two copies were created at two paths, though they are one
note, shows twice. Beyond the cases P1-02i already gave up, this is a rename made in the
app and carried by another tool to the other device before its import, when one of the two
moves again before the join (Known limit 28). P1-02i matched it. No text is lost.

The vault document grows by about 52 bytes a note at the root and 69 one folder deep
(measured: 2.27 MB, 2.79 MB and 2.96 MB at 10,000 notes, [Shape](#shape)).

**Crash windows.** None is added. `first` is written in the transaction that inserts its
entry, and nothing writes it later. A join that crashes before its commit plans again from
the same state, and step 5's `first` is part of the plan's one vault update.

Considered and not used:

- **A hash of the first path's key** (SHA-256 of `VaultPath::key()`), so that a title
  renamed away is not kept as text. Step 3 only compares by key, and 32 bytes is no
  bigger than most paths. But the only readers are the vault's members, who read every
  current name and text and can confirm a guess of a hashed title. It would also freeze
  the key function for good: a later change of NFC or case folding would make two equal
  first paths differ. And it rules out the later refinement P1-02i left open (keeping
  notes apart only when their file names differ by key). The cost of the plain path, a
  title renamed away kept until the purge, is written down instead.
- **The first path as a `name` and a `parent` folder id.** It would follow a folder rename
  above the note, which `first` must not, and folder ids differ between a joiner and the
  shared vault.
- **A `first` on every entry**, attachments and folders included. Nothing reads it, and
  every entry would keep its first name for good. Matching attachments or folders by
  first path is a change of steps 2 and 4 (Known limit 23, row P1-02o), which can add the
  key with its own format.
- **Backfilling `first` on format-3 entries when the format is raised.** See point 5.
- **Dropping step 5's `base` 1 entirely**, now that step 3 does not need it. A register the
  joiner did write would read `base` 0: a later joiner's rename of the same note would
  then be written over the first joiner's (E32's rule reads only `base`), and the entry
  would count as untouched for the twin merge although it was renamed.
- **Pairing by genesis and `first` together**, so that step 3 also matches notes whose
  first text another note has too, each with its own first path. It widens step 3 beyond
  the row, and Known limit 23 names those notes.
- **Also matching when one note's first path is the other's current path**, which covers
  one of the two symmetric halves of Known limit 28. It makes step 3 harder to state and
  to model in the random joins, and is not what the row asks; Known limit 28 names it for
  a later row.
- **The joiner's first paths in private state**, as P1-02i considered: they cover only the
  joiner's side, and a later joiner needs the first joiner's.

## Changes made by P1-02q

P1-02q ([#244](https://github.com/radumarias/robsidian/issues/244)) fixes Known limit 26.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | After a write, the disk record kept the envelope the bytes were encoded with: that of the file before the write | The record keeps the envelope the written bytes decode with, on both write paths, and also when the bytes are the file's already ([Writing the file](#writing-the-file), steps 1 and 5) | The exceptions name breaks by index. A line added or removed above an exception moves it, and the old envelope then names the wrong break. Step 6 of [Merging a change](#merging-a-change) checks that the base, encoded with the record's envelope, has the record's hash. With the old envelope it did not, and a conflicting outside change became a conflict copy |

The envelope used to encode the bytes is unchanged: it is still read from the file as it
is at each write. Only the record changes. Recovery of a write cut off by a crash already
read the envelope from the bytes. The layout of private state is unchanged.

`known_limit_26_record_keeps_envelope_of_bytes_written` runs on both backends. A note
with mixed line endings gets a line added above its exception, then removed, each written
and followed by an in-app edit and a conflicting outside change. Each time it checks the
scratch merge and no conflict copy, and after every write that the record's envelope is
the one the file's bytes decode with. Before the fix it made a conflict copy.

## Changes made by P1-02r

P1-02r ([#245](https://github.com/radumarias/robsidian/issues/245)) fixes Known limit 27:
a twin group's member whose record is suspended (its file became bytes that are not UTF-8)
lost those bytes when it left the view on a device where the keeper had its own file.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | A member whose text is in the keeper, and whose file cannot stand for the keeper, had its file removed, a suspended one included | A suspended member's file becomes a conflict copy beside the keeper, a note held as bytes, with a `conflictCopy` warning, as E22a's copy is made. A file whose copy cannot be written stays where it is | The member's text is in the keeper, but those bytes are in no document and on no other device |

The check sits where the member's file would be removed: after it was confirmed, and after
it could not stand for the keeper or give its record to it. So it also covers a member that
cannot stand in because another member holds the keeper's path, or because the keeper is
trashed or deleted and has no file here (Known limit 13). The copy is placed as E34c's copy
of an attachment member: beside the keeper, whatever the keeper's state.

What does not change: a member whose file can stand for the keeper still does, a suspended
one included; its record then becomes the keeper's, and the bytes stay in that file (E5a).
Random runs make no file that is not UTF-8, so they do not reach this path. Two tests do:
`a_suspended_members_bytes_are_kept_when_its_keeper_has_a_file_here` (the row's case) and
`a_suspended_members_bytes_are_kept_when_its_keeper_is_trashed` (Known limit 13's case).

Considered and not used: **the copy beside the member's own entry.** The member shows
nowhere, and its `name` may be a rename the group dropped (Known limit 10). The keeper's
path is where the user sees the note.

## Changes made by P1-02p

P1-02p ([#243](https://github.com/radumarias/robsidian/issues/243)) fixes Known limit 24:
an absent `name` or `parent` left its entry out of the snapshot while its file stayed
([Absent registers](#absent-registers)). Proposed before the code and revised after the
advisor's review ([Advisor review (P1-02p)](#advisor-review-p1-02p)); the
[implementation plan](document-model-impl-plan.md#absent-names-and-parents-p1-02p) says
where each point goes.

The row's case is the shrunk run of strict run 19564 with its delete made a rename to
`b.md` (checked on `main`: "doubled: J1v in a.md and b.md on d0"). d1 creates `a.md`,
sends it to d0 and renames it `b.md`. d0 edits it, then gets from d2 an update made
against a state vector ahead of its own: it deletes the item that held the note's `name`,
and the item of the rename never comes. The entry left d0's snapshot, and `a.md` was free
in d0's view while the note's file was still there. d0 created a note at `a.md`, whose
file waited for the old one to go, and a `write_file` of the file's bytes went into the
new note. When the rename arrived, the old note moved to `b.md` with its text, which was
now in the new note too. With d0 restarted before the create, it fails the same way
(checked).

Two routes make a key absent. An update made against a state vector ahead of the
receiver's holds none of the structs it lacks but the sender's whole delete set, as in the
case. And an update can arrive before an earlier one of the same client: `yrs` 0.28
integrates its structs at once, with a skip for the hole, when the items they depend on
are here, and holds a struct back only when one is missing. A second rename of a note
that arrives before the first waits for the first's item, while its delete set deletes
the name this device holds.

The row asked which fact of the device the absent value is read from: the last snapshot,
or the path of the entry's file. It is the last snapshot, kept in private state.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | An absent `name` or `parent` left the entry out of the snapshot; a folder's took every entry under it out of the view too | It reads as the register this device read last, its **remembered** register: taken from the previous snapshot when the key goes absent, and from private state after a restart | The device reads the vault as it was before the delete set came, as P1-02k reads an absent `state`. The entry keeps its path, and the device's files and view agree: a create at that path is refused, and a `write_file` there goes to the entry |
| 2 | - | A remembered register reads as touched: its `base` is at least 1. Its value, `rev`, `by` and `rw` are the ones read | A write replaced it, so in the whole document the entry's register has `base` 1 or more. A twin merge decided on the old name would write a mark for good, where devices that hold the write see no clash; read as touched, the clash renames one of the two instead. `base` has one other reader, the join, which reads the shared vault document with nothing remembered. No write copies a register from the snapshot: a rename or a repair builds a new one, with the remembered `rev` as its `base` |
| 3 | - | The remembered registers are kept in private state, in one `dm_meta` row, stored in the transaction that stores the vault update that changed them, and loaded at open with the vault document, in one read. Of several vault commits in one transaction, the last that changed them wins. A key that holds a value again drops its register. A join, which replaces the vault document, drops them all. An entry of the row that does not decode is skipped, with one `corrupt` warning, and open writes the row again without it, so the next open does not warn | The previous snapshot alone is lost on a restart, and the entry would leave the view while its file stays, as before. Stored with the update, the document and the registers agree after any crash |
| 4 | `delete_file`, `restore_file` and `settle` decoded the whole entry from the document, and an absent `name` gave them no deletes | They read the deletes and the `blob` alone | A remembered entry shows, so the user can delete or restore it. Otherwise a restore did nothing, and a delete kept the deletes it covers |
| 5 | An entry with an absent register was left out, listed with the entries that do not decode (`Snapshot.bad`) | Left out still when nothing is remembered for it, and not listed in `Snapshot.bad`. It reads as an entry that has not arrived | It never showed here: its create came with the delete set or after it, or a join has just replaced the document. So no file of this device is at its path, which the random runs check on every read. An entry moved under such a folder by a write that arrives first shows nowhere until the write arrives, as under any folder that has not arrived |

What does not change: the view, the repairs and the clash rules read the snapshot as
before. A repair or a user's write of a remembered key is written as any write is, and it
races the write that replaced the key, as it would on any device that had not seen that
write. An absent `state`, `del:` key or `blob` is read as P1-02k, P1-02l and E34d read it.

What it gives up: while it remembers a `name`, the device sees the entry at its old path.
A note created at that path on another device after the rename can arrive here first. The
two then clash here, and this device's repair renames one of them `Name 1.md`, a repair
the devices that hold the rename would not write. It is a register write like any other;
when it renames the remembered entry, it races the user's rename and one of the two
stands. No text is lost or doubled. On a remembered folder `name` the clash is written as
a folder merge, which is not undone, where a note's clash is a rename. That too is what a
device does that has not seen the rename.

**A join** builds the new vault document from the shared one with nothing remembered,
and `ReplaceDoc` removes the row in the same transaction. It reads the provisional vault's
snapshot as it is. A provisional vault gets no partial updates in practice; one that did
joins a remembered entry at the path it shows, as touched, which it is. The join reads a
remembered register as the joiner's rename or move (`base` 1), so step 3 of
[Matching](#matching) may write its old name or folder onto the shared entry, as it
writes a rename's. The shared vault
document given to the join must be whole, with no struct held back: an entry whose `name`
is absent there is left out of the plan, and a local file with its first text is then not
matched to it (P4-08's row says so).

**Crash windows.** The remembered registers and the update that changed them are one
transaction. A failed commit loads both again from private state, in one read, as it
loads the vault document; a test fails the commit of the delete set, and then of the
write that replaced the key, with no restart. A vault stored by a core before P1-02p could
hold an absent `name` with nothing remembered; none does, since sync is not built.

Considered and not used:

- **The path of the entry's file**, the row's other source. It survives a restart with no
  new record. But it gives a name and a folder path only: no `rev` for the clash order and
  no `base`, and a `parent` must be found again from the folder records by path. An entry
  with no file at a path here would still leave the view: one in the trash, which then
  cannot be restored until the write arrives; a note whose document has not arrived,
  which leaves and comes back with events each way; and a twin keeper whose member's file
  stands for it, whose group then falls apart and shows the member on its own.
- **The previous snapshot in memory only**, as P1-02k first put it. A restart loses it,
  and the entry leaves the view while its file stays: the row's replay with d0 restarted
  before the create doubles the text, as on `main`.
- **Holding back a received update's delete set** until the write that replaced the key
  arrives, so that no key is ever absent. `yrs` gives no way to name the item a map key
  holds, and the core stores a received update as received.
- **A remembered register read as it was, `base` 0 included.** A twin merge could then be
  decided on a name this device knows was replaced. The mark's debug assertion reads the
  document, where the key is absent.
- **Not writing repairs to a remembered key** until the write arrives. It spares the
  user's rename a race with a repair, but the view would show a fix that no device writes,
  and the race is the one any device runs that had not seen the rename.
- **`skip_gc` on the vault document**, so that the deleted value stays in it: every old
  name would stay in the document for good, and `yrs` reads no deleted value through its
  API.
- **A table of its own** for the remembered registers. It takes a schema migration for a
  map that is empty except between a delete set and its write. One `dm_meta` row, as
  `attached` is, needs none.

## Changes made by P1-02o

P1-02o ([#242](https://github.com/radumarias/robsidian/issues/242)) fixes Known limit
23: step 4 of [Matching](#matching) matched folders by path only, so a folder renamed or
moved on one side before attaching was split in two. Proposed before the code and
revised after the advisor's review ([Advisor review (P1-02o)](#advisor-review-p1-02o));
the
[implementation plan](document-model-impl-plan.md#join-matching-folders-renamed-before-a-join-p1-02o)
says where each point goes.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | Step 4 matched folders by path, and created the rest | After the path, it pairs the folders unmatched on both sides through the notes step 3 matched. A note whose two first paths are known and whose `parent` is `base` 0 on both sides votes for the two folders it is in, and for the folders above them as the walk up allows. A local and a shared folder are paired when every vote of each names the other. A local folder in a pair is then matched by name to a child of the paired folder. The rest are created | A note step 3 matched is one note created at one path. Not moved since, it is in the folder it was created in on each side, and both folders were at one path then: they are one folder, whatever renamed or moved them after (E32c, E32e) |
| 2 | Step 2 matched files by their path, once | Step 2 runs again after step 4, by name, in each folder paired through notes or below one | So attachments, notes with an empty first text, notes held as bytes and notes whose first text another note has too follow their folder, and show once (E32e) |
| 3 | - | A folder paired through notes has its `name` and `parent` read as step 3 reads a note's: the joiner's value is written onto the shared folder as a user rename where only the joiner changed it; otherwise the shared value stays, and the joiner's folder moves | A rename only the joiner made stands, as E32 keeps a note's; one only the creator made stands, as E32a does. Before, the joiner's rename was undone for the notes step 3 matched and kept for the rest |
| 4 | Step 4 added a joiner's folder with `base` 0 on both registers | `base` 1 on a register the joiner wrote: its `name` when it renamed the folder, its `parent` when it moved it | So that `base` stays true for a later joiner's step 4, as step 5 keeps it for notes. This changes what a join writes when the joiner renamed or moved a folder the shared vault lacks; no other join plans differently. `first_path` reads folder `base` too: a format-3 note under such a folder already has `base` 1 on its own `parent`, so nothing changes for it |
| 5 | Step 6 matched a note the joiner deleted by the path it had | By its name in the paired shared folder when its `parent` names a folder paired through notes or below one | E33 holds in a folder renamed on one side |
| 6 | The join's events diffed the views by folder id | The joiner's folder keeps its place in the last events' view under the shared id, for every folder pair | A client hears a folder paired through notes as `FolderRenamed`, not as a delete and a create. So does a folder paired by key (`projects` and `Projects`), in a join that pairs nothing through notes: before, it was a create and a delete. A folder paired by its exact path has no event, as before |
| 7 | Known limit 23 | Fixed. Known limit 30 names what remains: a folder no matched note speaks for, votes that disagree, a folder the other side made at its path, a folder above where the walk stops, a folder renamed outside the app, and one rare wrong pair above a renamed shared folder | What the rule cannot decide |

The vault document is unchanged: no key, no field, and `meta.format` stays 4. A pair
made through notes is not written down; it only decides where the joiner's entries go.
Nothing changes in the API, persistence or the op log: the join's rows already re-key
the joiner's folder records for every pair in the plan. A join in which no folder was
renamed or moved on one side plans exactly as before (a test pins its plan), except for
point 4.

Considered and not used:

- **A `first` key on folders**, the path each folder was created at, with `meta.format`
  5. It would pair a folder of attachments alone too, the first case of Known limit 30.
  But every flow that makes a folder would have to write it (`create_folder`,
  `create_note`, a move into a new folder, the scan, an outside change, the join). A
  format-4 folder has none and would be read by its registers, which a rename leaves
  unknown. And it would keep folder names the user renamed away on every device, as
  `first` keeps note titles (P1-02s, point 7). The notes already say where their folders
  were created, for every folder that holds one.
- **Pairing folders by what they hold**, the names and hashes of their entries. Two
  folders made from one set of files, such as `2025` and `2026` from one template, would
  be paired.
- **A majority of votes.** A folder renamed once gets votes that agree. Votes that
  disagree mean that the two sides do not hold one folder, and a majority would move
  entries into a folder they were not made in.
- **Votes from notes moved since they were made**, or from attachments matched by hash.
  A note moved says where it is now, not where its folder was; one image is often in two
  folders.
- **Step 2 again keeping apart two notes that step 3 kept apart.** A joiner's note and a
  shared note of one name in a paired folder, from one template but created at two paths,
  would meet at one path anyway: the joiner's entry, added at `base` 0, and the shared
  one are merged as twins there. Step 2 matches them at once, as it does at any path.
- **The `rev` bound on the shared side.** Several devices wrote the shared vault, and a
  `rev` is a Lamport counter, so a move at a lower `rev` than a note's may come after the
  note was made. It would carry a vote past a folder moved after the note. It costs the
  case of a shared folder moved before a note was made in it, which is then split above.
- **Dropping the walk up**, so that a note votes only for the folder it is in. The checks
  of the walk are cheap, and the property test of step 4 covers them. It would lose a
  renamed folder whose notes are all in subfolders, such as `Projects/2025/N.md` with
  `Projects` renamed.
- **Writing the pair down**, as a mark on the joiner's folder. Nothing reads it after the
  join: a later joiner pairs its folders through the shared notes, which keep their
  `first` and their `parent`.

## Changes made by P1-02f

P1-02f ([#205](https://github.com/radumarias/robsidian/issues/205)) makes the view
incremental. The [implementation plan](document-model-impl-plan.md#incremental-vault-view-p1-02f)
says which inputs change which parts, and what each change invalidates.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | Every vault-document change decoded the whole snapshot and computed the whole view | Only the entries a transaction touched are decoded again, and only the parts of the view they reach are computed again. A full computation remains when the folder level needs a repair or a merge's group keeper is not its clash keeper | `create_note` cost grew with the vault: 40 ms at 5,000 notes, and a first sync (P4-14) applies every note's creation |
| 2 | Every trashed note's document was read after every change, to know whether it was edited past its delete | Only a note whose entry, document, group or `rw` ranges changed is read again | The same answer, kept |
| 3 | The steps after the view (events, warnings, files following the view, conflict copies, the index's pending files) looked at the whole view | They look at the ids the change may have changed, and at the ids still not at their target | The same lists, in the same order |

The view itself, its repairs, the vault document and the API do not change.

## Changes made by P1-08c

P1-08c ([#204](https://github.com/radumarias/robsidian/issues/204)) builds the journal and
L3 ([Links and renames](#links-and-renames-p1-08a)) on the `rw` ranges P1-08a writes, with
the two twin cases of E5a: Known limit 10's dropped rename has its links mended, and Known
limit 12 is fixed. The row has no advisor step. The decisions the note did not make are
below, with what was considered.

| # | Was | Now | Why |
|---|---|---|---|
| 1 | A journal with the path the rename produced and the ids of each span | One `dm_journal` row per rename or move with rewrites (state schema version 3), keyed `file:<id>:<rev>` or `folder:<id>:<rev>`. It holds the registers the rename wrote, as written, and for each span: its note, the ids of its characters (client, clock range), the file the link names, the path it named, and the link's path as written with the span's place in it. It also holds the rewrites a repair's register listed when the rename replaced it (the guard, point 9). Written in the rename's transaction, loaded at open, dropped when no span stands and it keeps no repair's rewrites, cleared by a join | L3 compares registers (point 2). Rewriting from the link as written (point 5) needs the link and the path |
| 2 | L3 runs when the path the view gives the entry differs from the journal's | When a register the rename wrote no longer holds its write, or its file is a member of a group whose keeper is another entry | Two concurrent renames to one name leave the path as it was, with `[[BarBar]]` in the link. A path also changes when a folder above is renamed, with nothing of this rename's to mend |
| 3 | "Renamed later by a user who saw its rename: nothing" | A link as the rename wrote it is changed only when the rename is lost: a user's write with a `base` lower than its `rev`, or Known limit 10. A link with other rewrites in it is mended whatever displaced the rename, but only by deleting the rename's own characters or by a fill that leaves the link naming the file | Concurrent writes often have one `rev`, so a later write of the winner, which never saw the loser, has a `base` equal to the loser's `rev`. Nothing in the registers tells it from a write that saw the loser. Two names in one link always mean concurrent rewrites |
| 4 | In E37, "if the span also holds the winner's segment, it deletes its own characters" | It replaces its own characters with what makes the link name the file with the winner's: nothing first, then each way the link's form writes the file's path whose other characters fit. If none does, it deletes them. The wait is per document, and L3 looks again at each change while it waits | The same result in E37. It also covers a link where the two rewrites are not one segment, such as a rename and a concurrent move |
| 5 | In E38, "replaces its own characters with the repaired segment" | A repair carries the `rw` of the register it replaces. A rename whose range for a note a register that replaced it lists (a repair, or a rename that inherited it, point 9b) rewrites its own characters there from the link as it wrote it: the relinker runs on the vault as the rename left it, with the file moved to its path now. The edit must lie inside its own characters | Without it, a device cannot tell a repair of its own write from a repair of a concurrent winner's. The carried `rw` also keeps E7a for a repaired register. No format change |
| 6 | Known limit 12 | Fixed. Spans of one rename from two notes in one link (the notes now one written group) keep one: the keeper's own document's, else the smallest note's | Both twins' rewrites are this device's, so it knows them both |
| 7 | Known limit 10 dropped the rename and its links' meaning | The rename is still dropped. Its spans are read as lost, and take the group's name | As after a repair: no other device rewrote those links |
| 8 | - | **Carry-forward** in L1 (rule 1 above) | Found by the random runs: the winner renames again before the loser's mend arrives, and its new rename cannot read the link that holds both names; or the loser renames while it waits. Without it, the link keeps two names |
| 9 | - | **Guard** in L1 (rule 1 above) | Found by the random runs: after a clash repair moved one file, a rename of the clash's keeper on the other device read the repaired file's link as its own and rewrote it, before the mend arrived. The same with this device's own displaced spans. A guard from every register's `rw` broke P1-08a's property test: a rename also rewrites links to other files that its new name would take, and those are listed in its `rw` too. Guarding only the repair's register still left links of two names in the random runs: a rename of the repaired file replaced that register before the mend arrived. That rename's journal entry now keeps the repair's rewrites |
| 9a | - | **Wait** in L1: a rename that would edit a note in which a register lists a rewrite not arrived here is refused as `busy` | Found by the random runs: a device that had the registers but not the note updates read another rename's old characters as a link to the file it moved. P1-08a already refused a rename while a live note's document had not arrived; this refuses it while a rewrite the registers list has not. The window is short once P4-08 uploads a commit's vault update with its note updates |
| 9b | - | **Inherit** in L1, and a new rename drops this device's older entries for its entry | So that a range waiting for its rename's mend stays listed (the guard and the wait read it) after another rename replaces the register, and the rename that wrote it sees that the later rename could not rewrite it (rule "a register lists its own range"). It also keeps E7a for those characters (link-resolution.md, "Not done here"). Without link updates nothing is inherited: the user chose not to have links follow |
| 10 | - | L3's edits have origin `sync`, like a repair's. They skip a note not visible, not here or suspended, and run when that changes | They are derived, and run on every device that made a rename. A trashed note is not edited, as L1 does not |
| 11 | - | What each entry was last looked at with is kept in memory only: a restart looks at every entry once | A stored context would need a write after each look. The look is cheap for a rename that holds |

The vault document is unchanged: no key, no field, and `meta.format` stays 4. The state
schema becomes version 3, which adds the `dm_journal` table.

Considered and not used:

- **One `dm_meta` row for the whole journal**: every rename and every mend would rewrite
  it whole. A row per entry is written alone.
- **A row per span**: an entry's spans change together, one document at a time, and its
  key would need the span's ids.
- **Recording in the entry the write it lost to**, so that a lost rename stays lost after
  a later write: a change of the journal for the case of Known limit 4 that only a rename
  without link updates reaches.
- **Reading the order of two register writes from the Yjs map items** (which item a write
  replaced): `yrs` keeps an item's origin private.
- **Looking again whenever a note's text changes**: a leftover span would have the note's
  document read again at each edit. The wait covers the rewrites the registers list.

Tests (`vault::tests::mend`): `e37_concurrent_renames_that_both_rewrote_one_link`,
`e38_a_clash_repair_moves_a_renamed_note`,
`a_rename_of_a_repaired_note_keeps_the_repairs_rewrite_guarded`,
`e05a_a_dropped_renames_links_take_the_keepers_name`,
`a_link_rewritten_in_two_twins_before_their_mark_holds_one_name`,
`a_second_rename_carries_the_first_ones_rewrite_forward`,
`a_rename_while_waiting_carries_the_lost_rewrite_forward`,
`the_journal_survives_a_restart`, and
`random_concurrent_renames_leave_no_link_with_two_names` (two devices rename three linked
notes to new names, or to names the other device used that this one has not seen, so
renames meet and clash, and exchange at random, whole or the vault documents alone; 200
runs by default, `ROBSIDIAN_MEND_RUNS` and `ROBSIDIAN_MEND_START` set the runs; runs 0 to
29,999 pass).

## Advisor review

The advisor reviewed the first version of this note. Each point, and what was done.

| # | Point | What was done |
|---|---|---|
| 1 | R0 doubles text when both devices diffed the same outside change before attaching. Test R1 before R0, keep R0 only for a local document at its genesis, and otherwise merge texts three-way on the first text, dropping hunks identical on both sides; keep the first text recoverable | Done, with one change of method. R0 now needs the local document at its genesis, and R1 comes before any text merge (E28a). The three-way merge is [the merge by hunks](#merging-two-texts-by-hunks): it diffs the shared text against the local one and attributes each hunk with the two diffs from the base. Identical changes are then common text and never form a hunk; matching identical hunks of the two base diffs instead would fail whenever the two diffs align one change differently, and E28b is such a case (`\nTuesday` against `!\nTuesday`). The old R2 and the advisor's R2b are the same merge with another known base, so they are one rule. The first text is stored (from the first change past the genesis, while provisional), not kept by `skip_gc: true`, which would keep every deleted character of a provisional vault. E28 still gives `Hello brave world!\n` (checked) |
| 2 | Doubling after attach when another tool also syncs the folder. Do not content-address disk edits; fetch pending updates and re-run step 3; name the offline case; tell P1-02c | Done: step 4 of [Merging a change](#merging-a-change), E26a (a), the known limit in E26a (d), and P1-02c's row. Content-addressing is not used, for the reason given. In addition, step 6 tries the merge by hunks before the scratch merge, because the fetched updates often hold the file's change and more (E26a b) or the file holds it and more (E26a c); the scratch merge doubles both (checked) |
| 3 | Steps 4 and 5 of the merge are not crash-atomic | Done: step 7 commits the update, the base and the disk record in one transaction, and sessions and the outbox see the update only after it; decision 16 extends the rule to join edits and link rewrites. E19a shows the doubled `WWorld!!` |
| 4 | Reconcile writing the file with storage.md's op log, and fix its "Anything else" row | Done: [Writing the file](#writing-the-file) is the op log's three steps with the candidate; the recovery table keeps both candidates and picks the nearer text. A tie goes to the candidate, because the window after the write is the longer one. E25 has four cases, and storage.md's change is listed |
| 5 | "Base" meant both the merge base and the compaction base | Done: the stored document is its merge base plus its tail, and there is no other compaction base. A long tail is merged with `merge_updates_v1` and the base left alone |
| 6 | `gone` is undefined when the deleter does not hold the document; L1 must skip trashed notes; say whether automatic edits resurrect | Done: `gone` only from the full document, else download first or `syncPending` (E6a); L1 skips trashed and deleted notes; link rewrites listed in `rw` do not resurrect (E7a), while twin-merge application and join edits do, since they carry user text, and so do L3 fixes, which are rare. Delete-only edits do not resurrect; that is named as a limit |
| 7 | Join step 3 undoes the creator's rename | Done, per register (E32, E32a) |
| 8 | State when a shared genesis id is safe; close the E22 hole; apply the genesis only to an empty document at creation; bump the domain on any change; golden vector and a `yjs` 53-bit check in P1-02b | Done in [Genesis](#genesis). E22 is now a trash plus a create. The golden vector is in the note, and the `yjs` checks were run here with 13.6.33; P1-02b keeps them as tests |
| 9 | Tag each example with its row; change P1-02b's "Done when"; specify the join as a pure function; give E5 and E20 concrete ids | Done. The plan row now reads "A unit test for each case the note assigns to P1-02b passes". `plan_join` is in [Join as a function](#join-as-a-function) |
| 10 | The plan row's genesis wording | Done in `docs/plan/tasks-v1.md`, with the advisor's text |
| 11 | Display while a clash is unrepaired | Done in [The view](#the-view) and E5: the keeper is materialised, the loser is not written, and no timeout renames it. One addition: a device whose own file for the loser is already at the path leaves it there until the merge, because it may not yet hold the keeper's document and must not remove the user's file |
| 12 | Each register carries its own metadata, as one `Any` | Done for `name`, `parent` and `state`, and for attachments as `blob` (checked: rename and move keep their own metadata; `try_update` with an equal array writes nothing) |
| 13 | Repair determinism | Done: free names by key on every device, cycles followed through `into`, the `into`-loop rule for files, the termination argument, and the register winner read rather than predicted |
| 14 | Links: rewrite only the changed segment; trigger L3 on a changed path; L1 needs every note document | Done; the segment is replaced whole, and P4-02's row requires every live note's document on every attached device |
| 15 | Add R2b; make R3's copy durable, re-check the hash, skip an identical copy | Done: R2b is R2 with the joiner's text as base (E30a); the plan's application order does the rest (E31) |
| 16 | Client ids: fresh per load, never stored, only writers, scratch ids, the vault document | Done in [Client ids](#client-ids); open question 1 no longer proposes storing an id |
| 17 | Undo: `CORE` must be a unique object outside `trackedOrigins`; P1-05a drops `history()` | Done, and checked with `yjs` 13.6.33 |
| 18 | Open questions 2, 3, 4, 8, 9, 11, 12 | Done as the advisor proposed; they are listed under "Answered by the review" |
| 19 | P1-02c marker oracle; one `conflictCopy` warning per join; the attachment `hbase` test | Done; `hbase` became the `seen` list (E34) |
| 20 | Genesis ids in phase 8; jitter before repairs | Done: S-01's row, and the delay and re-check in [The view](#the-view) |

Nothing was rejected. Open question 13 of the first version (P1-02a's dependency on P0-07)
is removed from the note; the owner handles it.

## Advisor review (P1-02e)

The advisor reviewed the twin-groups design before the code. Its verdict: the design
converges, no ordering doubles text or loses it for good, and two devices with the same
vault document cannot pick different groups or keepers. Each point, and what was done.

| # | Point | What was done |
|---|---|---|
| 1 | Groups and keepers are deterministic | Kept |
| 2 | `born` equals the creation `rev`; write the invariant down and assert it | Rule 6 states it; `VaultDoc::repair` asserts it in debug builds |
| 3 | Text never leaves a group | Kept |
| 4 | Write a mark only when its key is absent | Rule 6; `VaultDoc::repair` inserts when absent |
| 5 | A keeper's edits past `gone` must leave out every member's `rw` ranges | The deletion table, the concurrent-writes table, `compute_view`, and a test |
| 6 | A member's edits must bring a trashed keeper back in the same step | Rule 4; the after-change step computes the view again, and a test on a device at rest |
| 7 | The view's groups can shrink | The paragraph after rule 5, and P1-02f's row |
| 8 | Hold and keep every member's document; never purge an entry in a mark | P4-02's row and [Deletion and tombstones](#deletion-and-tombstones) |
| 9 | State the upload order simply; the transient double is not a failure | P4-02's and P4-12's rows |
| 10 | A mark can arrive before its keeper's entry | Rule 2, and a unit test |
| 11 | A local alias resolves to its entry, then through the group | P1-02d's row and [When a `FileId` is replaced](#when-a-fileid-is-replaced) |
| 12 | A link rewritten in two twins before their mark reads `[[yy]]` | Known limit 12 and P1-08c's row |
| 13 | Change the plan rows that gain work | `docs/plan/tasks-v1.md`: P1-08c (which now needs P1-02e), P1-02f, P1-02d, P4-02 |
| 14 | E5a on B must carry `c.md` to `a.md` with its record and envelope | Rule 5, E5a, and a test with CRLF line endings |
| 19 | A property test of the view; random runs with a third device around a merge; unit tests for 5, 6, 10 and 14 | Done |
| Q1 | An uneven delete | Accepted: Known limit 11, in the advisor's words; copying the delete onto the keeper is under "Considered and not used", and so is a `resurrected` warning for a member |
| Q2 | A dropped rename | Accepted: Known limit 10; the group taking the newest `name` is under "Considered and not used" |
| Q3 | `born` in the marks | Kept |
| Q4 | Format 2 | Kept, with the format-1 entry read as a mark (rule 5); `open` compares with `FORMAT` |

The advisor's second review, of the diff, found nothing that blocks, and two minor points:

| # | Point | What was done |
|---|---|---|
| S1 | A format-1 merge read with both `born` values unknown made the smaller id the keeper, not `into` | The keeper's `born` reads as 0 (`Mark::LEGACY`), so `into` stays the keeper (rule 5), with a unit test for both id orders |
| S2 | A trashed keeper with no file here: the member's file is removed, not moved into `.trash/` | Known limit 13; no code change |

Nothing was rejected.

## Advisor review (P1-02d)

The advisor reviewed P1-02d's plan before the code: sound, and one transaction is the
right call. It found no loss of text or bytes in E27 to E35, and two blocking points.
Each point, and what was done.

| # | Point | What was done |
|---|---|---|
| 1 | Blocking: the effective shared document must use written groups only. Merging a member the view decided and nobody wrote breaks rule 4 of [Twin groups](#twin-groups): a crash, then a rename that dissolves the group, would leave the member's text in the keeper for good, and the joiner would upload it | Changes point 5: the effective document reads the marks. A merge decided and not written is left to the twin merge after the join, which writes the mark with the text, as anywhere else |
| 2 | Blocking: a matched pair with a document on one side and bytes on the other was refused as `busy` forever | Changes point 8: either way round, the local file becomes a copy in its own form |
| 3 | No loss found; pin R2's stored base, R3's move and the scan with a rescan after the join | A test: a rescan and a restart after a mixed join change nothing |
| 4 | The creator's delete before attaching, against the joiner's unchanged copy, brings the note back. Nothing is lost | Known limit 14 |
| 5 | With the editor held read-only by the UI, keystrokes between the flush and the `Reset` are refused: P4-08 must hold it | P4-08's row in [Requirements on other rows](#requirements-on-other-rows) and in the plan |
| 6 | An error after the commit must not leave memory as before the join; a crash after it must not lose the copies' warning; widen the crash test | Memory is built before the commit and swapped in after it, a failed commit loads it again from state, and an error after it is a warning finished by the next change or the next open. The copies are kept until acknowledged and warned at each open (changes point 9). A crash sweep over a join with R0, R2, R3, an attachment copy, E32a's move and E33, on both storage backends, checks that the joiner's own bytes are always in some file |
| 7 | A copy must fire no link rewrite; R3's shared file must keep the user's line endings and BOM; a file that appears at a copied attachment's path before its fetch needs a rule | E31; changes point 2; P4-09's row |
| 8 | Two joiners hitting R3 on one note the same day | A test: identical copies merge as twins, different ones take ` 1`, nothing doubled |
| 9 | More tests | R0 with an open editor and a shared document far past its genesis, aliases after a restart, an unmatched tombstone's file in `.trash/`, and the tests of points 2, 3, 6 and 8 |
| Q1 | One transaction; `dm_join` for the copy list | Changes points 1 and 9 |
| Q2 | Move the file, with the envelope kept at the path | Changes point 2 |
| Q3 | One warning and the join's result, persisted; `CoreError` unchanged | Changes point 9 |
| Q4 | Drop local tombstones; their files stay in `.trash/` | Changes point 7 |
| Q5 | Random joins in this row: 64 in CI, 2,000 as evidence | Done |
| Q6 | Where more than one base applies, they are the same text | True except in one case the test found: each side's text is the other side's first text. No base is known there, and R3 applies (changes point 4) |
| Q7 | Written groups only | Point 1 |
| Q8 | Copy a twin attachment member with other bytes | Changes point 12 |
| Q9 | Refusals agreed, except point 2; P4-08 retries `busy` | P4-08's row |
| Q10 | `FileIdReplaced` before any message keyed by the new id | [When a `FileId` is replaced](#when-a-fileid-is-replaced) |
| - | "Attachment changed and deleted at once: the change wins" is not built, a byte-loss path once devices sync | Known limit 15; its row is opened apart from this one (P1-02h, which fixed it) |

The advisor's second review, of the diff, found nothing that blocks. It agreed on Q6 and
withdrew "always the same text". Two points were recorded:

| # | Point | What was done |
|---|---|---|
| S1 | R3's envelope for the shared note's file is kept in memory only: a crash between the commit and the file's first write leaves it with `\n` and no BOM, while the copy keeps the user's envelope. Nothing is lost | Known limit 16 |
| S2 | Step 3 pairs any two unmatched notes with one unique non-null genesis, even when neither side recorded a rename: two unrelated notes from one template text under different names become one note | Known limit 17; a later row decides (P1-02i, which fixed it) |

Nothing was rejected.

## Advisor review (P1-02h)

The advisor reviewed P1-02h's plan before the code: the design is sound, and E34b and E34c
belong in the row. It found three ways to lose bytes that the plan left open. Each point,
and what was done.

| # | Point | What was done |
|---|---|---|
| B1 | `leave` read the `state` register, not the view: an entry brought back while its folder has not arrived shows nowhere, and its file was removed as for a delete. The same for a member whose keeper is live and hidden | The view lists the entries it brings back (`View.revived`), and `leave` keeps their files, as for a live entry; a member keeps its file while its keeper is live or brought back and shows nowhere ([Changes made by P1-02h](#changes-made-by-p1-02h), point 4). A test where A gets B's move and delete without C's folder |
| B2 | The disk rule held only by pass order: `copies` returns early when the vault cannot write, and `leave` then removed or trashed the file | E34's check is made in `leave`, after `confirm`, where the file would be trashed or removed; a file whose copy cannot be written stays (rule 3, point 3). Tests of E34b in both modes and on both winners, and a crash sweep |
| B3 | A resurrection decided and not written yet was undone by a change back to the bytes the delete named | A change of bytes on an entry whose `state` is not `live` writes `live` with its `blob` (rule 6, point 5). A test: A saves `h0` again before the repair task runs |
| N1 | The verdict is not monotone: a delete can reach a device before the change it saw, and a `live` written then freezes a transient verdict | The gate: a byte entry's resurrection is written only when `gone` is in the `blob`'s `seen`; otherwise the view shows it with nothing written (rule 6, E34d). P4-02's row: no purge may take such an entry for deleted. A three-device test on both winners. The random runs found a second way the verdict changes, two permanent deletes of which only one saw the change: Known limit 21, left to a later row |
| N2 | An in-app delete over an outside change not scanned yet bounced back | `delete` and `delete_folder` merge such a file first (point 6), and a test |
| N3 | Bytes taken back from `.trash/` for an entry brought back were not checked in the same step | The step runs again (point 7), and a test |
| N4 | Rule 6 over-claimed: a stale device's delete removes bytes its user never saw | Reworded to "bytes its replica named"; P4-09's row decides whether a stale device may delete for good or overwrite before it fetches |
| N5 | The row must name the disk half, E34b and E34c; the P4-09 change goes to its issue | `docs/plan/tasks-v1.md`, P1-02h's and P4-09's rows; the issue texts are prepared for the owner |
| N6 | Outside the row: a suspended note's bytes go on a remote permanent delete; a member's file is removed when its keeper is trashed | Known limits 18 and 19; not fixed here |
| Q1 | `gone` is the register's hash | Kept, with N4's wording |
| Q2 | Keep the write, but it is not enough alone | B3 and the gate (N1) |
| Q3 | A copy goes in the folder the `parent` register names, the root when the chain does not resolve | Done (rule 3), with a test where the folder shows again |
| Q4 | E34b and E34c are in the row | Done |
| Q5 | A member's changed bytes become a copy, not a group resurrection | Kept |
| Q6 | E22 (b) racing a change renames the new note | Kept; the test asserts the `collisionRenamed` warning |
| Q7 | The oracle was not strong enough | Every part was done: a version replaced on its own device is excused; a permanent delete's `gone` excuses its version, a trash's only when the bytes are in that device's `.trash/`; `seen` counts only for the version's entry, its keeper and its copy; no version written once may be the `blob` of two visible entries, and a copy must hold bytes its device wrote; two devices sometimes create the same bytes at one path, so twins form; a run of 10,000 asserts that the resurrection (written and not), the copy of a deleted entry and a member's copy happened; the oracle failed 80 of 3,000 runs on the code before the fix, and shrunk cases of E34a in both modes, through a folder delete and an outside delete, of E34b and of N2 are replayed. A delete excuses a version only when its device saw the delete after the write, and a change back to a version does not count as replacing it. B1 and B3 have unit tests and hand-made replays, each failing "lost" with its fix taken out |

Nothing was rejected.

## Advisor review 2 (P1-02h)

The advisor reviewed P1-02h's code and approved it with nothing blocking: B1 to B3 are
closed and it found no way left to lose bytes. It checked that both failing strict runs
fail the same way on the core before P1-02h. That binary is the core of `main` (P1-02h's
plan commit changed only docs) built with P1-02h's harness, the same generator as the
final one and an earlier oracle (checked from its build and its strings). Each point, and
what was done.

| # | Point | What was done |
|---|---|---|
| 1 | "No later write can make the hash `gone` again" is false: a device with the change and not the delete can change the bytes back to the version the delete named | Rule 6 and `final_return` say "no write that saw the delete"; the case is in Known limit 21 |
| 2 | Known limit 21 misses a sibling: the brought-back entry's `live`, made at once with a new delete by a user who saw the entry back, can win the `state` register and undo that delete | Added to Known limit 21 |
| 3 | "Attachment version deleted" excuses a version whenever a permanent delete named it, even one that did not stand | An end check that reads no version excuse: every attachment shown has its bytes in a visible file of some device. Its first run failed 69 of 10,000 runs: 68 on bytes the user removed outside the app, one on Known limit 20. It excuses, each counted in the statistics: a permanent delete of the entry that named them (a restore of a deleted entry, or Known limit 21, which `attachment_two_deletes_one_before_the_change` asserts), bytes the user removed or overwrote outside the app, and a twin's bytes in a trash (Known limit 20). The 10,000 runs pass |
| 4 | P4-02's requirement that no purge take an entry whose `blob` hash is not its `gone` for deleted is only in the note; Known limit 21 depends on it | Added to P4-02's row in `docs/plan/tasks-v1.md`; the issue body of #73 is prepared for the owner |
| 5 | A `gone` that is not a hash on an entry with a `blob` counts as brought back and is never written back | `brought_back` says no flow writes one: `gone_of` and `gone_here` take the `blob` hash first; only a corrupt or foreign replica could |
| 6 | After more than eight changes past a delete, `gone` leaves `seen`: the entry shows and is not written back until its next change of bytes | One sentence in rule 6 and in `final_return`. P4-02's requirement already treats it as live |
| 7 | `resurrected` fires for a return E34d takes back, and again at each open while the `live` is not written | Accepted and said in core-api.md's `resurrected` row: the entry shows again on those devices, so they warn. Warning when `live` is written instead would say nothing where the view alone shows it, and a restore made elsewhere writes `live` too |
| 8 | One unreadable attachment fails a whole `delete_folder` | Documented in core-api.md and `merge_before_delete`: going on would only move the error to the after-change step, which confirms the file before it trashes or removes it |

The two strict failures (runs 16164 and 19564), Known limits 18, 20 and 21, and the fix
of Known limit 21 (every delete's `gone` kept) are left to later rows.

## Advisor review (P1-02i)

The advisor reviewed P1-02i's plan before the code: the rule is right in direction, with
one blocking hole. Each point, and what was done.

| # | Point | What was done |
|---|---|---|
| B1 | Blocking: step 5 adds the joiner's notes at `base` 0, so a rename the first joiner made in the app reads as a known first path to a later joiner, and the note shows twice there. Most common order: a new synced vault, a real vault joined, a third device joined | Step 5 adds a note whose first path the joiner does not know with its `name` at `base` 1 (changes point 2, [Matching](#matching) step 5, rule 6 of the vault document). Folders are not marked. The cost, two joiners adding one renamed note at once get `Name 1.md` instead of a twin merge, is in [Why step 3 compares first paths](#why-step-3-compares-first-paths). A three-device test: A without the note, B renamed the note (or its folder, also into a folder A had) and joins, C holds it unrenamed and joins: one note |
| 1 | Say how point 3 compares: the view's path and the registers' path exactly, not by key | The first path in [Words used here](#words-used-here) and the "Repairs" item of the why section; a unit test of a note under a folder merged into one named in another case |
| 2 | "What it gives up" understates the scale: a vault opened at two roots, or reorganized outside the app before the first import, doubles every note whose text is unique | Said plainly, with the refinement left for later (keep apart only when file names differ by key) |
| 3 | Known limit 22 is wider than its text: a note made in a folder renamed before it was made has an unknown first path for good | Adopted the narrowing: a folder's register counts only when its `rev` is at or above the note's, exact in a provisional vault, erring toward keeping apart in a shared one. Known limit 22 names what remains, the notes step 5 marks included; E32c's last sentence |
| 4 | Known limit 23 and E32c: the old folder is "left empty" only when it held nothing but notes with a unique first text | Reworded: the folder is split, and attachments, empty notes, notes held as bytes and notes sharing a first text stay behind; attachments show twice |
| 5 | The outcome depends on the joiner's case mode through the shared view; say it, and test the unwritten clash with `CaseMode::Key` | Said in the why section; the unit test runs the clash, and the merged folder, under `Key` (matched) and `Exact` (kept apart) |
| 6 | The P2-04 dependency is not in P2-04's row | The coordinator files it with the row; this note's requirement row names it |
| 7 | "Known limit 17 is gone": the removal paragraph follows the convention of Known limit 15; the string still appears in E32b and in these sections | Kept, as for Known limit 15; the pull request says so |
| Q1 | Agreed, with the blocking point | Done |
| Q2 | Repairs count as moves | Kept |
| Q3 | Acceptable; on the creator's side two copies both edited now stay two diverged notes where R2 merged them | Added to E32d and to the why section |
| Q4 | Known limit 22 acceptable for v1, worded as point 3 says | Done |
| Q5 | Record Known limit 23; the coordinator proposes a row | Recorded; not fixed here |
| Q6 | The random joins' check is not enough: it tests only the no-rename runs, and has no oracle for matching | The random joins keep their own record of each side (each note's first text, and whether it or a folder above it was renamed after it was made), add a folder rename and a note made after it, expect B's alias exactly as step 3 should give it (a path match, or one first text on each side among the unmatched and a rename on one side) and check both directions against the join's aliases; with no rename, the paths after the join are both sides' paths and the copies, less step 6's trash; and both outcomes are counted, each reached in 64 runs |

## Advisor review 2 (P1-02i)

The advisor reviewed P1-02i's code: the first blocking point is closed, with a new one in
its fix. Each point, and what was done.

| # | Point | What was done |
|---|---|---|
| B1 | Blocking: step 5's mark always goes on `name`. When the first joiner moved the note (or a folder above it) and a later joiner renamed its copy, step 3's registers find the shared `name` above `base` 0 and drop the later joiner's rename: the note keeps the first joiner's name | Step 5 marks only the register the joiner changed: `name` when its `name` is above `base` 0, `parent` when its `parent` is, or when neither is and the first path is unknown another way (a folder, a repair, the view). [Matching](#matching) step 5, the "Notes the join adds" item, rule 6 and changes point 2. Tests of both reproductions: a folder renamed by B and the note renamed by C gives `Work/Plan.md`; the note moved by B and renamed by C gives C's name in B's folder. The unit test of the marks has a note of each kind |
| 1 | Add a fourth joiner D to the three-device test, and a run in the order C, B, D for both variants | D holds the note unrenamed and joins last. Every variant runs in the order B, C, D, and the note and folder variants also in the order C, B, D: one note on all four devices each time. When C joins first, B's folder rename is the one Known limit 23 describes: the note stays at `Projects/Ideas.md` |
| 2 | Say that a marked entry is not untouched, so a clash gives `Name 1.md` instead of a merge, also inside a single join when two local notes whose paths are equal by key face one shared note | Said in the "Notes the join adds" item and changes point 2 |
| 3 | The `rev` bound is correct | No change |
| 4 | The random joins' oracle: say that step 2 is modelled by the exact path; record a note made anew by an outside change instead of skipping it; let a third device join in a quarter of the runs | Done. No run makes a note anew today; the record keeps a later change to the runs from dropping one. The third device's aliases are checked against the shared vault as the test saw it, except for a note B matched into A's and a copy, and the three devices must agree with no marker lost. In 2,000 runs, 491 have a third device and 4 of its notes are matched through step 5's mark; with the mark removed, run 468 fails |
| 5 | Put the Known limit 17 convention in the pull request text | The coordinator does |

## Advisor review (P1-02l)

The advisor reviewed P1-02l's plan before the code: the key per client and removal by
`MapRef::remove` are sound with `yrs` 0.28.2, and notes may be fixed here only as a stated
row change. Each point, and what was done.

| # | Point | What was done |
|---|---|---|
| B1 | "Settled" held for a `blob` older than the version named: its `seen` ends at `gone`, so it "agrees as far as both go". A device with A's `h1` that got B's delete of A's later change back to `h0` took the delete away, and the entry stayed live though B saw every change. P1-02h's `final_return` had the same hole | Settled only on proven descent: the chain to its end, or to the end of a `seen` cut at eight, from any place that holds `gone` (`Delete::settled_by`). The same test serves a delete's cover (change 4) and a change of bytes (change 5). A `model::view` property over random version trees (applies exactly on the same version, settled exactly on a strict descendant), the scenario as a view test and as a three-device test that delivers B's commit alone, and both fail with the old test |
| N1 | A delete that can never settle (a version that lost the register, or one more than eight changes back) now stays for good, and the entry warns `resurrected` at every open | Known limit 25, and P4-02's row: such a delete is not a tombstone |
| N2 | `FileRec::status()` from all deletes says deleted for an entry shown live | Readers that decide liveness read the view: `View.dead` (files, `restore`, the twin keeper's check) or `View.revived` (op-log recovery, join's local tombstones, the keeper's file). `FileRec::state()` is for tests |
| N3 | `delete_file` must insert its key, never `try_update` | It inserts; rule 4 says why; a unit test with an equal value |
| N4 | `undelete` must say whether it removed anything | It returns whether it wrote, and a repair seen twice writes nothing (a unit test) |
| N5 | Every delete must take `seen` from the `blob` its `gone` comes from | `Delete::of_bytes` takes both from one register, at every site: `delete`, `delete_folder`, the scan's outside delete, E22 (b) in `write_file` and in an outside change, the undo of a failed create, op-log recovery |
| N6 | Two writes of the same bytes give one version | Rule 6, beside the repeat of nine hashes |
| N7 | `insert_file` writing deletes is for tests only | A debug assertion outside tests |
| N8 | Rename `Resurrect`; keep the `attachment resurrected` probe on `revived` only | `Repair::Undelete`; the probe is unchanged |
| Q1 | Fix notes here as a stated row change | Change 8, and nothing more on the note side. The row is now "Deletes, every `gone` kept", and its "Done when" adds the two note tests; the issue text is prepared for the owner |
| Q2 | Hash and `seen` equality is enough for "applies"; the chain is right for "settled" | Kept, with B1 |
| Q3 | No order of updates makes a removal take a delete it did not see | Kept; a unit test of both orders |
| Q4 | The asymmetry of a delete and a restore is right | Kept |
| Q5 | For good wins when one applies | Kept |
| Q6 | Take a settled delete away at once | Kept |
| Q7 | A format-2 delete read in place | Kept, with its test |
| Q8 | A `del:` value that does not decode is not a delete | Kept, with its test |
| Q9 | The narrowed excuse is narrow enough | The 10,000 runs pass with it and need no other |

Nothing was rejected.

The advisor reviewed the diff a second time and approved it, with nothing blocking.

| # | Point | What was done |
|---|---|---|
| N1 | A key `del:05` or `del:+5` read as client 5, which `undelete` could not remove | A `del:` key is read only when it is the key `del_key` writes; the round-trip test has both |
| N2 | With a cut `seen`, a periodic history can settle a delete wrongly | Rule 6 says so, beside the repeat of nine hashes |
| N3 | `client::sv_of` had no test | A unit test: a state vector, a hash, a client id of 2^53, trailing bytes |
| N4 | Change 7 said a delete for good from the trash removes the trash's key; no path makes one | The sentence is dropped: a delete needs an entry that is shown |
| N5 | Renumber the new known limit when main is merged | Done in this note, `core-api.md` and the plan |
| N6 | Say plainly that the owner was told of the widening | The plan's row and the issue text say so |
| N7 | Quote the exact lib test count | Done in the pull request |

## Advisor review (P1-02s)

The advisor reviewed P1-02s's plan before the code: nothing blocking. The insert sites,
the format-3 read in place and the change to step 5's marks were checked against the code.
Each point, and what was done.

| # | Point | What was done |
|---|---|---|
| N1 | "Kept apart whatever was renamed or moved" is false for two notes from one template created at one path (`Untitled.md` on both, then renamed apart): one `first`, matched | Point 3 says "created at two paths"; the shape is a matched case of `step_3_reads_first_paths`; it is Known limit 29 |
| N2 | The carried rename is a regression in a plausible history, and needs a known limit of its own | Known limit 28 |
| N3 | `new_note_at` must take the path of the file it takes, which both callers hold, not the old entry's path in the view, absent for a hidden entry | Done: both callers pass it (`at` in `write_file`, `path` in an outside change) |
| N4 | Step 5 must write `first` for every local entry with a genesis, not only for a note with a document | Done: `first_for` checks the kind and the genesis, not the form |
| N5 | Record the size for P4-14 | Measured at 10,000 notes: 2.27 MB, 2.79 MB with `first` at the root, 2.96 MB one folder deep ([Shape](#shape)) |
| N6 | Point 7 overclaims: an insert now carries the folder path too, so its ciphertext grows with depth; step 5 uploads a title the joiner renamed away before attaching | Point 7 says both plainly |
| N7 | Test that `first` stays through a rename, a move, a folder rename and a repair on a real device | `first_stays_through_renames_moves_and_repairs`, with an import, an attachment and an empty note |
| Q1 | The plain path. A hash hides nothing from the only readers and freezes the key function; write the cost down | Kept; the cost is in point 7 and the requirement rows |
| Q2 | Only notes with a non-null genesis; tell P1-02o the key name and encoding | Kept; P1-02o's row and requirement row |
| Q3 | Step 5's marks as proposed | Done |
| Q4 | Accept the carried rename as a known limit; the half rule is for a later row | Known limit 28 names it |
| Q5 | No backfill | Kept |
| Q6 | The twin merge out of this row | Kept |
| Q7 | An undecodable `first` is unknown and the entry still decodes | Kept, with its test |
| Q8 | Requirements on S-01, P4-01 and P4-02 | Rows in [Requirements on other rows](#requirements-on-other-rows) and in the plan |

## Advisor review (P1-02p)

The advisor reviewed P1-02p's plan before the code: go ahead, with B1 and B2 folded in,
and agreement with all six choices (Q1 to Q6). Each point, and what was done.

| # | Point | What was done |
|---|---|---|
| B1 | "It never showed here, so no file of this device is at its path" holds for the entry itself only: an entry that shows here can be moved under a folder left out so, and then shows nowhere while its file stays. And the claim is asserted, not tested | [Absent registers](#absent-registers) and point 5 say a left-out entry reads as one that has not arrived, and what happens to an entry moved under it. A test-only check runs on every read of the snapshot (`Model::check_left_out`): an entry left out with nothing remembered must have no disk record with a path, nor a folder record. A random run fails when it meets one; it fires on the row's replay with remembering turned off (checked), and in no strict run of 20,000. A probe counts the entries left out so |
| B2 | No test of a failed commit without a restart | `a_failed_commit_reloads_the_remembered_registers`: the commit of the delete set fails, and the document and the registers come back from state with the key present and nothing remembered; then the commit of the write fails, and the registers come back with the document. It fails with a reload that loads the document alone (checked) |
| N1 | Read the document and the registers in one `state.read` | Done in `reload`; at open both come from `persist::load`, one read |
| N2 | Several vault commits in one transaction: the last that carries the registers must win | Each commit that changed them carries them, rows run in order. `two_vault_items_in_one_call_leave_nothing_remembered`: the delete set alone, then the write, in one call; nothing remembered, no row |
| N3 | Test the route where a client's later update arrives before an earlier one | `a_pending_rename_keeps_a_note_at_its_path`. `yrs` 0.28 integrates such a struct at once when the items it depends on are here, so after an unrelated write the rename arrives whole (the test checks it). With the earlier write a rename of the same note, the second rename's struct waits for its item, and the note keeps its path, also after a restart, until the first arrives |
| N4 | `REACHED` is asserted from 10,000 runs in either mode; count the probe early | Counted on 2,000 strict runs before the long run, then on the strict 20,000 and on a non-strict 10,000, which reaches it too ([implementation plan](document-model-impl-plan.md#absent-names-and-parents-p1-02p)) |
| N5 | Compare the registers before a restart with those read back, and check that the row is gone at the end | `Device::restart`, when the device had not crashed and memory was not ahead of state, checks that the registers memory remembers are those the stored document and row read back, without changing the run's schedule or random draws. The random runs' final check wants no register remembered in memory and no row |
| N6 | "A first path read from its registers is unknown" overclaims for a file under a remembered folder | Removed. [Absent registers](#absent-registers) and point 2 say that `base` has two readers, the twin rule and the join, and that the join reads the shared document with nothing remembered |
| N7 | A join copies registers from the provisional snapshot: add a debug assertion that nothing is remembered when a join starts, or say what a join does with one; and ask P4-08 for a whole shared document | The note says what a join does ([Changes made by P1-02p](#changes-made-by-p1-02p), "A join"): a remembered entry joins at the path it shows, as touched, which it is, so its old name may be carried to the shared entry (review 2). No assertion: a provisional vault that gets a partial update would panic in debug builds for a state the join handles. P4-08's requirement row asks for a shared document with no struct held back |
| N8 | Bytes that do not decode should not read as nothing remembered | Each entry of the row is decoded on its own; one that does not decode is skipped, and the vault warns once with `corrupt`. Open then writes the row again without it (review 2's F1) |
| N9 | A later row that copies a register from the snapshot must not copy a remembered one | Said at `snapshot_remembering`, and in point 2 |
| N10 | A device whose write never arrives is not stuck | Said in [Absent registers](#absent-registers) |
| Q1 to Q6 | The last snapshot kept in private state; `base` raised to 1 with no flag; repairs and user writes race as usual; one `dm_meta` row; a join drops the registers; an entry with nothing remembered left out | Kept. Q3's folder case is said in "What it gives up" |

## Advisor review 2 (P1-02p)

The advisor reviewed P1-02p's finished diff and the merge of `main` into it, with nothing
blocking. It asked for the checks on the merged head, and the pull request shows them. It
agreed with the decline of N7, and that the oracle gap of run 19474 needs a plan row of
its own; the coordinator files that row. Each other point, and what was done.

| # | Point | What was done |
|---|---|---|
| F1 | An entry of the row that does not decode stays in it for good, so the vault warns at every open | Open writes the row again without it when the vault is not read-only (`Row::SetRemembered`). `undecodable_remembered_registers_are_rewritten_at_open`: a row with one bad entry and one good, and a row that is not a map; the first open warns, the second does not, and the good entry stays. It fails without the rewrite (checked) |
| F2 | The unrelated branch of the N3 test stops before `p.md` arrives | It sends again, and checks that `p.md` arrives and both devices show the same, so the hole behind the skip is still asked for |
| F3 | `registers` returns on a bad `name` before it reads `parent`, so a remembered `parent` of that entry is dropped | A comment there says so. The entry is corrupt and out of the view either way |
| 4 | Say what a join does with a remembered register | "A join" says the join reads it as the joiner's rename or move, so step 3 of [Matching](#matching) may write its old name onto the shared entry |
| F4 | P4-08 could refuse a shared document whose `left_out` is not empty | One sentence in P4-08's requirement row; P4-08 decides |

## Advisor review (P1-02o)

The advisor reviewed P1-02o's plan before the code. The first level of the rule was
sound and enough for the Done when; the walk up was not, in three ways (B1 to B3). All
three were fixed before the code, with the advisor's preferred fix for B1, (a) to (d),
rather than dropping the walk. Each point, and what was done.

| # | Point | What was done |
|---|---|---|
| B1 | The walk up is exact on the joiner and wrong on the shared side: folders an earlier join added read as never written, a folder matched by path may have another history, and a lower `rev` from another device is not "before". Asked: (a) keep `base` true on added folders, (b) check each level's name against the first path where it was never renamed, and stop at the first path's depth, (c) on the shared side go past a `parent` at `base` 0 only, (d) say in Known limit 30 what remains | Done, all four. (a) is B2. (b) and (c) are in `folders_above` and in [Why step 4 pairs folders through notes](#why-step-4-pairs-folders-through-notes), "The walk up". The unit case "a folder above moved before the note was made" is on the joiner's side, and a shared-side case shows the level above not paired. (d): Known limit 30's second paragraph names the wrong pair that remains above a renamed shared folder, and what the user sees. The property test of N1 fails with (b) and (c) both taken out (seed 4741, the third device: a local folder paired with a shared folder of another identity); each alone is covered by the other in its runs, and `step_4_pairs_folders_through_notes` fails with either taken out (checked) |
| B2 | The join erases what the rule reads: step 4 adds a joiner's folder at `base` 0, so a later joiner's rename is written over the earlier joiner's | Step 4 adds a folder with `base` 1 on a register the joiner wrote. Said in [Changes made by P1-02o](#changes-made-by-p1-02o), point 4, with the one change to what an existing join writes. `a_later_joiners_folder_rename_keeps_the_first_joiners`: B renamed `Projects` to `Work`, A had none, C renamed its `Projects` to `Job`; every device ends with one folder `Work`, its `name` at `base` above 0. With the `name` mark taken out that test fails (C's folder splits, since (b) then refuses the pair); with the `parent` mark taken out the property test fails (seed 10: the shared `parent` written over B's move). `first_path` was checked: a format-3 note under such a folder already has `base` 1 on its own `parent` |
| B3 | The walk must follow the registers and resolve merged folders, not the view's folders | The walk starts at the note's `parent` register and goes on through each folder's `parent`; a level votes for the visible folder its folder resolves to; it goes past a folder only when that folder is not merged; a level holds only while the view shows the entry below it there. Unit cases: a note whose `parent` names a merged folder (it votes for the keeper and the walk stops, also when the merged folder's `parent` was never written: that case fails with the walk past a merged folder allowed, checked), and two notes in the two halves of a merged shared folder (one pair) |
| N1 | A property test with known folder identities | `folder_pairs_join_one_folder`: small trees with known identities, grown on each side by renames, moves, new folders, moved notes and notes made later, each write as the core writes it; in half the runs a third device joins the vault A and B made. Every folder pair must join one identity, and a folder register the plan writes must be on a paired folder that no side renamed or moved. 5,000 runs pass in release. It fails for B1 and B2 as said above |
| N2 | Votes or names below a pair: pick one | Votes first, said in "Votes before names below a pair", with the unit case of a creator who moved `Projects/2025` away and made a new `2025` |
| N3 | Step 3 runs before step 2 again | One rule, "Step 3 first" |
| N4 | A cycle from the folder registers | `a_folder_cycle_from_the_folder_registers_plans_stably`: the planned registers hold the cycle, the view breaks it at the join's write, and every note shows once; the plan is the same twice. Said in "Registers as step 3's" |
| N5 | A name the joiner writes can clash; match below a pair by the paired folder's id and names | Both: the clash is said in "Registers as step 3's", and folders and files below a pair are matched by the paired folder's id and their names (`children_of`), not by a path in the plan |
| N6 | Step 6 by folder id | The tombstone's `parent` resolves through the local folder merges to a folder paired through notes or below one, and the note is looked for by name in the paired shared folder. `step_6_reads_the_path_in_the_plan` and `e33_in_a_folder_renamed_on_one_side`; the unit test fails with step 6 by its old path (checked) |
| N7 | Events: a folder paired through notes is a delete and a create to the client | The join keeps the joiner's folder in the last events' view under the shared id (`vault/join.rs`), so the client hears `FolderRenamed`. `a_folder_renamed_before_the_join_is_one_folder` asserts the events: one `FolderRenamed` when A renamed or moved the folder, no folder event when B did. It fails without the change (checked) |
| N8 | "Existing joins plan as before" needs a check, and one exception | `a_join_with_no_folder_renamed_plans_as_before` pins the plan of a fixed fixture with a path pair, a renamed note, R3, a note in a folder of the joiner's own, a deleted note and attachments, as `main` planned it before P1-02p and P1-02o: the hash pinned then, with the fields those rows added (`left_out`, `through`) taken out of the text. `join_random_runs` asserts no pair through notes when no folder was renamed. The exception is in point 4 of [Changes made by P1-02o](#changes-made-by-p1-02o) |
| N9 | E32c is changed, not unchanged | E32c passes as rewritten. Before: when B renamed the folder, both devices showed `Projects/Ideas.md` with folders `Projects` and `Work`; when A did, `Work/Ideas.md` with both folders. Now: `Work/Ideas.md` and one folder `Work` either way, on storage too. `a_later_joiner_still_reads_the_first_joiners_rename` changed too: in the order C, B, D with the folder renamed, the note is now at `Work/Ideas.md` (it was at `Projects/Ideas.md`), and the devices hold one folder `Work`, or `Work` and C's `Projects` when A had a `Work` of its own (Known limit 30) |
| N10 | The device test: bytes on both, the final name both ways, a rescan, the storage, a crash sweep where the joiner moved the folder | `a_folder_renamed_before_the_join_is_one_folder` checks `Bin.md` held as bytes on both before the join, the paths, folders, storage folders and bytes on both devices in four variants (A or B renamed it, A or B moved it into `Archive`), and a rescan and a restart after converging. `a_folder_renamed_before_the_join_crash_sweep` sweeps A's rename and B's move, on both backends |
| N11 | Known limit 30 leaves out the outside rename | Added, with P2-04 |
| N12 | Local merged folders | The walk and step 6 resolve local folders through `folder_into` as on the shared side, and step 2 again lists a folder's files from the view, so a local merge needs no assumption |
| Q1 | Known limit 30 for v1, no `first` on folders | Kept, with the wrong pair of B1 (d) and the outside rename of N11 |
| Q2 | Every vote must agree, merged folders resolved first | Kept; B3 resolves them |
| Q3 | Step 2 again matches notes of one name whatever their first paths | Kept, with the unit case of two notes of one text, R0 each |
| Q4 | Step 6 in this row | Done, by folder id (N6) |
| Q5 | A folder rename only the joiner made, as a user rename with no `rw` | Kept, with the line on links in [Why step 4 pairs folders through notes](#why-step-4-pairs-folders-through-notes) |
| Q6 | The random joins | Extended: `e/n6.md` (mostly a text of its own, so that step 3 matches it; or one from `FIRSTS`, the empty one included), `e/a2.png`, and a folder made at the old name after the rename, all from a generator of their own. The model pairs the folder when the two sides show it at two paths and step 3 matched a note in both, and then matches the rest of the folder by name. It checks `through` against that, no pair through notes when no folder was renamed, and one folder `f` after converging when paired, both folders otherwise, on the third device too. 2,000 runs pass in release, with 121 joins paired through a note and 347 split |
| Review 2 | The advisor read the finished diff: nothing blocking. R1, two sentences of Known limit 30: the wrong pair does not come apart with a rename, and a later joiner's folder splits only when the shared folder of another history has a `name` never written. R2, the N8 pin should show by itself that the plan is `main`'s. R3, a remembered folder `parent` keeps the `rev` it was read with. R4, the property test holds (b) and (c) only together: its names are unique per side, so it makes no path pair of another history and has no second shared writer. R5, a folder paired by key is now heard as a rename too | R1: both sentences fixed in Known limit 30. R2: the test takes `left_out` out of the snapshot's text as it takes `through` out of the plan's, and the first hash, `d56f8dbc7e2b`, pinned on `main` before either row, holds again. R3: one sentence in [Why step 4 pairs folders through notes](#why-step-4-pairs-folders-through-notes); no code, since a provisional vault holds no remembered register in practice. R4: no change; (b) and (c) alone are held by the unit cases, and a later row that changes the walk should let the property test's sides pick folder names from a shared pool. R5: the comment in `vault/join.rs` and point 6 of [Changes made by P1-02o](#changes-made-by-p1-02o) |
