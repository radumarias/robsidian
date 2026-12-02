# Index panels

Row P1-10. Done when: "Panels match the fixture's expected results". Five panels in the
right sidebar show what the core's index ([index.md](index.md#queries)) knows about the active
note and the vault: **Outline**, **Backlinks**, **Outgoing links**, **Tags**, **Aliases**.

| Piece | Where |
|---|---|
| The panels | `apps/web/src/panels/IndexPanels.tsx`, registered in `panels/builtin.tsx` |
| View-model logic: grouping, the tag tree, context lines, snippet runs | `panels/indexModel.ts` (tested in `indexModel.test.ts`) |
| Data: the active note, the query, the refresh | `panels/useIndexQuery.ts` |
| Open a note and scroll its editor | `panels/reveal.ts` |
| The check against the fixture | `apps/web/e2e/index-panels.mjs`, over `e2e/lib/fixture-vault.mjs` |

## How a panel gets its data

`useIndexQuery(load, options)` runs one query through the core client and runs it again on
exactly two triggers: the **active note changes** (the note in the focused pane's active tab;
views and single files are not notes) and the core sends **`IndexUpdated`** (or
`FileIdReplaced`). There is no polling. A newer run supersedes an older one, and the previous
data stays on screen while a refetch is on its way, so a panel does not flicker while you type.
The queries wait for the vault's first index build ([worker-protocol.md](worker-protocol.md)),
so a panel opened while the vault scans shows "Loading" and then fills.

An edit reaches the index through the vault's after-change step as soon as the editor sends
it (since P1-15a each edit is sent at once; only the `.md` file is debounced). On the
5,000-note vault a typed heading shows in the outline 120 to 250 ms after its first key
([performance.md](performance.md)).

## What each panel shows

- **Backlinks**: linked mentions grouped by source note, in the core's order (path, then
  document order, property links last), each with its context line. The line is read from the
  source note (`readText`, once per source, at most 100 sources) around the link's span; a
  property link has no span and shows `property: [[target]]`. **Unlinked mentions** is a
  collapsed section that asks the core only when opened (it scans), with the matched words marked.
- **Outgoing links**: links of the note that resolve (a click opens the target) and, in their own
  section, those that do not (a click puts the cursor on the link in this note).
- **Tags**: the nested tags as a tree with the core's counts (the core already counts a nested
  tag under its parents, so the view copies counts and never sums). A parent the list lacks gets
  a node with no count. Click a tag to list the notes that use it or a child; click again to clear.
- **Aliases**: the aliases of the active note, and every alias of the vault with its note.
- **Outline**: the headings, indented relative to the shallowest one. A click scrolls the editor.

## Opening and scrolling

A result opens its note in a tab (an open tab is reused) and, if it has a position, puts the
cursor there and scrolls it to the top of the editor. Positions are UTF-16 code units, as
CodeMirror counts, so spans are used as they come. The editor mounts after its tab, so the
scroll waits for it (a few frames, at most three seconds) and for the document to load. A
position is clamped to the document: the index may be a moment behind an edit.

## Decisions

1. **All five panels are in the right sidebar**, next to the note they describe. The Tags
   placeholder the shell (P1-07) had on the left moved there. The left sidebar keeps Files,
   Search (P1-12) and the rest.
2. **Panel commands came with the registry**: `registerPanelCommands` already makes
   "Sidebar: Show <panel>" for every registered panel, so the five panels are in the command
   palette without more code (the e2e script runs each).
3. **Attachments are not special-cased.** The file tree opens an attachment in a note tab, which
   the editor refuses; that belongs to the tree, and the e2e script checks notes only.
4. **The e2e script's vault** is the sample vault written through the core's requests by
   `e2e/lib/fixture-vault.mjs` (`openSampleVault`). The page exposes its core client as
   `window.__robsidianCore` only when the URL has `?e2e`.
