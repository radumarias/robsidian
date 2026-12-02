# Search panel

Row P1-12. Done when: "Results match the fixture's expected results." The panel is the
left sidebar's `search` panel (`apps/web/src/panels/SearchPanel.tsx`) over
`CoreClient.search` ([index.md](index.md#full-text-search)). The query language is the
core's small one (words as prefixes, `"phrases"`); P5-01 owns the real one.

| Piece | Where |
|---|---|
| View-model: grouping by file, snippet segments from UTF-16 marks, query terms, first-match finder, selection, debounce | `apps/web/src/search/model.ts` |
| State: query, status, hits, selection; sequence numbers drop superseded answers; `IndexUpdated` refresh | `apps/web/src/search/store.ts`, the page's instance in `instance.ts` |
| Stopgap: open the note, select the first match | `apps/web/src/search/reveal.ts` |
| Commands `search:focus` (`Mod-Shift-f`) and `search:selection` | `apps/web/src/commands/app.ts` |
| Tests | `search/search.test.ts`, `commands/commands.test.ts`, `e2e/search-panel.mjs` (uses `e2e/lib/loadFixtureVault.mjs`) |

Behavior:

- Typing searches after 200 ms of quiet; Enter searches at once. A query with no word in it
  does not call the core. Up and Down move the selection (wrapping), Enter opens it (the
  first result when none is selected), Escape clears the query, a click opens a row.
- Results are grouped by file, in the core's rank order: title, path, snippet. The count says
  `N results`, `No results`, or `Searching…`; a failed request shows an alert and the next
  query tries again. The limit is 100 notes (the core allows 500).
- Snippets are rendered from `text` and `marks` as `<mark>` elements and text nodes. Note text
  never reaches `innerHTML`. Marks that are out of range are clipped, so text is never lost.
- The panel re-runs the current query on `indexUpdated` (and `lagged`) events from the
  client's `onEvent`, 100 ms after the last one, and keeps the selection on the same note.
  It subscribes while mounted and refreshes when it comes back. Closing the vault clears it.
- "Search: Search for selection" takes the selection of the editor that last had focus (one
  line, at most 200 characters), shows the panel and searches. It is offered only with a
  selection.

**Stopgap.** A hit has no position in its note. After opening it, `revealFirstMatch` waits for
the editor of that path to be `synced`, finds the first match of the query's terms in the
editor's text (word starts, phrases as written, case and accents ignored, CJK anywhere) and
selects and scrolls to it. This is a client-side guess: it can differ from what the core
matched (the note was edited since the index; a term the core matched in the title only
finds nothing in the text, and then nothing is selected). The row that adds `span` to
`SearchHit` replaces it.

**Check.** `e2e/search-panel.mjs` creates a vault, writes the sample fixture vault's notes
through `createNote` requests, runs the 23 queries of `expected-queries.json` through the
panel and compares the files. The fixture lists each query's notes sorted by path, as the
Rust test compares them, so the e2e compares sorted sets; the panel's own order is the
core's bm25 rank.
