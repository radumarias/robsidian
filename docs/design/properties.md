# Properties: a typed editor and search by property

Row P5-05 ([#99](https://github.com/radumarias/robsidian/issues/99)). Status: built.

Done when: "Editing a property keeps the frontmatter valid."

Properties are the YAML block at the top of a note. This row adds three things, all on the
device: the `prop` table of the index and `[property]` search in the query language
([query-language.md](query-language.md)), an edit request on the core, and a Properties
panel on the web. Notes stay plain `.md` files that open unchanged in Obsidian.

## Types

Obsidian has these types (help.obsidian.md/properties, read on 4 December 2026): Text, List,
Number, Checkbox, Date, Date & time (and Tags, a list). A date is `2020-08-21`, a date and
time `2020-08-21T10:30:00`, a list is a hyphen per item.

The type is not in the note. Obsidian keeps it per property name in a file under `.obsidian/`
(not named on the help page), which this core does not read: the vault holds notes as
documents and does not expose dot folders. So **the type is inferred from the value**
(`properties::kind_of`):

| Value | Type |
|---|---|
| `true`, `false` | Checkbox |
| a number | Number |
| a list of scalars | List |
| a string `YYYY-MM-DD` | Date |
| a string `YYYY-MM-DDTHH:MM`, seconds optional | Date & time |
| any other string, or an empty value | Text |
| a mapping, or a list holding a list or mapping | Object: shown, renamed, deleted; never set |

An empty property cannot remember a type, so it reads as Text until it has a value. Reading
`.obsidian/types.json` is left for a later row; it would only change which type an empty or
ambiguous value shows.

**Changing the type** converts the value (`PropertyOp::SetType`): a number to text is
`"4"`, text to a number parses it (an error if it is not one), a list to text joins the items
with `, `, anything to a list is a list of one, a date and time to a date drops the time.
A value with no form in the new type is refused with `badPropertyEdit`.

## The edit

`PropertyOp` is `set`, `rename`, `delete` or `setType`, sent as the request `propertyEdit`
(reply `noteProperties`, as for the read `properties`). The core turns it into text edits
(`properties::edit`) and makes them on the note's Yjs document in one local transaction,
through `relink::apply_edits` and `ops::commit_local`, as Kanban edits are. Open sessions,
the index, the file and sync see a normal edit; one undo step undoes it.

**Only the property's own lines change.**

| Op | Text edit |
|---|---|
| `set`, property there | Its lines (the key line and the lines of its value, without trailing comments and blank lines) are replaced. The key is kept as written; a comment after the value on the key line is kept; a list keeps its style (flow `[a, b]` or block, with the indent it had) |
| `set`, property new | Lines are added before the closing `---`; a note with no block gets `---`, the lines and `---` at the top (after a BOM) |
| `rename` | Only the key's characters change, quoted when they must be |
| `delete` | Its lines go. Deleting the last one leaves `---` and `---` |
| `setType` | As `set` with the converted value |

Everything else stays byte for byte: key order, comments, blank lines, quoting of other
values, line endings (new lines use the block's, `\r\n` or `\n`). A string is written plain
when YAML reads it back as the same string, and in double quotes when not (`"true"`, `"12"`,
`"[[Note]]"`, `"a: b"`, `yes` and its kin).

**The check.** Before an edit is returned it is applied to the text and the result is read
again with the YAML parser: it must be valid, with the old properties, in the old order, with
the op made, and no other change. The scanner that finds a property's lines is checked the
same way first (the keys it finds must be the parser's keys, in order), so a frontmatter it
does not understand (a complex key, an alias) is refused with `badPropertyEdit` instead of
being rewritten wrongly. A frontmatter that is not valid YAML is refused too; the panel shows
the parser's message.

The tests (`crates/core/src/properties/tests.rs`): fixture cases for quoted strings, lists in
flow and block style, comments, CRLF, empty frontmatter, no frontmatter, block scalars and the
sample vault's Properties Showcase; and a property test that runs random sequences of edits
(set, rename, delete, change of type, with strings full of YAML's special characters) on random
frontmatter, and after each edit checks that it parses as YAML, that the keys and values are
the model's, and that the text before and after the edited property is byte-identical.

## The index and search

`prop` has one row per scalar and one per item of a list (`schema.rs`):

| Column | Holds |
|---|---|
| `note`, `name`, `key` | The note, the key as written, and its fold (`text_key`) |
| `kind` | 0 empty (a null, or an empty list), 1 checkbox, 2 number, 3 text, 4 object |
| `value`, `vkey` | The value as text, and loose (no case, no diacritics) |
| `num` | The value as a number, for kind 2 |

A frontmatter that does not parse gives no rows. The schema version is 2: a persisted index of
version 1 is dropped and rebuilt (it is derived data, `schema.rs`).

| Query | Meaning |
|---|---|
| `[p]` | The note has `p`, empty or not |
| `[p:null]` | `p` is there and empty |
| `[p:<5]`, `[p:>5]` | A number below or above; for a non-number (`<2026-12-01`) a text below or above, loose, so dates compare |
| `[p:word]`, `[p:"two words"]` | A value (or an item of a list) that holds it, loose |
| `[p:a OR b]`, `[p:a -b]`, `[p:/re/]` | The same, joined as in the query; a regex runs on the values as written |

A value test also needs the property: `[status:-draft]` is the notes that have `status` and no
value holding `draft`. A value is matched as a substring, as Obsidian's search matches text.
`block:` is still `unsupported`. Fixture: `fixtures/vaults/query-props` and the
`property_queries` of `expected-query-language.json` (27 queries, run on three storage
backends).

## The panel

A Properties panel in the right sidebar (`PropertiesPanel.tsx`, model in
`propertiesModel.ts`): for the active note, a typed input per property (text, number,
checkbox, date, date and time, a list with an input per item), a type menu, rename, delete and
an add row. A change is committed when the input loses focus (or at once for a checkbox and a
picker) and is one `propertyEdit`. The panel reads again on `IndexUpdated`, so edits made in the
editor show.
