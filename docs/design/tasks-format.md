# Tasks format

How the core reads the Obsidian Tasks plugin format (row P5-03a). The code is
`crates/core/src/markdown/tasks.rs`. The check is `crates/core/tests/tasks_fixture.rs`.

## Source followed

The Tasks plugin docs at `publish.obsidian.md/tasks`, read on 2026-12-04. These pages:
Tasks Emoji Format, Dataview Format, Recurring Tasks, Statuses, Global Filter.

The docs name changes up to Tasks 8.7.0. A release listing read the same day showed 8.4.0,
so the listing may be out of date. The GitHub repo `obsidian-tasks-group/obsidian-tasks` could
not be read from the session. The rules below that the docs do not state are written from
the plugin's behaviour as known, and are marked "assumed".

## What is read

| Field | Emoji | Dataview | Value |
|---|---|---|---|
| created | `➕` | `created::` | date |
| start | `🛫` | `start::` | date |
| scheduled | `⏳` `⌛` | `scheduled::` | date |
| due | `📅` `📆` `🗓` | `due::` | date |
| done | `✅` | `completion::` | date |
| cancelled | `❌` | `cancelled::` | date |
| priority | `🔺` `⏫` `🔼` `🔽` `⏬` | `priority::` | `highest` `high` `medium` `low` `lowest` |
| recurrence | `🔁` | `repeat::` | rule text |
| on completion | `🏁` | `onCompletion::` | `keep` or `delete` |
| id | `🆔` | `id::` | letters, digits, `-`, `_` |
| depends on | `⛔` | `dependsOn::` | ids separated by commas |

No priority means normal. Dataview fields are `[key:: value]` or `(key:: value)`.

## Rules

- Fields are read from the end of the task text, in any order. The rest is the description.
- Hashtags at the end are set aside while the fields before them are read. They go back
  after the description.
- The plugin reads one format at a time, chosen in its settings. The core reads both on
  every line, because a vault may hold both.
- A date is `YYYY-MM-DD` and must exist on the calendar. Anything else stays in the
  description. (Assumed: the plugin may keep an invalid date as a field.)
- The recurrence rule is the text as written, up to letters, digits, commas, spaces and
  `!`. It is not checked and not expanded.
- If a field is written twice, the one nearest the description wins. (Assumed.)
- A line is read in at most 20 passes. (Assumed.)
- Status: a space is to do, `x` or `X` is done, `/` is in progress, `-` is cancelled.
  Any other character is to do.
- A subtask is a task inside another task's list item. Its `parent` is the nearest
  enclosing task. A plain list item between them does not break the link.

## Not covered

- The global filter. A line is a task when it is a checklist item.
- Custom statuses other than the defaults.
- Expanding recurrence, and any date maths. This row only reads.
- Fields in the middle of a line, or in frontmatter.

## Shape for later rows

`parse_tasks(source)` returns `Vec<ParsedTask>` in source order. Each has the fields above
as flat names, plus `text` (the line as written), `depth`, `parent` (an index into the same
list) and `span`. Dates are strings, so they sort as dates. The task views (P5-03b) filter
on this list. The agent tools (P5-08) return it. A move or an edit is a text edit at
`span`, which this row does not do.
