# Live Preview: decorations, the reveal rule, and what is rendered

Row: P1-06a ([#28](https://github.com/radumarias/robsidian/issues/28)). Status: first
version, built with two example renderers. P1-06b to P1-06f add the renderers.

Live Preview shows a note's Markdown rendered while it stays editable text, as Obsidian
does: syntax such as `**` and `#` is hidden, and shown again where the cursor is. The file
is never changed by it. This note fixes how renderers plug in, when syntax is revealed,
and the performance budget each renderer must stay inside.

| What | Where |
|---|---|
| The registry and the renderer interface | `apps/web/src/editor/livepreview/registry.ts` |
| The reveal rule | `apps/web/src/editor/livepreview/reveal.ts` |
| The walks that run renderers | `apps/web/src/editor/livepreview/build.ts` |
| The view plugin, the block state field, source mode and keys | `apps/web/src/editor/livepreview/plugin.ts` |
| The widget base class | `apps/web/src/editor/livepreview/widget.ts` |
| Example renderers: headings, emphasis | `apps/web/src/editor/livepreview/renderers/` |
| Unit tests | `apps/web/src/editor/livepreview/*.test.ts` |
| Performance check | `apps/web/e2e/live-preview-perf.mjs` |
| Tables: renderer, model, commands, widget | `renderers/tables.ts`, `apps/web/src/editor/livepreview/tables/` |
| Tables end-to-end check and screenshot baselines | `apps/web/e2e/live-preview-tables.mjs`, `apps/web/e2e/snapshots/` |

## Architecture

A **renderer** handles one or more Lezer node names (`ATXHeading1`, `StrongEmphasis`,
`FencedCode`, a name a Markdown extension adds such as `WikiLink`) and adds decorations for
one node at a time. Renderers are registered through a CodeMirror facet,
`syntaxRenderers`; the facet combines them into a registry keyed by node name. Several
renderers may handle one name; they all run, in extension precedence order.

```ts
const wikilinkRenderer: SyntaxRenderer = {
  name: "wikilink",
  nodes: ["WikiLink"],
  reveal: "node",                 // default for inline renderers
  render(node, cx) {
    if (!cx.revealed) cx.replace(node.from, node.to, new LinkWidget(...));
  },
};
extensions.push(registerRenderers(wikilinkRenderer));
```

The context `cx` offers `hide`, `mark`, `line`, `replace` (an inline widget), `widget` (a
point widget), and for block renderers `replaceBlock` and `widgetBlock`. It also gives
`revealed` (the renderer's reveal rule, evaluated for this node) and `touches` and
`touchesLines` for finer rules, such as showing a link's URL only when the cursor is on
the URL. Returning `false` from `render` skips the node's children.

There are two kinds of renderer, because CodeMirror takes decorations that change line
heights only from editor state:

| Kind | Runs in | Over | May add |
|---|---|---|---|
| `inline` (default) | a view plugin | the nodes that overlap `view.visibleRanges` | marks, hidden ranges and inline widgets inside one line, line classes |
| `block` | a state field | every node of its names in the document | all of the above, plus block widgets and replaced whole lines |

The **view plugin** rebuilds its set when the document, viewport, selection, syntax tree,
mode or registry changes. It walks the tree only inside the visible ranges, so its cost
depends on the screen, not on the note. A node that spans two visible ranges is rendered
once. It asks for the tree up to the end of the viewport with `ensureSyntaxTree` and a
5 ms budget; if parsing is not done by then it uses the tree it has, and the language's
background parse triggers the next rebuild.

The **block state field** keeps a list of the nodes that have a block renderer. The list
is collected again when the document, tree, mode or registry changes; the walk does not
enter leaf blocks (paragraphs, headings, code, tables), so it takes about one step per
block. A block renderer can set `scanInline` to be looked for inside leaf blocks too,
which an embed alone on its line needs. A selection change only re-evaluates each
item's reveal flag and rebuilds the set when a flag flipped, so moving the cursor through
ordinary text costs a comparison per block item. With no block renderer registered the
field does nothing.

**Widgets** extend `LivePreviewWidget`: two widgets of the same class with the same `key`
are equal, so a rebuilt decoration set keeps the existing DOM instead of calling `toDOM`
again. The key holds everything the DOM depends on, usually the node's source text. Block
widgets set `estimatedHeight` so that scrolling past one that was never drawn does not
jump. Decorations for hidden ranges, marks and line classes are cached per class, so
equal sets compare cheaply.

## The reveal rule

Each renderer has a rule that says when its node's syntax is shown:

| Rule | Shown while | Used for |
|---|---|---|
| `node` | a selection range touches the node's range, ends included | inline elements: emphasis, code, links, wikilinks, inline math |
| `lines` | a selection range touches any line the node is on | headings, list and quote markers, every block |
| `never` | never; the renderer may still ask `touches` | widgets that stay rendered, such as a task checkbox |

Inline elements open one at a time: in `a *it* and **bold**` with the cursor inside
`bold`, only `**bold**` shows its marks. A cursor right before or right after an element
touches it, so arrowing into `**bold**` shows the marks as the cursor arrives, as in
Obsidian. Nested elements follow their own rules. Blocks open as a whole when the cursor
is on any of their lines, including the fence lines; the line after a block does not.
Every range of a multiple selection counts, and a selection that crosses an element opens
it. The rule does not depend on focus.

Block widgets would make vertical cursor motion jump over the block, so ArrowUp and
ArrowDown from the line next to a rendered block move the cursor onto the block's first or
last line, keeping the column, which reveals it.

**Source mode** shows every character with syntax colours only. Mod-e switches between
the two, per editor, as in Obsidian; `livePreview({ source: true })` starts an editor in
source mode, which is where a settings default (P1-07) plugs in. The editor element has
the class `cm-live-preview` or `cm-source-mode`.

## Performance budget

The row's check is that a 10,000-line note scrolls smoothly on the reference laptop.
That breaks down into budgets each renderer has to respect:

| Measure | Budget | Measured in a container (see below) |
|---|---|---|
| Main-thread work per frame while scrolling, p95 | under 16.7 ms | 1.6 to 4 ms over three runs; 10 ms with the CPU throttled 4 times |
| Dropped frames while scrolling (interval over 1.5 frames) | none | none of 2,213 |
| One view plugin rebuild, p95 | 1 ms | 0.2 to 0.4 ms |
| One view plugin rebuild, max, parsing included | 5 ms parse budget plus 1 ms | 6 to 8 ms |
| One view plugin rebuild while typing, max | 2 ms | 0.1 ms |
| Block walk over 10,000 lines, per edit | 2 ms | 1.4 ms median (unit test, Node) |
| Long tasks while scrolling | none | none |

The plugin's worst rebuilds are the ones that parse: a scroll into text the background
parse has not reached spends up to the 5 ms parse budget so that the new lines are drawn
rendered, not raw and then rendered a frame later. Source mode leaves that parse to idle
time, which is most of the gap between the two modes' frame work (p95 1.8 to 1.9 ms in
source mode).

Rules that keep it there:

1. An inline renderer touches only its node and its node's children. No scan of the
   document, no regex over long text, no DOM reads in `render`.
2. A widget does its work in `toDOM`, which runs only for widgets that come into view,
   and has an `eq` that holds for unchanged content.
3. A block renderer stays cheap per node, because it runs for every matching node in the
   note. Heavy work (KaTeX, Mermaid, syntax highlighting of code) goes in `toDOM` and is
   cached by source text.
4. A renderer that adds decorations to every line (list markers, quote bars) uses one
   cached decoration per class, not a new one per call.

`apps/web/e2e/live-preview-perf.mjs` generates a 10,000-line note of mixed Markdown
(headings, emphasis, links, wikilinks, lists, tasks, quotes, code blocks, tables, math),
loads it into the app's editor, and scrolls it top to bottom 120 px per frame, then does
the same in source mode as a baseline, and types a few words in the middle. It reports
frame work, dropped frames, long tasks and the plugin's build times, and fails if the p95
frame work is not under 16.7 ms. Frame intervals are capped by vsync, so the script
measures frame work instead: from each frame's start to a message posted in that frame,
which runs after the frame's rendering.

The numbers above are from headless Chromium in a 4-core Xeon container with software
rendering. They are not the reference laptop's. The row is signed off by running the
script there: `pnpm --filter web build && node e2e/live-preview-perf.mjs`.

## How the next rows plug in

| Row | Renderers | Kind |
|---|---|---|
| P1-06b | headings (replacing the example), emphasis, strikethrough, inline code, links, list markers, quotes, task checkboxes | inline |
| P1-06c | wikilinks and embeds; embeds alone on a line are block widgets with `scanInline` | inline, block |
| P1-06d | code blocks with highlighting, callouts (a `Blockquote` whose first line is `[!type]`) | block |
| P1-06e | inline math (inline); block math and Mermaid diagrams | inline, block |
| P1-06f | tables (done: see Tables below) | block |

A row that needs a node the Markdown grammar does not have yet (wikilinks, math,
highlights) adds a `@lezer/markdown` extension to the editor's `markdown()` config in
the same pull request, and registers renderers for its node names.

## Tables (P1-06f)

A GFM `Table` node at the top level of the document is a block renderer (reveal rule
`lines`). With the cursor outside it the table's lines are replaced by a rendered HTML table
(`TableWidget`, keyed by the table's source); with the cursor on any of its lines the raw
Markdown shows in a monospace face (class `cm-lp-table-src`) and the table commands apply.

**Editing model: raw reveal plus table-aware commands, not an editable cell widget.** The
framework already reveals a block's source when the cursor is in it, the document stays the
only copy of the text (so undo, sync and the Yjs binding see ordinary edits), and an editable
widget would need a second selection and input model inside CodeMirror's content. A mouse
click on a rendered cell puts the cursor in that cell's source (the position inside the cell is
the click's fraction along the text, approximate where inline syntax is hidden), which reveals
the raw table. A table inside a quote or list item is left raw: its lines carry the container's
markers.

Commands (`tables/commands.ts`), all `StateCommand`s that return `false` outside a table and
work in source mode too. Each one rewrites the table as formatted text in one transaction with
the smallest single change:

| Key | Command |
|---|---|
| Tab / Shift-Tab | next / previous cell, selecting its content; Tab in the last cell adds a row; Shift-Tab in the first cell stays |
| Enter | same column one row down; in the last row adds a row; never splits a row |
| Mod-Alt-ArrowDown / ArrowUp | add row below / above (below the header means the first body row; nothing is above the header) |
| Mod-Alt-ArrowRight / ArrowLeft | add column right / left |
| Mod-Alt-Backspace, Mod-Alt-Shift-Backspace | delete row, delete column (the header row, delimiter row and the last column stay) |
| Mod-Alt-l, Mod-Alt-e, Mod-Alt-r | align column left, center, right (the colons of the delimiter row) |
| Mod-Alt-f | format: pad cells so the pipes line up |

`tableCommands` lists them by id and title for a command palette. The keymap is installed at
`Prec.highest` so that Tab and Enter reach the table before the list bindings.

**Cell rules** (`tables/model.ts`, checked against `@lezer/markdown`):

- Cells split on `|` that is not escaped, exactly as Lezer's GFM table parser does. `\|`
  keeps a pipe in a cell, which is how a wikilink alias is written in a table
  (`[[a\|b]]`). A bare pipe inside inline code splits the cell, as in GFM; write `\|`
  there too. The widget shows `\|` as `|` in code and wikilinks, and a wikilink as its alias.
- Leading and trailing pipes are optional on input and always written. Short rows are padded
  with empty cells. A row longer than the header makes the table as wide as that row, with an
  empty header cell and a delimiter cell added, so that no cell is ever dropped.
- Padding uses display width (`tables/width.ts`): East Asian Wide and Fullwidth characters and
  emoji count two columns, combining marks and joiners none. The delimiter row is written
  to the column width (at least `---`), with `:--`, `:-:`, `--:` for the alignments. Cells are
  padded inside the pipes: right-aligned cells on the left, centred on both sides.
- The content of a cell (trimmed of spaces and tabs) is never changed by a command. A cell
  ending in a backslash always has a blank before the closing pipe, or the pipe would be escaped.
- The indent of the header line is kept for every line.

**Known limits.** Typing a bare `|` in a body row splits the cell (the next command formats the
row, and the table becomes as wide as it), but typing one in the header makes the header longer
than the delimiter row, which GFM does not read as a table until a column is added. The
delimiter row is edited with the align commands, not by hand. The wikilink pattern in cells
(`tables/inline.ts`) is local until P1-06c adds a wikilink node to the grammar; then the cell
renderer should use it.

**Tests.** `tables/model.test.ts` and `tables/commands.test.ts` hold the property-style checks
of "Editing a cell keeps the Markdown table valid": seeded random tables in loose styles
(missing outer pipes, uneven rows, escaped pipes, code, wikilink aliases, CJK, alignment
colons) are formatted, edited by random sequences of commands and raw typing, and parsed by
`@lezer/markdown` GFM after every step; each time the document must hold exactly one table with
the expected rows, columns, alignments and cell contents, and the cursor must be in the expected
cell. `apps/web/e2e/live-preview-tables.mjs` does the same in Chromium and compares two
screenshots with `e2e/snapshots/` (`E2E_UPDATE_SNAPSHOTS=1` rewrites them).

## Limits and open questions

- An inline renderer cannot hide a line break; CodeMirror rejects that from a plugin. A
  node that needs it is a block renderer.
- The block walk covers the whole document on every edit. At 1.4 ms for 10,000 lines that
  is inside budget; if a later row's block renderers push it over, the fix is to map the
  item list through the change and walk only the changed blocks.
- Revealing syntax shifts text while a mouse drag is selecting, as it does in Obsidian.
- The end-to-end scripts reach the page's `EditorView` through `cmTile` on the content
  element, a CodeMirror internal (it is what `EditorView.findFromDOM` reads). A CodeMirror
  upgrade may need the scripts updated.
