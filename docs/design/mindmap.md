# Mindmap of a note (C-04)

The Mindmap panel (right sidebar, beside Outline) draws the active note's outline as a mindmap.

| What | Where |
|---|---|
| Outline to Mermaid `mindmap` text, escaping | `apps/web/src/panels/mindmapModel.ts` (tests: `mindmapModel.test.ts`) |
| The panel | `apps/web/src/panels/MindmapPanel.tsx` |
| Drawing and sanitizing | `renderDiagram` and `sanitizeSvg` in `apps/web/src/editor/livepreview/renderers/mermaid.ts`, shared with Mermaid blocks |

- **Source of the outline.** The same core query as the Outline panel (`client.outline`, through
  `useIndexQuery`), so it refreshes on the same triggers: `indexUpdated` and a change of the active note.
- **Following edits.** The mindmap text is rebuilt on every outline change and drawn again only after it
  has stayed the same for 300 ms. Identical outlines give identical text, so a save that did not touch
  a heading redraws nothing. Pele results are cached by text.
- **Headings only.** The root is the note's name; each heading is a node. List items are not in the index
  the outline comes from, and reading them from the editor would add a second source that disagrees with
  the Outline panel, so they are left out. A later row can add them.
- **Nesting.** A heading nests under the nearest earlier heading with a lower level. A skipped level
  (H1 then H3) nests one step down, not two. A note with no headings shows a message, not a lone root.
- **Escaping.** Node text is quoted (`n3["..."]`). A quote cannot be escaped with a backslash in Pele's
  parser, so `#`, `&`, `<`, `>` and `"` are written as Mermaid entity codes (`#35;`, `#amp;`, `#lt;`,
  `#gt;`, `#quot;`) and line breaks become spaces. Brackets, parentheses and emoji are text inside
  quotes and are kept. Node ids are `n0`, `n1`, ...; the heading text never forms syntax.
- **Pele.** `pele` 1.13.0 supports `mindmap` (its own chunk under `pele/lazy`), so no other library is
  added. The SVG goes through the same allow-list sanitizer as Mermaid blocks. Everything runs on the
  device; nothing is sent anywhere.
- **Not done.** No Playwright test: it needs the full core wasm build and a vault, and the model tests
  cover the outline-to-text step that carries the "follows edits" behaviour.
