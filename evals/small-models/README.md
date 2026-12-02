# Small-model eval set

Cases for choosing and checking the on-device model (row P0-S7a). The benchmark harness
(P0-S7b), the typed-decision router evals (P3-05b) and the model backends (P3-02, P3-03)
run this set. It tests the three jobs the agent gives a 2B to 4B model:

| Category | Cases | What it tests |
|---|---|---|
| `typed_decision` | 38 | Answering one question about a given state with a typed value: yes or no, pick one from an enum, a count, a score on a stated scale, or a set of ids. The shape of the router's state-plus-question API. |
| `extraction` | 28 | Pulling fields out of a note or a short text into JSON: dates, people, tasks, properties, links, tags, numbers. Missing facts must come back as `null`. |
| `tool_call` | 27 | Choosing one vault tool and its arguments from a request, including three cases where an earlier call and its result are already in the conversation. |

Run `python3 evals/small-models/validate.py` after any change. It needs Python 3.9 or
later and nothing else.

## Files

| File | Holds |
|---|---|
| `notes/*.md` | Ten sample Obsidian notes: a project, a meeting, two people, a daily note, a reading list, a home project, a recipe, a trip and an inbox. Frontmatter, `[[wikilinks]]`, inline `#tags` and `- [ ]` tasks with `📅` dates. The folder is the vault the tool cases describe. |
| `tools.json` | The ten vault tools, each with a name, a description and a JSON Schema for its arguments. Every tool case offers all of them. |
| `cases.jsonl` | One case per line. |
| `validate.py` | The checks below, and `score_case(case, answer)`, the reference scorer. |

All cases are set on **Wednesday 2026-12-02**, with weeks starting on Monday. The system
message of each case says so, so relative dates ("yesterday", "this Friday") have one
answer.

## Case format

| Field | Meaning |
|---|---|
| `id` | `dec-NNN`, `ext-NNN` or `tool-NNN` |
| `category` | `typed_decision`, `extraction` or `tool_call` |
| `notes` | Note files the messages include |
| `messages` | The conversation to send: `role` is `system`, `user`, `assistant` or `tool`. An assistant turn that called a tool has `tool_calls: [{name, arguments}]`; a tool turn has `name` and `content`. |
| `schema` | Decisions and extraction: the JSON Schema of the answer |
| `tools` | Tool calls: names of the tools from `tools.json` to offer |
| `expected` | Decisions and extraction: the answer object. Tool calls: `{name, arguments}` of the first call the model should make |
| `scoring` | Optional rules that loosen the exact match (below) |
| `scoring_notes` | Why the expected answer is the only right one |

The harness replaces each `{{note:PATH}}` in a message with the exact contents of
`notes/PATH`. Nothing else in a message is a template.

The answer schema is also written into the last user message, so a model run without
constrained output sees it. Run decisions and extraction both with the schema enforced as
a grammar, where the backend supports it, and without, and report both. Pass the tools
to the model in its native tool-calling format.

## Scoring

Each case scores two things: whether the answer is **valid** and whether it is
**correct**. A case passes only when it is correct, and an invalid answer is never
correct. Report per category: valid rate, correct rate, and for decisions the correct
rate per answer type (boolean, enum, integer, set).

### Typed decisions and extraction

- **Valid**: the output parses as JSON and validates against `schema`. Schemas use a
  small subset of JSON Schema (`type`, `enum`, `properties`, `required`,
  `additionalProperties: false`, `items`, `minimum`, `maximum`, `minLength`, `minItems`,
  `maxItems`, `uniqueItems`, `pattern`, `format: date`), so every backend's grammar
  compiler can take it. `format: date` means `YYYY-MM-DD` and a real calendar date.
- **Correct**: the answer equals `expected` field by field. Objects must have the same
  keys, arrays the same length and order, numbers the same value (`7.5` and `7.50` are
  equal, `true` and `1` are not), `null` must be `null`. Strings are compared after
  Unicode NFC and trimming.
- `scoring.rules` maps JSON pointers to looser rules. `*` stands for any array index.

| Rule | Applies to | Two values match when |
|---|---|---|
| `exact` | strings | equal after NFC and trimming (the default) |
| `casefold` | strings | equal after NFC, case folding and collapsing whitespace |
| `text` | strings | equal after `casefold`, removing `[[` and `]]`, and turning every run of punctuation into one space. Used for free text copied from a note, so `Writes the currency review sheet.` matches `writes the currency review sheet` |
| `tag` | strings | equal after `casefold` and dropping a leading `#` |
| `unordered` | arrays | the same items in any order, each item compared with its own rules |

Extraction instructions ask the model to copy text as written, so `text` only forgives
case, punctuation and link brackets, never rewording.

### Tool calls

The answer is the model's first tool call, `{name, arguments}`.

- **Valid**: the name is one of the offered tools and the arguments validate against
  that tool's schema in `tools.json`.
- **Correct**: the name equals `expected.name`, and every argument in
  `expected.arguments` is present and matches under its rule in `scoring.args`
  (default `exact`). An argument the case does not expect is allowed only if the tool
  marks it optional and the case does not list it in `scoring.forbidden_args`, so a
  search with an extra `limit` still passes, but listing a folder when the user asked
  for the whole vault does not.

| Rule | Two values match when |
|---|---|
| `path` | equal after NFC, trimming, `\` to `/`, dropping a leading `./` or `/`, and adding `.md` if it is missing. Letter case counts |
| `folder` | equal after NFC, trimming and dropping leading and trailing `/` |
| `casefold`, `tag`, `exact` | as above |
| `numeric` | equal as numbers, so `1800` and `"1800"` both pass |
| `contains_all` | the argument, after `casefold`, contains every string in `values`, after `casefold`. Used for search queries, note content and task text, where wording is free but the key words are not |

A response with no tool call, or with text instead of a call, is invalid.

## What the validator checks

- Every line parses, has the fields of its category, and has a unique id that matches
  its category.
- Every `{{note:...}}` names a file in `notes/`, and the `notes` field lists exactly the
  notes the messages include.
- Schemas use only the supported keywords, and objects forbid extra properties.
- Each decision and extraction answer validates against its schema, and the schema is
  shown in the user message.
- Each tool case offers tools that exist, its expected arguments validate against the
  tool, and every earlier call in its history does too. A path the tool reads or writes
  exists in `notes/`; a path `create_note` writes does not. A `complete_task` text
  matches exactly one open task in its note.
- Every scoring rule is known and points at something in the expected answer.
- Each expected answer scores as valid and correct against itself.

It prints the number of cases per category and exits non-zero on any error.

## Adding a case

Edit `cases.jsonl` directly, one JSON object per line. Before adding one, check that a
careful person reading the same input could give no other answer: name the scale for a
score, list the candidates for a pick, give the date for anything relative, and write the
reason in `scoring_notes`. If a fact a case needs is not in the notes, add it to a note
and re-run the validator, because other cases read the same notes.
