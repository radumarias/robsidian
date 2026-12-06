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
| Renderers: headings, emphasis, inline (strikethrough, highlight, code), links, lists and tasks, quotes, rules | `apps/web/src/editor/livepreview/renderers/` |
| Styles of those renderers | `apps/web/src/editor/livepreview/renderers/theme.ts` |
| Markdown grammar additions (`==highlight==`) | `apps/web/src/editor/livepreview/syntax/` |
| Unit tests | `apps/web/src/editor/livepreview/*.test.ts` |
| Performance check | `apps/web/e2e/live-preview-perf.mjs` |
| Visual snapshots and click checks | `apps/web/e2e/live-preview-snapshots.mjs`, baselines in `apps/web/e2e/snapshots/` |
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

The **block state field** keeps the nodes that have a block renderer, grouped by the
top-level block they are in, with each group's reveal flags and decorations. The walk does
not enter leaf blocks (paragraphs, headings, code, tables), so it takes about one step per
block. A block renderer can set `scanInline` to be looked for inside leaf blocks too,
which an embed alone on its line needs. A change to the document or a longer syntax tree
re-walks and re-renders only the top-level blocks it reached, and a selection change only
the groups whose reveal flags flipped (see
[Block decorations, incrementally](#block-decorations-incrementally-p5-09d)). The mode,
the registry and `refreshLivePreview` rebuild everything. With no block renderer
registered the field does nothing.

A block renderer's output may depend only on its node, the text of the lines the node is
on, its reveal flag, and state that comes with `refreshLivePreview`. It must not read
other blocks, or the selection beyond `revealed`, and its decorations stay on its block's
lines; a renderer that breaks the last rule makes the field rebuild everything on every
change, as it did before P5-09d.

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

## Block decorations, incrementally (P5-09d)

P5-09b found that each tree CodeMirror's background parse handed over made the block field
walk the whole note again and rebuild every block decoration: 18 ms on the 10,000-line
note, inside the long task of the scroll. The field (`blocks.ts`) now keeps its work per
top-level block.

- **Groups.** The unit is a top-level block of the tree, a child of `Document` (the
  balancing nodes Lezer adds are looked through). A block that holds block items is a
  group: its items, as offsets from the block's start, its reveal flags, and the extent of
  its decorations.
- **What a transaction re-renders.** When the document or the tree changed, the top-level
  blocks of the old and new trees are compared from both ends. A block is kept when its
  subtree is the same object, at the same (mapped) place, on lines no change touched;
  Lezer reuses the subtrees of the blocks a change does not reach, so this keeps every
  block but the ones near the edit, and, for a longer tree, every block it already had but
  the last one or two. The blocks between the kept ones are walked and rendered. The
  decoration set is mapped through the change and updated in place (`RangeSet.update`
  with a filter over the changed window), so its chunks outside the window are shared
  with the old set and CodeMirror's comparison skips them.
- **Reveal flags.** Every reveal rule asks whether a selection range touches the node or
  its lines, so only a group that an old or new selection range touches can flip. Those
  groups are checked and, if a flag flipped, rendered again on their own.
- **Proof, or a rebuild.** A kept group's decorations are equal to a fresh render only if
  they stay on the lines of its block, and the window that is filtered must hold no other
  group's decorations. Both are checked on every update; when either fails, the field
  rebuilds from scratch, so a renderer that breaks the contract is slower, not wrong.
- **Checks.** `blocks.test.ts` compares the field with a rebuild from scratch after each of
  2,400 random steps over 40 seeded notes: edits that open and close fences, tables,
  callouts, math and lists, two changes at once, selections, longer trees and mode
  switches. It also checks that the groups before an edit are the same objects after it,
  and that a longer tree keeps the groups it had. A bug seeded in the reveal check (one candidate group skipped) fails it
  within a few steps.

Measured in Node (vitest) on the 10,000-line note of `live-preview-perf.mjs`, fully
parsed (`LP_BENCH=1 pnpm exec vitest run src/editor/livepreview/blocks.test.ts`): a rebuild
from scratch, which every keystroke and every new tree cost before, takes 7.4 ms; a
keystroke in the middle of the note, the whole transaction with CodeMirror's re-parse,
1.35 ms (median of 21; max 2.5 ms); a cursor move across the note 0.07 ms.

## Parsing ahead (P5-09d)

`parse.ts` adds `parseAhead` to `livePreview()`: a view plugin that parses the note ahead of
the viewport with `ensureSyntaxTree`, 3 ms at a time, each slice its own task
(`scheduler.postTask` at background priority where the browser has it, so rendering and
input go first; `setTimeout` elsewhere). When a stage is parsed it hands the tree to the
editor with an empty transaction, as CodeMirror's `forceParsing` does. The stages end
20,000, 100,000 and 1,000,000 characters past the viewport: the lines in view get their
block widgets soon, CodeMirror's own parser, which goes 100,000 characters ahead, finds
its work done, and a scroll through any usual note never reaches unparsed text.

`requestIdleCallback` was tried first: when the page is idle Chromium runs one callback per
50 ms idle period, so 3 ms slices parsed at 6 percent of the time, and longer ones would
block input for as long.

## How the next rows plug in

| Row | Renderers | Kind |
|---|---|---|
| P1-06b (done, see below) | headings, emphasis, strikethrough, highlight, inline code, links, list markers, quotes, task checkboxes, rules | inline |
| P1-06c (done, see below) | wikilinks, Markdown links to notes, embeds; embeds alone on a line are block widgets | inline, block |
| P1-06d | code blocks with highlighting, callouts (a `Blockquote` whose first line is `[!type]`) | block |
| P1-06e | inline math (inline); block math and Mermaid diagrams | inline, block |
| P1-06f | tables (done: see Tables below) | block |

A row that needs a node the Markdown grammar does not have yet (wikilinks, math,
highlights) adds a `@lezer/markdown` extension to the editor's `markdown()` config in
the same pull request, and registers renderers for its node names.

## Inline syntax (P1-06b)

What each renderer does. "Line" and "node" are the reveal rules above.

| Syntax | Off the cursor | Reveal |
|---|---|---|
| `# Heading`, setext | `#` marks hidden; the setext underline is shrunk and dimmed (a line break cannot be hidden) | line |
| `**b**`, `*i*`, `~~s~~`, `==h==` | marks hidden; highlight gets a background | node |
| `` `code` `` | backticks hidden, monospace on a tint, nothing inside is parsed | node |
| `[text](url "title")` | only the text, styled as a link | node |
| `<https://x>`, bare URLs, `www.` | styled as links; the `<>` hidden | node |
| `-`, `*`, `+` | a bullet (a different glyph for each of three levels) | line |
| `1.`, `1)` | tinted number | line |
| `- [ ]`, `- [x]` | a checkbox, no bullet; stays drawn on the cursor's line and opens only with the cursor between the brackets | never, with `touches` |
| `- [-]`, `- [>]` (other statuses) | the `[c]` as a tag, not a toggle | never |
| `>` | hidden; a bar per line and per nesting level | line, per `QuoteMark` |
| `---`, `***` | a rule; not on the first line (front matter) | line |

Decisions worth knowing:

- Reference links, shortcut references and wikilinks are not touched by the link renderer:
  it needs the `[`, `]`, `(` and `)` marks of an inline link.
- Ctrl or Cmd with a click opens a link whose URL is `http(s):`, `mailto:` or `tel:`. A
  plain click only moves the cursor, which opens the syntax. Other URLs (note paths,
  `javascript:`) are left to later rows. `linkOpener.open` is what a test replaces.
- Clicking a checkbox dispatches a change of one character (`input.toggle.task`), so undo,
  sync and saving see it like typing. The click does not move the cursor.
- A quote whose first line is `[!type]` is a callout: the quote renderers leave it alone for
  P1-06d.
- `==highlight==` is a Markdown extension (`syntax/highlight.ts`), added to the editor's
  `markdown()` config in `create.ts` and to the test helper `stateFrom`.

### Visual snapshots

`apps/web/e2e/live-preview-snapshots.mjs` loads two fixed notes into the app's editor and
screenshots them with the cursor away from the syntax and on it (11 scenes, one in the dark
theme). The viewport is 1000x900 at device scale factor 1, the light theme, DejaVu Sans and
DejaVu Sans Mono in place of the system fonts, no animation. The comparison is `pixelmatch`
(threshold 0.1) and fails above 0.2% of pixels different, which is below the effect of a
missing link underline and above anti-aliasing noise. It then clicks a checkbox and
Ctrl-clicks two links in the real page.

```
pnpm --filter web build && node e2e/live-preview-snapshots.mjs     # check
pnpm --filter web e2e:snapshots:update                             # rewrite the baselines (after a build)
```

A failing scene leaves `<scene>.actual.png` and `<scene>.diff.png` in
`e2e/snapshots/__failures__/` (ignored by git). Review the diff, and commit the new baselines
only when the change is intended. Baselines were made on Linux with DejaVu installed; on
another platform, regenerate them first.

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
(`tables/inline.ts`) is still local: P1-06c added the `WikiLink` node, but a table cell is
parsed by the table renderer, not by the grammar, so it keeps its own pattern; the cell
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

- Wrapped list items and quotes do not hang-indent, and nested lists have no indentation
  guides: the leading whitespace is real text in a proportional font, so a hanging indent
  would be approximate.
- An inline renderer cannot hide a line break; CodeMirror rejects that from a plugin. A
  node that needs it is a block renderer.
- Lezer reuses a block's subtree only when the parse can prove it unchanged; when it
  cannot (an edit that opens a code fence re-parses the rest of the note), the field
  re-renders every block after the edit, which is a full rebuild's cost.
- CodeMirror's own parser still runs: 100 ms after a change it takes one slice of up to
  100 ms if `parseAhead` has not yet reached 100,000 characters past the viewport. After
  loading the 10,000-line note, three tries showed no long task in the next 1.5 s; a main
  thread busy with other work during those 100 ms could still meet it once.
- Revealing syntax shifts text while a mouse drag is selecting, as it does in Obsidian.
- The end-to-end scripts reach the page's `EditorView` through `cmTile` on the content
  element, a CodeMirror internal (it is what `EditorView.findFromDOM` reads). A CodeMirror
  upgrade may need the scripts updated.

## Code blocks and callouts (P1-06d)

Files: `renderers/codeblocks.ts`, `renderers/callouts.ts`; both are block renderers with the
`lines` rule. Snapshot check: `apps/web/e2e/live-preview-blocks.mjs` against
`apps/web/e2e/snapshots/` (light and dark; a pixel differs past 24 per channel, the check
fails past 0.5% differing; `UPDATE_SNAPSHOTS=1` rewrites the baselines).

- Highlighting: `markdown({ codeLanguages: languages })` with `@codemirror/language-data`,
  whose packs load on first use; colours are in `codeHighlight` and use `light-dark()`.
- Away from the cursor the opening fence becomes a header (language label, copy button) and the
  closing fence collapses to a thin strip. With the cursor on any line of the block both
  fences show dimmed and the button stays. `mermaid`, `math`, `latex` and `tex` fences are
  left to the P1-06e renderers.
- Callouts: a `Blockquote` whose first line matches `> [!type]`, with the Obsidian types and
  aliases. Unknown types look like `note`. The first line becomes icon, title and chevron;
  body `>` marks are hidden; the raw text shows while the cursor is on any line.
- Fold state is the `+` / `-` character in the document. Clicking the chevron rewrites it.
  Obsidian keeps click state in the view only; writing it keeps the state across reloads and
  sync and the file stays valid Obsidian Markdown. A `-` callout hides its body with a
  zero-size replace across the line breaks (allowed from a state field).
- Limits: the title is plain text (no inline Markdown); callouts nested in callouts show the
  inner one as a quote.

## Math and diagrams (P1-06e)

| What | Where |
|---|---|
| The `InlineMath` and `BlockMath` Lezer Markdown extension | `apps/web/src/editor/math/syntax.ts` |
| KaTeX renderers (inline widget, block widget) | `apps/web/src/editor/livepreview/renderers/math.ts` |
| Mermaid renderer (Pele) and the SVG sanitizer | `apps/web/src/editor/livepreview/renderers/mermaid.ts` |
| Snapshot test, baselines | `apps/web/e2e/livepreview-math-mermaid.mjs`, `apps/web/e2e/snapshots/` |

**Math syntax** follows Obsidian. `$x$` and `$$x$$` inside a paragraph are `InlineMath`; a line that
starts with `$$` opens a `BlockMath` that ends at a line ending with `$$` (or is one line, `$$ x $$`).
The opening `$` must not be followed by a space, the closing `$` must not be preceded by a space or
followed by a digit, and single-dollar math holds no other unescaped `$`, so "$5 and $10" is text.
`\$` is an escape, and code never reaches the parser. An unclosed `$$` ends at the next blank line
and is shown as source. Inline math stays on one line. Block math and diagrams are rendered only at
the top level of the note, not inside quotes or lists.

**KaTeX** (`katex` 0.19.1) and its stylesheet are loaded with a dynamic import on the first formula
(a 259 kB chunk, 78 kB gzip, plus fonts), and the rendered HTML is cached by source. Bad LaTeX shows
KaTeX's red error text for that formula; nothing throws.

**Mermaid** is drawn with Pele, the `pele` npm package (MIT, no dependencies, Mermaid 12.1 syntax,
SVG with CSS variables for theming). It is a JavaScript package, so it runs in the web view, not in
the Rust core. The `pele` crate on crates.io is something else (a re-export of an unrelated
`mermaid-rust`), and is not used. `pele/lazy` loads one chunk per diagram type on demand (50 kB
shared, 4 to 45 kB per type, gzip 8 to 16 kB). The SVG is rebuilt from an allow-list of elements and
attributes before it enters the page (no scripts, handlers, links, `foreignObject`, `use`, images, or
`url()` to anything but a local `#id`). A diagram that does not parse shows Pele's message above its
source.

Both renderers show the source when the cursor is on any line of the block (reveal rule `lines`) or
inside the inline formula (`node`), and a click on the rendered widget puts the cursor there.

## Wikilinks and embeds (P1-06c)

### Syntax

`syntax/wikilink.ts` is a `@lezer/markdown` inline extension (`before: "Escape"`) that makes
`WikiLink` for `[[...]]` and `WikiEmbed` for `![[...]]`, each with `WikiLinkMark` children for
the brackets. A link is one line, closes at the first `]]`, and is not empty. `editor/links/parse.ts`
splits the inside into path, heading, block, alias and (for embeds) `|width` or `|WxH`.

### Drawing

| Renderer | Nodes | Kind | Draws |
|---|---|---|---|
| `wikilink` | `WikiLink` | inline | the alias, or the note name (`Note > Heading`); brackets hidden |
| `noteLink` | `Link` whose destination is a note of the vault | inline | the link text, styled as a wikilink |
| `embed` | `WikiEmbed` | inline | an image (`img.cm-lp-image`, with width and height), a chip for a note or a PDF |
| `embedBlock` | `Paragraph` that holds `![[` | block | a note embed alone on a line, a placeholder for a PDF |

Reveal is the usual `node` rule for the inline ones; the paragraph is revealed as a whole for
the block one. A link in `cm-lp-unresolved` is dashed; the others are plain links. Which is
which comes from the core, not from a guess: see below.

The block renderer asks for `Paragraph`, which is every paragraph, so the registry has a new
optional `select(node, doc)` that keeps only the paragraphs with `![[`. The text test runs on
the paragraph's own text, and a 10,000-line document stays inside the block-walk budget (a unit
test checks the number of nodes that reach `build`). An embed that shares its line with text, or
sits in a list or a quote, is drawn inline.

`revealDisabled` (a facet) turns the reveal rule off, for the read-only editor inside an embed.
`refreshLivePreview` (an effect) makes the decorations be built again when the core's answers
arrive; both are exported from `livepreview/index.ts`.

### Asking the core

`editor/links/host.ts` is the seam. The editor knows paths; a `LinkHost` (`resolve`, `suggest`,
`readText`, `readBytes`, `open`, `create`, `subscribe`) is what turns them into core calls.
`vault/session.ts` installs `coreLinkHost` (over `CoreClient`) when a vault opens and removes
it on close; `idForPath` answers are cached and dropped on structural events. With no host
(the sample vault) links are drawn as plain links and nothing is asked.

- **Resolution.** The `resolutions` state field holds the core's last answer per target.
  `linkResolver` (a view plugin) collects the targets, asks `resolveLinks` for the new ones
  200 ms after an edit, and for all of them 400 ms after a vault change. Links with a heading
  or a block are asked again after an edit of the note, because the answer depends on its text.
  The field comes before the block-decoration field in the extension list, so block widgets
  see an answer in the same transaction.
- **Following.** Ctrl or Cmd with a click, as for web links (a plain click puts the cursor in the
  link and shows its text). A resolved note opens in its tab at the heading or block (a link to
  the note itself scrolls; another note takes the reveal when its text has arrived, and an
  editor that is only an embedded copy never takes it). An unresolved link makes the note
  (`createNote`, empty) and opens it. Images and PDFs do not open: there is no tab for them yet.
- **Autocomplete.** After `[[` or `![[` the list is the core's (`suggestLinks`), shown by
  CodeMirror's `autocompletion` with its own filtering and sorting turned off. Notes show their
  path, aliases say `alias of path`, headings the level, block ids an excerpt. Picking writes the
  shortest form that resolves and closes the brackets (or moves past `]]` that is already there).

### Embeds

- A note embed draws a nested read-only `EditorView` with the same Live Preview extensions, from
  `readText` (properties stripped), cut to the heading section or block when the link has one.
  It reloads when the core says the embedded note changed. The nested editor has a link chain:
  a note that is already in the chain is drawn as an "Embeds itself" placeholder, and the depth
  is at most `MAX_EMBED_CHAIN` (3). Widgets keep their cleanup per DOM element, since
  CodeMirror keeps the old DOM of an equal widget and drops the widget object.
- An image embed reads `readBytes`, makes an object URL, and revokes it when the widget is
  destroyed. A missing image shows its name, dashed. `|300` sets the width, `|300x200` both.
- `![[file.pdf]]` is a placeholder with the file name; no viewer yet.

### Checks

- `syntax/wikilink.test.ts`, `editor/links/*.test.ts` and `renderers/wikilinks.test.ts` (parsing,
  the completion source, the resolver, following, nested embeds, the walk over 10,000 lines).
- `e2e/live-preview-snapshots.mjs` has four new scenes (`links-cursor-off`, `-dark`,
  `links-cursor-in-wikilink`, `links-cursor-on-embed`) with a stand-in host (the sample vault has no
  core), and Ctrl-click checks. `SNAPSHOT_FILTER=links-` runs only these; with `UPDATE_SNAPSHOTS=1`
  it rewrites only those baselines.
- `e2e/live-preview-links.mjs` makes a real vault: typing `[[` lists notes and aliases, `Note#`
  the headings, `Note#^` the block ids, `![[` the notes; picking writes the link; dashed links,
  Ctrl-click to a heading and to a new note, an embed with its text, and a note that embeds itself.
- `links/tests/editor.rs` and `link_queries_are_served_through_the_dispatcher` for the core.

### Decisions and limits

- Autocomplete and resolution are core queries only; the editor has no index of notes.
- Block ids are offered after `#^`, parsed from the note's text by the core.
- An empty query lists in path order; "recent first" needs a recents list the core does not
  have yet.
- Markdown images (`![alt](img.png)`) are still drawn as links; only `![[...]]` embeds are.
- `readBytes` is not on boundary B yet (see worker-protocol.md); native hosts will serve images
  through the attachment URL scheme.
- The editor reads two globals only for tests: `__robsidianTestLinkHost` (a stand-in host, as
  `TIMINGS_GLOBAL` does for timings).
