# Link resolution and importing an Obsidian vault

Row: P1-03 ([#23](https://github.com/radumarias/robsidian/issues/23)). Code:
`crates/core/src/links/`. Tests: `crates/core/src/links/tests/`. Fixture:
`fixtures/vaults/sample/` and `fixtures/vaults/expected-links.json`.

> **Done when** (docs/plan/tasks-v1.md): Importing the fixture vault changes no bytes;
> every link resolves as it does in Obsidian.

## What exists

| Item | What it is |
|---|---|
| `links::LinkIndex` | A table of file paths. `resolve(from, target)` names the file a link written in note `from` points at. Pure: no I/O, no ids, same on every target (Wasm included). P1-04a's index builds on it |
| `links::check_fragment` | Whether the `#Heading` or `#^block` of a link exists in a note's `NoteMetadata` |
| `Vault::resolve_link(from, &Link)` | `Resolution`: `Resolved { id, path, fragment }` or `Unresolved`. Embeds and Markdown links resolve the same way |
| `Vault::resolve_target(from, &LinkTarget)` | The same for a bare target (a property link, a link being typed) |
| `Vault::resolve_all_links()` | Every link, embed and property link of every note with its resolution, in path then document order. The table the fixture test checks |

The three methods build the path table from the files at the time of the call. That is
`O(files)` per call, which is right for a click or a test; the index (P1-04a) keeps one
table and calls `LinkIndex` itself. The wire form (`ResolveLink` in the worker protocol) is
P1-04b's, and the types here carry `serde` so it can reuse them.

## The rules

Obsidian's resolver is `metadataCache.getFirstLinkpathDest(linkpath, sourcePath)`. It is
not documented beyond "shortest path when possible" (the way Obsidian *writes* links), so
these rules are what is observable and what the fixture pins. Where Obsidian's behaviour
is not certain it is listed under "Unsure" below.

1. **A link names a file, never an alias.** `aliases` in the properties feed autocomplete
   (`[[Ada` offers `Ada Lovelace`, and writes `[[Ada Lovelace|Ada]]`) and unlinked
   mentions. They are not consulted when a link is resolved, so `[[Ada]]` is unresolved
   while only `People/Ada Lovelace.md` has the alias `Ada`. The core does the same:
   aliases are used for display and suggestions (P1-06c), never for resolution.
2. **Names compare without case or Unicode form.** NFC plus lower case, the same fold as
   `VaultPath::key`, so a note saved as NFD on macOS matches a link typed as NFC.
3. **`.md` is optional.** The text is tried as written first, then with `.md` added.
   `[[Welcome]]`, `[[welcome.md]]` and `[[Version 1.2 notes]]` (a dot in a name is not an
   extension) all work. `[[pixel]]` does not find `pixel.png`: an attachment is linked with
   its extension.
4. **A path matches the end of a file's path, on whole folder names.**
   `[[Archive/Old Project]]` finds `Projects/Archive/Old Project.md`;
   `[[rchive/Old Project]]` finds nothing. A path from the vault root is just a longer
   ending.
5. **Several matches.** In this order: the file in the note's own folder; the file at
   exactly that path from the vault root; then the shortest path (fewest folders, then
   fewest bytes, then path order, so the answer never depends on listing order). Two
   `Twin.md` in `Alpha/` and `Beta/Deep/` resolve to `Alpha/Twin.md` from anywhere that is
   not next to the second one.
6. **`./` and `../`** are relative to the note's folder and match exactly, with no search
   for an ending. A path that climbs out of the vault is unresolved. A leading `/` means
   from the vault root.
7. **Markdown links resolve by the same function.** The parser has already decoded `%20`
   and friends, so `[x](Name%20with%20spaces.md)`, `[x](../Index.md)` and `[x](Twin.md)`
   behave like their wikilink forms. Links with a scheme (`https:`, `mailto:`) are not
   links and never reach the resolver.
8. **A missing heading or block does not unresolve a link.** The file is found and the
   result says `missingHeading` or `missingBlock`. Headings compare without case, with
   `# | ^ : [ ]` and runs of space counted as one space; `A#B` means a heading `B` under a
   heading `A`; a heading link needs the whole text of the heading. Block ids compare
   without case. A `#part` on a file that is not a note (`whitepaper.pdf#page=2`) is
   `ignored`.
9. **`[[#Heading]]` and `[[#^block]]`** (an empty path) are the note itself.
10. **Hidden files are not targets.** Anything with a segment starting with `.`
    (`.obsidian/`, `.trash/`), as for the scan. A folder is never a target.

## Unsure

Obsidian's source is closed. These choices follow the brief and what is commonly observed;
each one is a line in `LinkIndex::resolve` or `check_fragment` and a test, so a correction
is a small change.

- **Ranking of equal candidates.** "Shortest path" is the brief's rule and is implemented.
  Putting the note's own folder first is an addition: Obsidian is widely reported to prefer
  the closest note, but the exact order (own folder, then nearest ancestor, then shortest)
  is not documented. The fixture's ambiguous cases are chosen so that "closest" and
  "shortest" agree (`Alpha/Sibling.md` is next to the shorter Twin; `Index.md` is above
  both), so they hold whichever Obsidian does. Two files at the same depth are
  implementation-defined (bytes, then path order).
- **`[[/Note]]`** as "from the vault root" is the common reading; the fixture does not use it.
- **Heading characters.** The set `# | ^ : [ ]` is the one Obsidian's documentation lists
  as unlinkable. Other punctuation is compared as written.
- **Block ids** are compared without case (believed to match how Obsidian keys its block cache).
- **A heading with markup** (`### With *emphasis*`) is compared by its plain text, as
  `parse_note` reports it.
- **Property links.** Obsidian resolves a wikilink inside a property value as a link. The
  parser (P0-04) decides which strings count; the resolver treats them like body links.

## For the editor (P1-06c)

Two queries serve the editor, so that it keeps no link index of its own. Both take the id of
the note the text is written in (`from`), because a link resolves from there.

- `Vault::resolve_targets(from, targets)` answers a batch of link targets with one
  `Resolution` each (the same as `resolve_link`), and for a link that resolves to a heading
  or a block, the UTF-16 range of that heading's section or of that block's paragraph or
  list item. An empty path is the note itself (`[[#Heading]]`). The editor draws a link
  dashed when the answer is `unresolved`, and shows the heading's text in an embed from the
  range.
- `Vault::suggest_links(from, query, limit)` is what the list after `[[` shows, ranked in
  the core: exact name, prefix, word start, contains, in the path, and letters in order.
  An alias is matched on its own text only, and is offered as `[[target|alias]]`. After `#`
  it lists the headings of the target (the note itself when the target is empty); a
  heading that occurs twice is named through its parents (`A#B`). After `#^` it lists the
  block ids with an excerpt. A query with `|` or a line break gets nothing. Hidden files
  are never offered.
- The text inserted is the shortest suffix of the path that resolves back to the same file
  when written from `from`. `.md` is left off for notes and kept for attachments.

Both are read requests and on the editor-host subset (B).

## Importing a vault unchanged

An import is: the files are on storage, the core scans them. The scan tracks every visible
file and rewrites nothing. `.obsidian/` and other hidden folders are never tracked, never
written, and stay as they were.

The check (`links/tests/import.rs`) runs on `MemoryStorage` as the browser reports itself,
`MemoryStorage` as a desktop file system does (names without case, outside writers), and
`SqliteVault`. It puts the fixture vault and a set of edge files on storage with a distinct
`modified` each, through `Storage::batch` with `BatchOp::Write { modified }` (both
backends apply it), opens the vault, and compares against the source after the scan, after
reading everything, after a restart and after close:

- the full file list, `.obsidian/`, `.trash/`, `.git/` and attachments included, and the
  folder list (no folder appears or disappears);
- every file's bytes, size and `modified`;
- through the vault: `read_bytes` and the `FileEntry` size and time of every visible file,
  and `read_text` of every UTF-8 note.

The edge files are CRLF, mixed and bare-CR line endings, a BOM, no final newline, trailing
blank lines, a `.md` that is not UTF-8 (held as bytes), `.MD`, an NFD name, an empty file, a
300 KB binary, a note in a hidden folder.

A second test imports the visible files the other way, one `Vault::write_file` each into
an empty vault, and compares the bytes. `write_file` accepts `modified` and does not apply
it yet: that, and the path-addressed write of `.obsidian/`, are P1-15b ("file times kept").
No web or desktop entry point was added here for the same reason: the picker is P1-01c and
the export and import requests are P1-15b.

## Rewriting links

Row: P1-08a ([#35](https://github.com/radumarias/robsidian/issues/35)). Code:
`crates/core/src/links/rewrite.rs` (the pure part, `links::Relinker`) and
`crates/core/src/vault/relink.rs` (applying it on a rename). Tests:
`crates/core/src/links/tests/rewrite.rs` (one per syntax and form),
`crates/core/src/vault/tests/relink.rs` (E36, E7a, folders, sessions, crash sweep) and the
property tests `links/tests/rewrite_prop.rs` and `vault/tests/relink_prop.rs`.

> **Done when** (docs/plan/tasks-v1.md): Property test: no link breaks after random renames
> and moves.

`Vault::rename` and `Vault::rename_folder` with `update_links: true` (the web's file tree
always sets it) rewrite links in the same commit as the move. The rule is the property the
test checks: **every link, embed and property link that named a file before the move names
the same file after it**, and nothing else in any note changes.

### Which links change

A link is rewritten when the file it resolves to before the move (read from its note's old
path) is not the file it resolves to after the move (read from its note's new path). That
covers:

- links to the moved file, or to a file under a moved folder, whose text no longer finds it
  (`[[Foo]]` after `Foo.md` became `Bar.md`; `[[Work/Plan]]` after `Work/` became `Job/`);
- links to *another* file that the move would capture: `[[Foo]]` named `A/Foo.md`, and
  `B/Foo.md` moving to the root would take it over (rule 5), so it becomes `[[A/Foo]]`;
- the moved note's own links that read differently from its new folder: relative paths,
  and names that matched in its old folder (rule 5's first tier).

A link that still resolves to its file is left as written, so a bare `[[Foo]]` survives a
folder move untouched and a case-only rename changes nothing. Unresolved links are never
touched (one may start resolving, as in Obsidian).

### How the new text is written

The user's form is kept, as far as it still names the file:

| Written as | Becomes |
|---|---|
| A bare name, `[[Foo]]` | The new name, `[[Bar]]`, while that finds the file; else the whole path, `[[Archive/Bar]]`, as Obsidian writes an ambiguous name |
| A path with folders, `[[Work/Foo]]` | The same number of trailing segments of the new path (`[[Job/Foo]]`, or `[[B/Foo]]` for `A/B/Foo.md`); else the whole path |
| From the root, `[[/A/Foo]]` | `/` and the whole new path |
| Relative, `[[../B/Foo]]`, `[x](./Foo.md)` | The path relative to the note's (new) folder, always starting with `./` or `../` |

When even the whole path names another file (a file at `<own folder>/<path>` wins, rule 5),
the link gets `/` and the whole path, which matches exactly. A `.md` the user wrote is kept,
and one left out stays out. The heading, block id, display text and `!` of an embed are not
touched. Segments that did not change keep their spelling, case included (`[[work/Foo]]`
becomes `[[work/Bar]]`).

**Only the segments that differ are replaced, each whole** (document-model.md, L1): `Foo` in
`[[Foo|alias]]`, `Work` for a folder rename, `A/` inserted before a bare name that gains a
folder. Nothing is diffed character by character.

**Markdown links** are edited in their destination as written: inside `<…>` or bare,
percent-encoded. A new segment encodes `%`, `#`, `<`, `>`, `\` and control characters, and
in a bare destination also space, `(`, `)`, `[` and `]`, so `New (draft).md` is written
`New%20%28draft%29.md` and `<New (draft).md>` stays readable. Other characters, letters
outside ASCII included, are written as they are. Unchanged segments keep their encoding.

**Property links** (`related: "[[Foo]]"`) are found again in the YAML text, each matched in
order to the next `[[…]]` that parses to the same link, and edited there.

Every rewrite of a note is checked before it is used: the edited text is parsed again, and
it must hold the same links in the same order, each edited link naming its file and every
other link unchanged. An edit that fails the check is dropped and its link is *stranded*:
left as written, and shown as unresolved by the index like any broken link. That happens
only to:

- a reference-style Markdown link (`[x][ref]`): its destination is in the definition, which
  is not rewritten;
- a new name a wikilink cannot hold (`#`, `|`, `[`, `]`; Obsidian refuses these names);
- a new name the YAML quoting of a property cannot hold (`"` or `\` in a double-quoted
  value, `'` in a single-quoted one).

### In the vault

`vault::relink::rewrite_links` runs inside the rename's flow, under the model lock, before
the rename is written:

1. **Every live note's document must be here** (L1). A note whose document has not arrived
   (an attached vault before its first download) makes the rename fail with `busy`,
   retryable, as a delete does. Notes held as bytes have no text and are skipped. So does
   a note to edit in which a register lists a rewrite that has not arrived yet (P1-08c):
   the note could still hold the characters that rewrite replaced.
2. **Candidates come from the index** (P1-04a): the notes with a `link` row whose `key` is
   the old or new name key of a moved file (or `.`/`..`), the notes whose index rows are
   still pending, and the moved notes. Before the first index build, or if the query
   fails, every note is a candidate. Their texts are decoded from state without keeping
   their documents; only the notes that need an edit are loaded.
3. **Each note's edit is one transaction** in its Yjs document with origin `local`, made by
   the core's client: `remove_range` and `insert` per changed segment. The note's sessions
   receive it as an update with `by: None`, as for any change their editor did not make, so
   the editor shows it as a remote change and its undo stack (the editor's own
   transactions, P1-05a) is untouched.
4. **The rename's register records the rewrites in `rw`**: `{noteId: [client, from, to]}`,
   the core's client id in that note's document and the clock range the inserts used. It
   goes on the `name` register when the name changes, else on `parent`; for a folder, on the
   folder's register. A delete that crossed the rename does not come back because of those
   clocks (E7a): the resurrection check (`client::covers_except`) skips every range any
   register's `rw` lists for the note.
5. **One commit**: the notes' updates and the vault-document update go to private state in
   a single transaction (`Model::commit` runs any number of rows in one), then the
   after-change step moves the files and the debounced flush writes the rewritten notes.
   A crash leaves the rename with all its rewrites, or none of it. This replaces the plan
   row with per-note progress marks that document-model.md sketched: one transaction is
   simpler and gives the same guarantee (decision 16), at the cost of one larger write for
   a folder move.

Skipped, with a reason:

- **Trashed and deleted notes** are not visible and are never rewritten (L1).
- **A suspended note** (its file is no longer UTF-8, so it is read-only and never written)
  that needs an edit is skipped with a `notEditable` warning naming it; the rename goes on.
- **A read-only vault** refuses the rename itself (`readOnlyVault`), so nothing is
  rewritten.
- **Outside changes not merged yet** (desktop): the rewrite edits the document; the file's
  change is merged by the usual outside-change rules when the flush finds it, so both stay.

A device that receives a rename never rewrites (L2): rewriting happens only in the local
`rename` and `rename_folder` flows.

### Not done here

- **The journal and the L3 fixes** (document-model.md, E37, E38) were added by P1-08c:
  when this device's rename loses to a concurrent rename or is moved by a clash repair,
  its own inserted characters are mended (document-model.md, "Links and renames" and
  "Changes made by P1-08c"). With them come two rules for the rename itself: it carries
  this device's waiting rewrites of the moved file forward, and it leaves alone a link
  that holds a rewrite made for another visible file.
- **Reference-style Markdown links** are stranded, as above.
- `rw` keeps only the last rename's ranges on a register: a note rewritten by an earlier
  rename of the same file, and deleted concurrently with it, can still come back after a
  second rename overwrote that register. Rare, and it only brings a note back. A clash
  repair keeps the `rw` of the register it replaces (P1-08c).
