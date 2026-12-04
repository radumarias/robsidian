# Kanban format

How the core reads and edits a board in the Obsidian Kanban plugin's file format (row
P5-04). The code is `crates/core/src/kanban/mod.rs`. The check is
`crates/core/tests/kanban_fixture.rs` over the boards in `crates/core/tests/fixtures/kanban/`.

## Source followed

The plugin's source, `github.com/mgmeyers/obsidian-kanban` (now also at
`community-archive/obsidian-kanban`), read on 2026-12-04: `src/parsers/formats/list.ts`
(`boardToMd`, `laneToMd`, `archiveToMd`, `itemToMd`), `src/parsers/common.ts`
(`frontmatterKey`, `basicFrontmatter`, `completeString`, `archiveString`) and
`src/parsers/helpers/parser.ts` (`indentNewLines`, `dedentNewLines`, `parseLaneTitle`,
`addBlockId`, `removeBlockId`). The plugin's documentation site (`publish.obsidian.md/kanban`)
could not be read from the session beyond its front page. What the source files did not show
(the exact `settingsToCodeblock` output, the settings keys, how `checkChar` is chosen, the
date and time syntax) is written from the plugin's behaviour as known, and marked "assumed".

## The file

```
---

kanban-plugin: board

---

## Backlog

- [ ] A card [[Note]] @{2026-12-10} #tag
- [ ] A card with content ^blockid
    A second line, indented four spaces.
    
    - [ ] a nested item



## In progress (2)

- [ ] ...



## Done

**Complete**
- [x] ...



***

## Archive

- [x] ...

%% kanban:settings
```
{"kanban-plugin":"board"}
```
%%
```

| Part | Rule |
|---|---|
| Frontmatter | `kanban-plugin: board` marks the note as a board. The plugin writes the block with a blank line inside each fence. Older files have `basic`. The core accepts both, and any other value is not a board |
| Lane | A heading (the plugin writes `##`; any depth is read as a lane). The lane's cards are the top-level list items under it |
| Lane limit | `(n)` at the end of the heading text, read as `^(.*?)\s*\((\d+)\)$` |
| Complete lane | A line `**Complete**` straight after the heading (the plugin translates the word). Cards moved into the lane are checked |
| Card | A top-level list item. `- [ ]` or `- [x]` (any character in the brackets). The plugin writes the checkbox; a plain `- text` item is read as a card with no checkbox |
| Card content | Continuation lines are indented four spaces (or a tab). A blank line inside a card is written as a line of four spaces. Nested lists, code and links ride along unparsed |
| Block id | ` ^id` at the end of the card's first line, `[a-zA-Z0-9-]+`. The plugin keeps it apart from the text and writes it back |
| Dates and times | `@{date}` and `@@{time}` in the card's text. The triggers are the settings `date-trigger` and `time-trigger` (assumed keys), and the date text follows the `date-format` setting, so the core keeps it as a string. The `@[[2026-12-10]]` link form is not read |
| Archive | A thematic break (the plugin writes `***`), then `## Archive`, then cards. Without the break the heading is a lane |
| Settings | The last thing in the file: `%% kanban:settings`, a fence, one JSON object, a fence, `%%`. It holds the plugin's board settings (`kanban-plugin`, `list-collapse`, `date-trigger`, ... assumed). The core reads `date-trigger` and `time-trigger` and keeps the rest verbatim |
| Spacing | The plugin writes three blank lines after each lane's cards. The core reads any spacing, a file written by hand included, and writes none of its own beyond the lines it moves |

## Design

There is no serializer. A board is parsed into lanes and cards that each carry the byte
range they came from, and an operation returns `TextEdit`s (byte range and replacement, the
type P1-08a's link rewriting uses) against the text it parsed. So:

- Parse then write with no edits is the same bytes, by construction. `Board::render()` joins
  the parts back (the text before the first lane, each lane's span, the archive, the settings
  block) and a test checks it equals the input for every fixture.
- An edit changes only the lines it names. The plugin rewrites the whole file when it saves,
  so a board the plugin saved is in its own canonical form; a board edited here keeps its
  form, and the plugin reads it as it would a file edited by hand.
- The edits go through the same path as any text change: the vault applies them to the
  note's Yjs document, the editor and other devices converge on them, and a move in a
  note open in an editor is one undo step.

| Operation | Edits |
|---|---|
| `move_card(from_lane, card, to_lane, index)` | Remove the card's lines; insert them at the target. When the target lane has the `**Complete**` line, the check character becomes `x`; when the card leaves such a lane for one without it, it becomes a space (assumed: the plugin's behaviour) |
| `add_card(lane, index, text)` | Insert `- [ ] text` (`- [x]` in a Complete lane, assumed) with continuation lines indented |
| `edit_card(lane, card, text)` | Replace the text after the checkbox. The block id stays |
| `set_checked(lane, card, bool)` | Replace one character |
| `move_lane(from, to)` | Remove the lane's lines, blank lines after it included, and insert them at the target |

Indexes are positions after the move. A move to where the card already is gives no edits.
A file with `\r\n` gets `\r\n` in what is inserted. A file with no final line break gets one
only where a card or lane is inserted at its end.

## Not covered

- Creating a board, deleting a card or a lane, renaming a lane, archiving a card. Rows after
  this one add them when a view needs them.
- Cards in the archive are read, not edited.
- The settings block is never edited. Settings set in this app are a later row.
- A `<br>` in a card's text (the plugin's own single-line form of a line break) is kept as
  written, not read as a line break.
- Translated labels. `**Complete**` and `Archive` are the English ones the plugin writes by
  default. A board in another language reads with no Complete lane and no archive.

## The board view

Row P5-04b. Two requests of the worker protocol (`docs/design/worker-protocol.md`) put the
operations above in front of the web app, and `apps/web/src/kanban/` draws the board.

| Request | Does |
|---|---|
| `kanbanBoard { id }` | Reads the note as a board: lanes, cards (text, checkbox, date, time, tags), the archive's size and `rev`. `null` when the note has no `kanban-plugin` frontmatter |
| `kanbanEdit { id, rev, op }` | Makes one operation (`moveCard`, `addCard`, `editCard`, `setChecked`, `moveLane`) and answers with the board after it |

`rev` is the first bytes of the SHA-256 of the text the board was read from. An edit against
another `rev` fails with `conflict`/`boardChanged`, so a stale view never moves the wrong
card: the view reads the board again. The operation's `TextEdit`s are made on the note's Yjs
document in one local transaction (`vault/kanban.rs` calls `relink::apply_edits`, the path
link rewriting uses, and stores the commit like an editor's update). Open sessions on the note
get one update with origin `local`, the index and the file follow, and sync sees a normal edit.

The view opens for a note tab whose note is a board, with a toggle to the Markdown source (the
note's editor). It draws card text as text, never as HTML. Cards and lanes move by HTML5 drag
and drop; every move, check and added card is one `kanbanEdit`. Editing a card's text and
deleting or renaming lanes stay in the Markdown source until a later row.
