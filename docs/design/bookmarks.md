# Bookmarks, favourites and projects (P1-09)

## Bookmarks follow Obsidian's file

Bookmarks are the contents of `.obsidian/bookmarks.json`, read and written in Obsidian's own
format: `{"items": [...]}` with `file`, `folder`, `search`, `heading`, `block` and `group`
items. This settles open question 3 in [core-api.md](core-api.md): the app uses the file
directly, so a vault opened in Obsidian shows the same bookmarks and the other way round.
There is no import step and no second copy to keep in step.

- Items stay the parsed JSON objects. Fields the app does not know, unknown item types and
  unknown top-level keys survive every edit, in their original key order.
- A file that was not edited serializes to its original text, byte for byte. After an edit it
  is written with the file's own indent (Obsidian uses tabs) and trailing newline.
- A file that does not parse is never overwritten. The panel shows the error and pauses edits.
- Bookmarks live behind `VaultJsonFile` (`src/storage/vaultJson.ts`). Today the text sits in
  `localStorage`; a later row implements the interface over the core's file requests, so the
  real `.obsidian/bookmarks.json` is read and written and nothing above it changes.

## Favourites are top-level bookmarks

Obsidian's starred notes were merged into bookmarks. Robsidian has no separate favourites
list: a favourite is a `file` bookmark at the top level of `items`. The star toggle adds one
there, and removes every file bookmark for that note wherever it sits (a note filed in a
group still shows as starred, and unstarring takes it out of the group too). Groups are how a
user sorts bookmarks further; the star does not choose a group.

## Projects stay out of `.obsidian`

A project is a named set of folders and notes used as a workspace scope. Obsidian has no such
thing, so its data is the app's own UI state (`robsidian.projects.v1` in `localStorage`), as
[core-api.md](core-api.md#where-ui-state-lives) allows until the vault's `StateStore` takes
vault data. Other panels read the scope through `useProjectFilter()` in
`src/state/vaultData.ts`: `inScope(path)` is true for everything when no project is active.
The file list uses it already.
