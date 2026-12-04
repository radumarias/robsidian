# The query language: Obsidian's search operators on the index

Row: P5-01a ([#92](https://github.com/radumarias/robsidian/issues/92)). Status: built.
The parser is P5-01b's, the planner and executor P5-01c's; what P5-01c decided along the
way is in [As built](#as-built-p5-01c).

Done when: "Design merged with twenty example queries and their plans." The examples are
in [Twenty examples](#twenty-examples).

This note defines the language of the search panel, of `query` code blocks in notes
(P5-02) and of the agent's query tool (P5-08). One parser and one executor serve all
three. They run in the core, on the device, over the vault index of
[index.md](index.md). Nothing leaves the device.

| Row | Builds |
|---|---|
| P5-01b | The parser with `chumsky`: the [grammar](#grammar), the [AST](#ast), the [scope checks](#what-each-operator-may-hold) and the [errors](#errors-and-their-positions) |
| P5-01c | The planner and executor: [the plan](#the-plan), [case rules](#case-rules), [limits](#limits) |
| P5-02 | Live `query` blocks: the same query text, results by path |
| P5-05 | Search by property: the `prop` table and the plan of `[property]` ([sketch](#property-search-is-p5-05s)) |
| P5-08 | The agent's query tool: the same query text, errors it can read |

## Decisions in one list

1. **Obsidian's syntax, as its help page documents it** (help.obsidian.md, "Search", read
   on 4 December 2026). Words, `"phrases"`, `/regex/`, `OR`, `-`, parentheses, the
   operators and `[property]`.
2. **Words keep P1-04b's meaning.** A word matches the start of a word in the note's name
   or text. Case and diacritics do not matter. The 23 search queries of
   `fixtures/vaults/expected-queries.json` give the same notes through the new executor.
3. **Every v1 operator is planned onto tables that exist today.** `[property]` and `block:`
   parse, and the executor answers them with an `unsupported` error. P5-05 adds property
   search. `block:` has no row yet (see [Open questions](#open-questions)).
4. **Two phases.** SQL first: the index answers what it can answer exactly, and gives a
   superset of candidates for the rest. Rust second: it checks each candidate for what
   SQL cannot answer (regex, exact case, file names, lines, sections, tasks).
5. **One tokenizer.** Words inside `line:`, `section:` and `task:` are matched by FTS5
   with the same tokenizer as the index, in a temporary table of the candidate's units.
   No word matching is written again in Rust.
6. **User text never becomes FTS5 or SQL syntax.** It reaches FTS5 only inside a quoted
   string, and SQL only as a bound parameter.
7. **Errors carry positions** in UTF-16 code units, as every position on the API does.
8. **Limits are counted, not timed**, so the same query on the same index always gives
   the same answer.

## Operators in v1 and left out

| Syntax | v1 | Why |
|---|---|---|
| `word`, two words (and) | yes | FTS5 on `fts`, as P1-04b |
| `"quoted phrase"`, with `\"` inside | yes | FTS5 phrase |
| `OR` | yes | FTS5 `OR`, or SQL `OR` |
| `-term`, `-(group)`, `-operator:...` | yes | FTS5 `NOT`, or SQL `NOT` |
| `( ... )` | yes | Grouping |
| `/regex/` | yes | Rust `regex`, after the other terms narrow the candidates |
| `file:` | yes | Rust, on the rows of `file` |
| `path:` | yes | Rust, on the rows of `file` |
| `content:` | yes | FTS5 on the `body` column only |
| `tag:` | yes | The `tag` table, children included |
| `line:` | yes | Units: the lines of the candidate's text |
| `section:` | yes | Units: the text between headings, cut at `heading.line` |
| `task:`, `task-todo:`, `task-done:` | yes | Units: the `task` rows, by `checked` |
| `match-case:`, `ignore-case:` | yes | Case-sensitive check in Rust; `ignore-case:` undoes the panel's Match case |
| `[property]`, `[property:value]`, `[p:null]`, `[p:<5]`, `[p:>5]` | parsed, not run | The index has no property rows. index.md: "Rows the row did not ask for and P0-04 already parses (block ids, callouts, all properties) are not indexed yet; a later row adds a table when a query needs it." P5-05 is that row |
| `block:` | parsed, not run | It needs the note cut into Markdown blocks. The index has no block rows, P0-04's parser returns none, and Obsidian's help does not say where a block ends. It fits the unit design later, as one more unit kind |
| Sort by modified or created time | no | The index holds no times |
| Search in canvases | no | The index has no canvas text (canvas is phase 7) |
| "Explain search term" | no | Not asked for. The AST is enough to write one later |

## Where it differs from Obsidian

| Obsidian | Here | Why |
|---|---|---|
| A word matches anywhere: `ork` finds `work` | A word matches the start of a word: `wor` finds `work`, `ork` does not. Write `/ork/` for a substring | The full-text index works on words. A substring index for all text (trigram) was measured and rejected in P1-04a: 4.8 times slower to build, 2.5 times larger |
| Case is ignored by default | Case and diacritics are ignored: `cafe` finds `Café` | P1-04a's tokenizer, `unicode61 remove_diacritics 2` |
| Plain words also match the folder path ("you can only search the paths and filenames of notes") | Plain words match the note's name and text. The folder is searched with `path:` | `fts.title` holds the name only |
| Regular expressions are JavaScript's | They are Rust's `regex`: no look-around, no back-references; `\d`, `\w` and `\b` are Unicode-aware. Unsupported syntax is an error with its position | `regex` runs in linear time on any input, natively and on Wasm |
| `task:` matches within the whole task block | It matches the first line of the task, `task.text` | That is what the index holds |
| Words in Chinese, Japanese, Korean and similar scripts | Matched as substrings in the text; not in the file name | P1-04a: `fts_cjk` holds the runs of the text only. `file:` finds them in names |

## Grammar

ISO EBNF over characters. `? ... ?` is a special sequence described in words.

```ebnf
query       = ws , [ or_expr ] , ws ;
or_expr     = and_expr , { ws1 , "OR" , ws1 , and_expr } ;
and_expr    = unary , { ws , unary } ;
unary       = [ "-" ] , primary ;
primary     = group | operator | property | regex | phrase | word ;

group       = "(" , ws , or_expr , ws , ")" ;
operator    = op_name , ":" , op_value ;
op_name     = "file" | "path" | "content" | "tag" | "line" | "block" | "section"
            | "task" | "task-todo" | "task-done" | "match-case" | "ignore-case" ;
op_value    = group | regex | phrase | word ;

property    = "[" , ws , prop_name , ws , [ ":" , ws , prop_value , ws ] , "]" ;
prop_name   = phrase | prop_word ;
prop_value  = "null" | ( "<" | ">" ) , ws , prop_word | prop_expr ;
prop_expr   = ? or_expr, in which a word also stops at "]" and no property is allowed ? ;
prop_word   = prop_char , { prop_char } ;
prop_char   = char - ( white | '"' | "(" | ")" | "[" | "]" | ":" ) ;

regex       = "/" , { "\" , char | char - ( "/" | "\" ) } , "/" ;
phrase      = '"' , { "\" , char | char - ( '"' | "\" ) } , '"' ;
word        = word_start , { word_char } ;
word_char   = char - ( white | '"' | "(" | ")" ) ;
word_start  = word_char - ( "-" | "/" | "[" ) | "[[" ;

ws          = { white } ;
ws1         = white , ws ;
white       = ? a character with the Unicode White_Space property ? ;
char        = ? any Unicode scalar value ? ;
```

Rules the EBNF does not show:

1. **`OR` is a keyword only as a whole word in capitals.** `or`, `Or`, `ORegon` and
   `"OR"` are text.
2. **An operator needs its name in lower case, then `:`, then its value, with no space.**
   A name that is not in `op_name` makes the whole thing a word: `http://x`, `12:30` and
   `foo:bar` are words. `File:x` is a word too.
3. **`-` negates only at the start of a term.** `e-mail` is one word. A `-` followed by
   white space, `)` or the end is the word `-`, which has no word character and is dropped
   (rule 6).
4. **`/` at the start of a term opens a regex.** It ends at the next `/` that is not
   escaped. `\/` is a slash inside it; any other `\x` is passed to the regex as written.
5. **In a phrase, `\"` is a quote and `\\` a backslash.** Any other `\x` stays as written.
6. **A word or phrase with no word character is dropped** by the planner, as P1-04b does.
   A word character is a letter or a digit (`char::is_alphanumeric`), or a character of a
   script written without spaces (`cjk::unsegmented`). A query left with nothing finds
   nothing; it is not an error. So ` - & "" ` finds nothing, as in P1-04b's fixture.
7. **`[[` starts a word**, not a property: searching `[[Welcome]]` searches the word.

Precedence, from tightest:

| Binds | Syntax | Example | Means |
|---|---|---|---|
| 1 | `-` | `-a b` | `(NOT a) AND b` |
| 2 | white space (and) | `a b OR c d` | `(a AND b) OR (c AND d)` |
| 3 | `OR` | `a OR b c` | `a OR (b AND c)` |

`a b` and `a(b)` are both an and: a word stops at `(`, `)` and `"`.

## AST

Spans are byte ranges into the query text. The API turns them into UTF-16 positions.

```rust
/// A parsed query. `root` is `None` when the text holds only white space.
pub struct Query {
    pub root: Option<Node>,
}

pub struct Node {
    pub expr: Expr,
    /// Where the node is in the query text, in bytes.
    pub span: Range<usize>,
}

pub enum Expr {
    /// Two or more, flattened: `a b c` is one `And` of three.
    And(Vec<Node>),
    /// Two or more, flattened.
    Or(Vec<Node>),
    Not(Box<Node>),
    Term(Term),
    /// `file:x`, `line:(a b)`, `match-case:X`.
    Op { op: Op, op_span: Range<usize>, arg: Box<Node> },
    /// `[name]` or `[name:value]`.
    Property { name: String, value: Option<PropValue> },
}

pub enum Term {
    /// As written, without the escapes. A `tag:` word keeps its `#` here.
    Word(String),
    /// The text between the quotes, escapes resolved.
    Phrase(String),
    /// The pattern between the slashes, `\/` turned into `/`.
    Regex(String),
}

pub enum Op {
    File, Path, Content, Tag, Line, Block, Section,
    Task, TaskTodo, TaskDone, MatchCase, IgnoreCase,
}

pub enum PropValue {
    /// `[p:null]`
    Null,
    /// `[p:<5]`, `[p:>5]`: the text after the sign, compared by P5-05.
    Less(String),
    Greater(String),
    /// Any other value: words, phrases, regex, `OR`, groups.
    Match(Box<Node>),
}
```

The parser keeps the query as written. The planner drops wordless terms (rule 6), folds
`Not(Not(x))` from `-(-x)` into `x`, and pushes `match-case:` and `ignore-case:` down to
the terms under them. The AST derives `Debug`, `Clone`, `PartialEq` and `Serialize`, so
P5-01b can snapshot it and P5-08 can log it.

The examples below write the AST without spans:
`And[Word("meeting"), Not(Word("work"))]` stands for
`Expr::And(vec![Term(Word("meeting")), Not(Term(Word("work")))])`.

## What each operator may hold

The parser accepts any `op_value`. The checks below run on the AST in P5-01b, and a
breach is a `notAllowedHere` error at the inner operator's name.

| Scope | May hold | A word means |
|---|---|---|
| The query, a group, `-` | Everything | Start of a word in the name or text |
| `content:` | Terms, `OR`, `-`, groups, `match-case:`, `ignore-case:` | Start of a word in the text |
| `file:`, `path:` | Terms, `OR`, `-`, groups, `match-case:`, `ignore-case:` | A substring of the file name (with its extension) or of the path |
| `tag:` | Words, `OR`, `-`, groups | A tag, `#` optional; its children count too. A phrase or regex is `badTag` |
| `line:`, `section:`, `block:`, `task:`, `task-todo:`, `task-done:` | Terms, `OR`, `-`, groups, `match-case:`, `ignore-case:` | Start of a word in that line, section or task |
| `match-case:`, `ignore-case:` | Terms, `OR`, `-`, groups | What it means in the scope around it |
| `[name:value]` | Terms, `OR`, `-`, groups (P5-05) | P5-05 |

So `line:(file:x)`, `content:(tag:#a)` and `task:(line:x)` are errors. `file:(a OR b)`,
`tag:(#a OR #b)` and `line:(match-case:Ada -draft)` are not.

## The plan

### The index it reads

Every name below is in `crates/core/src/index/schema.rs`:

| Table | Columns used | For |
|---|---|---|
| `file` | `id`, `file_id`, `path`, `name`, `hash` | Every result. `hash IS NOT NULL` marks a note with text |
| `fts` (FTS5, `unicode61 remove_diacritics 2`) | `rowid` (= `file.id`), `title` (the name), `body` (the whole text) | Words and phrases, `content:`, rank, snippets, and the text for checks |
| `fts_cjk` (FTS5, `trigram`) | `rowid` (= `file.id`), `text` (the runs without spaces) | Words in scripts written without spaces |
| `tag` | `note`, `key` | `tag:` |
| `heading` | `note`, `line`, `start` | `section:` |
| `task` | `note`, `checked`, `text`, `start` | `task:`, `task-todo:`, `task-done:` |

One table is added, per connection and never stored: the units of `line:`, `section:`
and `task:`.

```sql
CREATE VIRTUAL TABLE IF NOT EXISTS temp.q_unit USING fts5 (
  text,
  tokenize = 'unicode61 remove_diacritics 2'
);
```

It is filled for one candidate at a time and emptied after. It is queried by its bare
name (`q_unit MATCH ?`); SQLite rejects `temp.q_unit MATCH ?`. The index's connection is
one connection behind a mutex (`Index::read`), so no two queries share it. A persisted
index (P2-05) is unaffected: `temp` is never written to the file.

Checks read a note's text from `fts.body` (`SELECT body FROM fts WHERE rowid = ?1`),
never from the vault. The text then matches the index rows exactly, and a query loads no
document.

### Leaves

The planner turns each term and operator into a leaf. A leaf is **exact** when SQL
answers it, and **checked** when Rust must look at the candidate.

| Leaf | From | Exact? | SQL (on `file f`) | Rust check |
|---|---|---|---|---|
| Full text | A word or phrase in the query or `content:`, case ignored | yes | `f.id IN (SELECT rowid FROM fts WHERE fts MATCH ?)` | |
| Run without spaces, 3 characters or more | Part of a word or phrase | yes | `f.id IN (SELECT rowid FROM fts_cjk WHERE fts_cjk MATCH ?)` | |
| Run without spaces, 1 or 2 characters | Part of a word or phrase | yes | `f.id IN (SELECT rowid FROM fts_cjk WHERE text LIKE ? ESCAPE '\')` | |
| Tag | A word in `tag:` | yes | `f.id IN (SELECT note FROM tag WHERE key = ? OR (key >= ? AND key < ?))` | |
| Exact case | A word or phrase under match-case | no | candidates: its full-text leaf | A case-sensitive regex on the name and text |
| Regex | `/.../` in the query or `content:` | no | candidates: none (`TRUE`) | The regex on the name and text |
| Name | Anything in `file:` or `path:` | no | candidates: none (`TRUE`) | On the file name or `f.path` |
| Unit | `line:`, `section:`, `task:`, `task-todo:`, `task-done:` | no | candidates: the lifted argument (below) | The argument on each unit |

The tag parameters are those of P1-04b's `files_with_tag`: `tag_key` of the word without
its `#`, then `key/` and `key0`, so `tag:#work` finds `#work` and `#work/urgent` but not
`#myjob/work`. Tags from the `tags` property count, since they are `tag` rows too.

### Words, phrases and runs without spaces

As P1-04b's `parse_query`, a word or phrase is split into runs of `cjk::unsegmented`
characters and the rest:

| Part | FTS5 text | Example |
|---|---|---|
| A word's other run | `"run" *`: each token, the last one as a prefix | `meeting` gives `"meeting" *`; `e-mail` gives `"e-mail" *`, tokens `e` and `mail*` |
| A phrase's other runs | `"runs"`, no prefix | `"release plan"` gives `"release plan"` |
| A run without spaces | to `fts_cjk`: `"run"` from 3 characters, `%run%` below | `ノート` gives `"ノート"`; `用事` gives `%用事%` |

The parts of one word are joined by and, as in P1-04b: `ノートwelcome` needs both.

The scope sets the columns. In the query, FTS5's default is both `title` and `body`.
In `content:` the planner writes the column filter `body : ( ... )`.

### Escaping

1. **SQL.** The SQL text is made by the planner only, from fixed fragments. Every value
   from the query is a bound parameter. Table and column names are constants.
2. **FTS5.** User text appears only inside an FTS5 string: `"`, the text with each `"`
   doubled, `"`. The planner alone adds `*`, `AND`, `OR`, `NOT`, parentheses and
   `body :`. So user text such as `NEAR(a b)`, `title:x`, `^a`, `a*`, `AND` or `"` is
   inside a string, where FTS5 reads only tokens. Checked on SQLite 3.53:
   `"say ""hi"""` is a phrase; `"OR" *` finds the word `or`; `""` and `"&" *` match
   nothing and raise no error.
3. **`LIKE`.** `%`, `_` and `\` in the run are escaped with `\`, and the clause says
   `ESCAPE '\'`. A run of `cjk::unsegmented` characters never holds them; the escape is
   kept so the rule does not depend on that.
4. **Regex.** A user's pattern goes only to `regex::RegexBuilder`. Literal text placed in
   a pattern (exact case) goes through `regex::escape`.
5. **The unit table.** Unit text is inserted as a bound parameter.

P5-01c adds a property test: for any query string, every MATCH string the planner makes is
accepted by FTS5 (no `fts5: syntax error`), and every SQL statement prepares.

### And, or, not

**In FTS5.** A subtree whose leaves are all full-text leaves of one scope becomes one
FTS5 expression. The planner writes every group in parentheses:

| AST | FTS5 |
|---|---|
| `And[a, b]` | `(a) AND (b)` |
| `Or[a, b]` | `(a) OR (b)` |
| `And[a, Not(b), Not(c)]` | `(a) NOT (b) NOT (c)` |

FTS5's `NOT` needs something on its left. A `Not` with no positive full-text sibling in
its `And` (as in `-work` alone, or `a OR -b`) is not written in FTS5. It goes to SQL.

**In SQL.** Leaves are `f.id IN (...)` conditions on `file f`, combined with SQL's `AND`,
`OR` and `NOT`. `NOT IN` is safe here: `fts.rowid` and every `note` column are
`NOT NULL`.

**Which files can be results.** A file with no text (an attachment, or a note held as
bytes) has no `fts` row, so every text leaf is false for it. Such files are results only
through `file:` and `path:`:

- When a `file:` or `path:` leaf stands under an even number of `Not`s, every `file` row
  is a candidate.
- Otherwise only notes with text are: `f.hash IS NOT NULL`.

So `file:.png` lists images, and `-work` lists notes only.

**With checked leaves.** SQL cannot negate a superset. The planner computes two SQL
conditions for each node: `may`, true for every file that can match, and `must`, true
only for files that surely match.

| Node | may | must |
|---|---|---|
| Exact leaf | its SQL | its SQL |
| Checked leaf | its candidates (`TRUE` when it has none) | `FALSE` |
| `And[a, b]` | `may(a) AND may(b)` | `must(a) AND must(b)` |
| `Or[a, b]` | `may(a) OR may(b)` | `must(a) OR must(b)` |
| `Not(a)` | `NOT must(a)` | `NOT may(a)` |

Constants are folded. SQL selects the files where `may(root)` holds. When the query has
no checked leaf, `may` and `must` are the same and SQL's answer is final.

**The candidates of a unit.** A unit is part of the note's text, so a word in a unit is
in `fts.body`. The argument is lifted to the note with each word as a `body :` full-text
leaf and each `Not` as `TRUE` (a word may be absent from one line and present in
another). `task:` adds `f.id IN (SELECT note FROM task)`; `task-todo:` adds
`... WHERE checked = 0`, and `task-done:` `... WHERE checked = 1`. `task.checked` is 1 for
any status but a space, which is how Obsidian ticks a box.

### Three shapes of SQL

**A, full text only.** When the root is one FTS5 expression, perhaps and-ed with runs
without spaces, the query is P1-04b's:

```sql
SELECT f.file_id, f.path, f.name, snippet(fts, 1, char(1), char(2), '…', 24)
FROM fts JOIN file f ON f.id = fts.rowid
WHERE fts MATCH ?1 [AND f.id IN (SELECT rowid FROM fts_cjk WHERE ...)]
ORDER BY bm25(fts, 5.0, 1.0), f.path
LIMIT ?n
```

**B, exact.** Any other query with no checked leaf:

```sql
SELECT f.file_id, f.path, f.name
FROM file f
WHERE f.hash IS NOT NULL AND <may(root)>
ORDER BY f.path
LIMIT ?n
```

When the root is an `And` with positive full-text children, B drives from `fts` instead:
those children become the `fts MATCH`, the others stay `AND` conditions, and the order is
`bm25(fts, 5.0, 1.0), f.path` as in A.

**C, with checks.** As A or B, with no `LIMIT`, `f.id` selected, and one column per
exact leaf and per unit candidate condition that the check needs (`AS l1`, `AS p1`, ...).
Rust then walks the rows in order:

1. Evaluate the root, cheapest first: the columns, then the name checks, then checks
   that need the text. Read the text only when a check needs it.
2. A unit check first looks at its candidate column. When it is false, the unit is
   false, with no text read.
3. Stop at `limit` hits or at a [budget](#limits).

### Checks in Rust

**Names.** `file:` matches the file name with its extension (the last segment of
`f.path`); `path:` matches `f.path`. A word or phrase matches as a substring, after both
sides are made loose: NFD, combining marks removed (`unicode_normalization::char::is_combining_mark`),
lower case, NFC. So `file:cafe` finds `Ünïcode Café.md`, and `file:2026-12` finds
`2026-12-01.md`. A regex runs on the name or path as written.

**Exact case.** `match-case:Word` becomes the regex `\b` + `regex::escape("Word")`,
case-sensitive. A phrase's words are joined by `\s+`. A part without word character at
its start drops the `\b`. It is run on `f.name` and on the text (`body` only, under
`content:`), or on the unit's text. Runs without spaces are matched as substrings: they
have no case.

**Units.** For one candidate, the units are:

| Operator | Units |
|---|---|
| `line:` | The lines of `fts.body`, split at `\n`, a final `\r` removed |
| `section:` | Lines from 1 up to the first heading's line, then from each heading's line up to the next one's, from `SELECT line FROM heading WHERE note = ?1 ORDER BY start`. A section holds its heading line. Every heading level cuts |
| `task:` | `SELECT text FROM task WHERE note = ?1 ORDER BY start` |
| `task-todo:` | the same, `AND checked = 0` |
| `task-done:` | the same, `AND checked = 1` |

The steps:

1. `DELETE FROM q_unit`, then `INSERT INTO q_unit (rowid, text) VALUES (?1, ?2)` for each
   unit, numbered from 1.
2. Each full-text leaf of the argument (or each merged FTS5 expression) runs once:
   `SELECT rowid FROM q_unit WHERE q_unit MATCH ?1`. Runs without spaces, regexes and
   exact case are checked in Rust on the unit's text.
3. The argument is evaluated per unit with those sets. The operator holds when one unit
   matches.

The rows are inserted only for candidates whose candidate column holds, and only when the
argument has a full-text leaf.

### Regex

FTS5 has no regex, and a pattern gives no sound full-text candidates: `/ork/` must find
`work`, which the word index cannot. So a regex is a checked leaf with no candidates of
its own:

- **With other terms**, it is a post-filter over the candidates the other terms give:
  `meeting /v\d+/` reads only the notes that match `meeting`.
- **Alone, or under `OR`**, it is a scan of every note's text in path order, capped by the
  text budget. The synthetic vault's 13 MB fits the 64 MiB budget.

A pattern is built with `RegexBuilder`: `case_insensitive(true)` unless under match-case,
`size_limit(1 << 20)`, `dfa_size_limit(1 << 20)`. Unicode mode is on. `.` does not match a
line break and `^` and `$` anchor the whole text, as in JavaScript without flags. Inline
flags such as `(?m)` work. In the query or `content:`, a regex runs on `f.name` then on
the text. It does not fold diacritics: `/cafe/` does not find `Café`.

Not in v1: narrowing a regex by the literals it must contain. `regex-syntax` can extract
them, but a literal inside a word is not a word start, so FTS5 cannot use it. A later row
may add it with `instr` on the text, after measuring.

### Order, limit and snippets

- **Order.** Best first when the SQL drives from `fts` (`bm25(fts, 5.0, 1.0)`, then path),
  else by path. A request may ask for path order always; P5-02's blocks do. Paths compare
  in bytes, as everywhere in the index.
- **Limit.** At most 500 hits (`MAX_HITS`), as `search`.
- **Snippets** are made per hit, after the hits are chosen. A hit through `fts MATCH` gets
  `snippet(fts, 1, char(1), char(2), '…', 24)` from
  `SELECT snippet(...) FROM fts WHERE fts MATCH ?1 AND rowid = ?2`. A hit through a unit
  gets P1-04b's `excerpt` around its first matching unit. A regex hit gets `excerpt`
  around the first match. A hit through `file:`, `path:` or `tag:` only gets an empty
  snippet.

## Case rules

| Term | By default | Under `match-case:`, or with the panel's Match case on |
|---|---|---|
| Word, phrase (query, `content:`, units) | Case and diacritics ignored | Exact case and diacritics, by the check above |
| Run without spaces | Substring | The same |
| Regex | Case ignored; diacritics count | Case counts |
| `file:`, `path:` | Case and diacritics ignored | Exact substring |
| `tag:` | Case ignored (`tag_key`: NFC, lower case, NFC); diacritics count | The same: tags never compare by case, in Obsidian too |
| `[property]` | P5-05 | P5-05 |

- The panel's **Match case** toggle is the request's `match_case`. It acts as a
  `match-case:` around the whole query.
- `ignore-case:` puts its argument back to the default. The innermost of the two wins.
- Operator names and `OR` are matched exactly: lower-case names, `OR` in capitals.

## Errors and their positions

A bad query is not a failure of the core. The executor answers with a list of errors,
each one with a kind, a span and a message. The span is a `Span` of the API: `start` and
`end` in UTF-16 code units of the query text, and `line`, 1-based (a `query` block can
span lines). P5-01b reports at most 8 errors, in order of position. The message names the
text at fault and says how to fix it, so P5-08's model can retry.

| Kind | Example | Span (UTF-16) | Message, in short |
|---|---|---|---|
| `unclosedQuote` | `"star wars` | 0..10 | The phrase has no closing `"` |
| `unclosedRegex` | `path:/Daily` | 5..11 | The regex has no closing `/`. Write `\/` for a slash, or quote it |
| `unclosedGroup` | `meeting (work` | 8..9 | `(` is not closed |
| `unexpectedClose` | `meeting)` | 7..8 | `)` closes nothing |
| `emptyGroup` | `()` | 0..2 | Nothing inside the parentheses |
| `danglingOr` | `meeting OR` | 8..10 | `OR` needs a term on each side |
| `doubleNegation` | `--work` | 0..2 | One `-` is enough |
| `missingValue` | `tag: work` | 0..4 | `tag:` needs a value right after the colon |
| `notAllowedHere` | `line:(file:x)` | 6..10 | `file` cannot be used inside `line:` |
| `badTag` | `tag:"two words"` | 4..15 | `tag:` takes a tag name |
| `badRegex` | `/(ab/` | 0..5 | From `regex`: the group is not closed |
| `regexTooBig` | `/(a{1000}){1000}/` | 0..17 | The regex compiles to more than 1 MiB |
| `unclosedProperty` | `[status:draft` | 0..1 | `[` is not closed |
| `unsupported` | `block:(dog cat)` | 0..5 | `block:` is not supported yet |
| `unsupported` | `[status:draft]` | 0..14 | Property search is not supported yet (until P5-05) |
| `tooLong` | 1,025 characters | 1024..1025 | Queries are limited to 1,024 characters |
| `tooDeep` | 33 nested groups | the 33rd `(` | At most 32 levels of nesting |
| `tooManyTerms` | 65 terms | the 65th term | At most 64 terms |

Not errors: an unknown `foo:` (it is a word), lower-case `or` (a word), a wordless term
(dropped), an empty query (no hits), a query of negations only (`-work`: every note
without `work`).

`badRegex` spans the whole `/.../`. When the `regex` error gives a position inside the
pattern, the message quotes it.

## Limits

| What | Limit | Over it |
|---|---|---|
| Query text | 1,024 characters | `tooLong` |
| Nesting of groups and operators | 32 levels | `tooDeep`, found by a counting pass before the parser recurses |
| Terms (leaves) | 64 | `tooManyTerms` |
| A regex, compiled | 1 MiB (`size_limit`, `dfa_size_limit`) | `regexTooBig` |
| Hits | 500 (`MAX_HITS`) | Cut at the limit |
| Note text read by checks, per query | 64 MiB | The hits found so far, `truncated: true` |
| Unit text inserted into `q_unit`, per query | 16 MiB | The hits found so far, `truncated: true` |

The budgets are counted in bytes, never in time, so a truncated answer is the same every
time. Rows are checked in result order, so a truncated answer holds the first hits. The
depth limit also keeps the parser's recursion small on Wasm, where `chumsky`'s `stacker`
feature may not build (P5-01b checks it, or builds without default features).

## For the rows that build on it

**P5-01b.** `chumsky` 0.14.2 is the latest stable release (17 November 2026, checked on
4 December 2026); 1.0 is still an alpha. Its default features include `stacker`. P5-01b
re-checks the version and the Wasm build. The parser works on `&str` with byte spans.
`parse(text) -> Result<Query, Vec<QueryError>>` is a pure function, with the scope checks
of [What each operator may hold](#what-each-operator-may-hold) after the grammar. Its
tests: the twenty examples parse to the ASTs below; each error of the table gives its
kind and span.

**P5-01c.** `regex` 1.13.2 (18 November 2026) is the latest. P5-01c measures what it adds
to the Wasm module. The request and reply, recorded in core-api.md by P5-01c. The names
are a proposal:

```rust
pub struct QueryRequest {
    pub query: String,
    /// The panel's Match case toggle.
    pub match_case: bool,
    /// `best` or `path`.
    pub order: QueryOrder,
    /// At most `MAX_HITS`.
    pub limit: u32,
}

pub enum QueryReply {
    Hits { hits: Vec<SearchHit>, truncated: bool },
    Invalid { errors: Vec<QueryError> },
}

pub struct QueryError {
    pub kind: QueryErrorKind,
    pub span: Span,
    pub message: String,
}
```

P1-04b's `search(query, limit)` stays, as the same executor with `match_case = false`
and `order = best`. Its 23 fixture queries are a regression check.

**P5-02.** A `query` block's text is the query. Obsidian renders the same block itself,
so the note stays plain Markdown and opens unchanged in Obsidian. The block asks for path
order (Obsidian's default sort is by file name) and re-runs on `IndexUpdated`, as the
panel does. An `Invalid` reply is shown in the block with its spans.

**P5-08.** The agent's tool takes `{ query, limit }` and returns paths, snippets and
`truncated`, or the errors with their messages. The same query on the same index gives
the same answer, which the replay test needs. The query and its results stay with the
model on the device.

### Property search is P5-05's

A sketch for P5-05, not a decision. A table of the properties' values, one row per
scalar, one per item of a list:

```sql
CREATE TABLE prop (
  note  INTEGER NOT NULL,
  key   TEXT NOT NULL,   -- text_key(name)
  value TEXT,            -- NULL for an empty value
  num   REAL             -- the value as a number, when it is one
);
```

`[aliases]` would be `f.id IN (SELECT note FROM prop WHERE key = ?)`; `[p:null]`,
`... AND value IS NULL`; `[p:<5]`, `... AND num < ?`. A `Match` value is a sub-query on
`value`, case ignored. Until then the executor answers `unsupported`.

## Twenty examples

Spans are left out of the ASTs. Each plan names its [shape](#three-shapes-of-sql). In
A, `?n` is the limit. Fixture paths are from `fixtures/vaults/sample`; P5-01c writes the
expected results by reading the notes, as P1-04b did.

### 1. `meeting work`

AST: `And[Word("meeting"), Word("work")]`

Plan: A. `?1 = '("meeting" *) AND ("work" *)'`.

```sql
SELECT f.file_id, f.path, f.name, snippet(fts, 1, char(1), char(2), '…', 24)
FROM fts JOIN file f ON f.id = fts.rowid
WHERE fts MATCH ?1
ORDER BY bm25(fts, 5.0, 1.0), f.path
LIMIT ?2
```

### 2. `meeting work OR meetup personal`

AST: `Or[And[Word("meeting"), Word("work")], And[Word("meetup"), Word("personal")]]`

Plan: A, the SQL of 1, with
`?1 = '(("meeting" *) AND ("work" *)) OR (("meetup" *) AND ("personal" *))'`.

### 3. `meeting -work`

AST: `And[Word("meeting"), Not(Word("work"))]`

Plan: A, the SQL of 1, with `?1 = '("meeting" *) NOT ("work" *)'`.

### 4. `meeting -(work meetup)`

AST: `And[Word("meeting"), Not(And[Word("work"), Word("meetup")])]`

Plan: A, the SQL of 1, with `?1 = '("meeting" *) NOT (("work" *) AND ("meetup" *))'`.
A note with `meeting` and only one of the two is a hit.

### 5. `"release plan"`

AST: `Phrase("release plan")`

Plan: A, the SQL of 1, with `?1 = '"release plan"'`. No prefix: `"release planning"`
does not match, as in P1-04b.

### 6. `"they said \"hello\" to each other"`

AST: `Phrase("they said \"hello\" to each other")`, the Rust string holding real quotes.

Plan: A, the SQL of 1, with `?1 = '"they said ""hello"" to each other"'`. The doubled
quotes keep the text inside one FTS5 string; the tokenizer drops them.

### 7. `ノート welcome`

AST: `And[Word("ノート"), Word("welcome")]`

Plan: A, as P1-04b. `ノート` is a run without spaces of 3 characters.

```sql
SELECT f.file_id, f.path, f.name, snippet(fts, 1, char(1), char(2), '…', 24)
FROM fts JOIN file f ON f.id = fts.rowid
WHERE fts MATCH ?1
  AND f.id IN (SELECT rowid FROM fts_cjk WHERE fts_cjk MATCH ?2)
ORDER BY bm25(fts, 5.0, 1.0), f.path
LIMIT ?3
-- ?1 = '"welcome" *', ?2 = '"ノート"'
```

### 8. `content:"deep work"`

AST: `Op { op: Content, arg: Phrase("deep work") }`

Plan: A, the SQL of 1, with `?1 = 'body : ("deep work")'`. `Books/Deep Work.md` is a hit
only if its text holds the phrase; its name does not count.

### 9. `file:2026-12`

AST: `Op { op: File, arg: Word("2026-12") }`

Plan: C. A positive `file:`, so every file is a candidate.

```sql
SELECT f.id, f.file_id, f.path, f.name FROM file f ORDER BY f.path
```

Rust: the last segment of `f.path`, made loose, contains `2026-12`. `Daily/2026-12-01.md`
is a hit. Stop at the limit.

### 10. `file:.png OR tag:#reference`

AST: `Or[Op { op: File, arg: Word(".png") }, Op { op: Tag, arg: Word("#reference") }]`

Plan: C, every file a candidate, the tag as a column.

```sql
SELECT f.id, f.file_id, f.path, f.name,
       f.id IN (SELECT note FROM tag WHERE key = ?1 OR (key >= ?2 AND key < ?3)) AS l1
FROM file f
ORDER BY f.path
-- ?1 = 'reference', ?2 = 'reference/', ?3 = 'reference0'
```

Rust: a hit when `l1` is 1 or the loose file name contains `.png`. `Resolution/Chart.PNG`
is a hit (case ignored), and so is every note tagged `reference`.

### 11. `path:Projects -path:Archive`

AST: `And[Op { op: Path, arg: Word("Projects") }, Not(Op { op: Path, arg: Word("Archive") })]`

Plan: C. `may = TRUE AND NOT FALSE`, so every file is a candidate: the SQL of 9. Rust:
the loose `f.path` contains `projects` and not `archive`.
`Projects/Archive/Old Project.md` is left out.

### 12. `path:/\d{4}-\d{2}-\d{2}/`

AST: `Op { op: Path, arg: Regex("\\d{4}-\\d{2}-\\d{2}") }`

Plan: C, the SQL of 9. Rust: the regex, case ignored, on `f.path`. The two daily notes and
`Meetings/2026-11-28 Team Sync.md` are hits.

### 13. `tag:#meeting -tag:#meeting/weekly`

AST: `And[Op { op: Tag, arg: Word("#meeting") }, Not(Op { op: Tag, arg: Word("#meeting/weekly") })]`

Plan: B, exact, by path.

```sql
SELECT f.file_id, f.path, f.name
FROM file f
WHERE f.hash IS NOT NULL
  AND f.id IN (SELECT note FROM tag WHERE key = ?1 OR (key >= ?2 AND key < ?3))
  AND f.id NOT IN (SELECT note FROM tag WHERE key = ?4 OR (key >= ?5 AND key < ?6))
ORDER BY f.path
LIMIT ?7
-- ?1..?3 = 'meeting', 'meeting/', 'meeting0'
-- ?4..?6 = 'meeting/weekly', 'meeting/weekly/', 'meeting/weekly0'
```

### 14. `task-todo:(priority OR recurring)`

AST: `Op { op: TaskTodo, arg: Or[Word("priority"), Word("recurring")] }`

Plan: C.

```sql
SELECT f.id, f.file_id, f.path, f.name
FROM file f
WHERE f.hash IS NOT NULL
  AND f.id IN (SELECT note FROM task WHERE checked = 0)
  AND f.id IN (SELECT rowid FROM fts WHERE fts MATCH ?1)
ORDER BY f.path
-- ?1 = 'body : (("priority" *) OR ("recurring" *))'
```

For each candidate:

```sql
SELECT text FROM task WHERE note = ?1 AND checked = 0 ORDER BY start;
DELETE FROM q_unit;
INSERT INTO q_unit (rowid, text) VALUES (?1, ?2);   -- once per task
SELECT rowid FROM q_unit WHERE q_unit MATCH ?1;     -- '("priority" *) OR ("recurring" *)'
```

A hit when a row comes back. `Reference/Tasks Showcase.md` is a hit through
`Highest priority`. The snippet is that task's text, the match marked.

### 15. `/\d{4}-\d{2}-\d{2}/`

AST: `Regex("\\d{4}-\\d{2}-\\d{2}")`

Plan: C, a scan. No term narrows it, so every note is a candidate.

```sql
SELECT f.id, f.file_id, f.path, f.name FROM file f WHERE f.hash IS NOT NULL ORDER BY f.path;
SELECT body FROM fts WHERE rowid = ?1;   -- per candidate, when f.name does not match
```

Rust: the regex, case ignored, on `f.name`, then on the text. Each text read counts
against the 64 MiB budget.

### 16. `line:(mix flour)`

AST: `Op { op: Line, arg: And[Word("mix"), Word("flour")] }`

Plan: C.

```sql
SELECT f.id, f.file_id, f.path, f.name
FROM file f
WHERE f.hash IS NOT NULL
  AND f.id IN (SELECT rowid FROM fts WHERE fts MATCH ?1)
ORDER BY f.path
-- ?1 = 'body : (("mix" *) AND ("flour" *))'
```

For each candidate: read the text, insert its lines into `q_unit`, and run
`SELECT rowid FROM q_unit WHERE q_unit MATCH ?1` with `'("mix" *) AND ("flour" *)'`. A hit
when a line comes back. A note with `mix` and `flour` on different lines is read but is
not a hit.

### 17. `-line:(grace compiler)`

AST: `Not(Op { op: Line, arg: And[Word("grace"), Word("compiler")] })`

Plan: C. `may = NOT must(line:) = NOT FALSE`, so every note is a candidate. The unit's
candidate condition is a column.

```sql
SELECT f.id, f.file_id, f.path, f.name,
       f.id IN (SELECT rowid FROM fts WHERE fts MATCH ?1) AS p1
FROM file f
WHERE f.hash IS NOT NULL
ORDER BY f.path
-- ?1 = 'body : (("grace" *) AND ("compiler" *))'
```

Rust: when `p1` is 0, `line:` is false and the note is a hit with no text read. When it is
1 (`Inbox.md`, `People/Grace Hopper.md` in the fixture), the lines are checked as in 16,
and the note is a hit when no line holds both words.

### 18. `section:(agenda release)`

AST: `Op { op: Section, arg: And[Word("agenda"), Word("release")] }`

Plan: C, the SQL of 16 with `?1 = 'body : (("agenda" *) AND ("release" *))'`. For each
candidate:

```sql
SELECT line FROM heading WHERE note = ?1 ORDER BY start;
```

Rust cuts the text's lines at those heading lines, inserts each section into `q_unit`,
and matches `'("agenda" *) AND ("release" *)'`. In `Meetings/2026-11-28 Team Sync.md` the
section `## Agenda` holds `Release plan for #v1`, so it is a hit.

### 19. `match-case:Deep ignore-case:WORK`

AST: `And[Op { op: MatchCase, arg: Word("Deep") }, Op { op: IgnoreCase, arg: Word("WORK") }]`

Plan: C, driven from `fts` (the root is an `And` with positive full-text children).
`Deep` is checked, with its full-text leaf as candidates; `WORK` is exact.

```sql
SELECT f.id, f.file_id, f.path, f.name
FROM fts JOIN file f ON f.id = fts.rowid
WHERE fts MATCH ?1
ORDER BY bm25(fts, 5.0, 1.0), f.path
-- ?1 = '("Deep" *) AND ("WORK" *)'
```

Rust: the case-sensitive regex `\bDeep` on `f.name` or the text. `deep work` in lower
case does not make a hit. With the panel's Match case on, the plan is the same:
`ignore-case:` keeps `WORK` exact.

### 20. `meeting /v\d+/`

AST: `And[Word("meeting"), Regex("v\\d+")]`

Plan: C, driven from `fts`.

```sql
SELECT f.id, f.file_id, f.path, f.name
FROM fts JOIN file f ON f.id = fts.rowid
WHERE fts MATCH ?1
ORDER BY bm25(fts, 5.0, 1.0), f.path
-- ?1 = '"meeting" *'
SELECT body FROM fts WHERE rowid = ?1;   -- per candidate whose name does not match
```

Rust: the regex, case ignored, on `f.name`, then on the text. Only the notes that match
`meeting` are read. The snippet is the `excerpt` around the first regex match.

## Open questions

1. **Word starts, not substrings.** Plain words keep P1-04b's word-start rule; Obsidian
   matches substrings. The owner may want this on the list of known differences, or
   another plan (a trigram table, measured at 2.5 times the size in P1-04a).
2. **`file:` and the extension.** Settled by P5-01c: `file:` matches the name with its
   extension, so `file:md` finds every note. See [As built](#as-built-p5-01c).
3. **`block:` has no row.** It parses and answers `unsupported`. A later row would add
   block spans (from P0-04's parser, or the index) and one more unit kind. Should the plan
   get that row?
4. **Property search is P5-05's.** The [sketch](#property-search-is-p5-05s) above is a
   proposal; P5-05 decides the table.

## As built (P5-01c)

Row P5-01c ([#94](https://github.com/radumarias/robsidian/issues/94)). The code is
`crates/core/src/query/`: `plan.rs` (the leaves, merging into FTS5 expressions, `may` and
`must`, the three shapes of SQL), `exec.rs` (the checks, the units in `temp.q_unit`, the
budgets, the snippets) and `request.rs` (`QueryRequest`, `QueryOrder`, `QueryReply`). It
is served as `Vault::query` and the worker request `query` (reply `queryResult`), and the
web client's `CoreClient.query`. `Vault::search` and the `search` request run the same
executor with case ignored and `order = best`; the search panel still sends `search`.

**The check.** `fixtures/vaults/expected-query-language.json` holds the twenty examples'
notes, read off the sample vault with `fixtures/vaults/query-extra` added (thirteen small
notes and one image under `Query/`, so that every example has hits and near misses; the
sample vault is left as it is, so P1-04b's expected files stay true). Each row says why its
notes match. `links::tests::query_language` runs them on the three storage backends, in both
orders, and P1-04b's 23 queries through `query`. `query::run_tests` checks the FTS5 text and
SQL of each example against this note, the checks and snippets on a small index, the
budgets, and a property test that no query makes FTS5 or SQLite fail.

**`file:` and the extension.** Obsidian's help (help.obsidian.md, "Search", and its forum
answers, read on 4 December 2026) describes `file:` as "Find text in filename", with
`file:.jpg` as the example, and `file:.pdf` is the forum's way to list PDFs: the extension
is part of what `file:` matches. Nothing there says notes are matched without `.md`, so the
closest rule is the one planned: the name with its extension, and `file:md` finds every
note. If the owner sees Obsidian do otherwise for notes, the change is one line in
`Eval::Name`.

**Decided while building**, where the plan above left room:

| Point | Built | Why |
|---|---|---|
| An exact-case phrase | `\b` at both ends (a word keeps only the start) | A phrase matches whole words, as FTS5's phrase does: `match-case:"Release plan"` does not find `Release planning` |
| A regex under `content:` | Runs on the text only | `content:` leaves the name out, as for words and exact case |
| A top-level conjunct | Its candidates are required by the statement (MATCH or WHERE), so it gets no column: an exact one is true for every row, a unit or exact-case one checks only its text | Example 14's SQL; one column less per row |
| An exact-case leaf elsewhere | Its full-text candidates are a column, checked before the regex | `may` is its candidates, so the check is that and the regex |
| A checked leaf on a file with no text | False, except `file:` and `path:` | No text to check; "every text leaf is false" |
| Full-text leaves of both scopes in one subtree | One FTS5 expression; each `content:` part keeps its own `body : (...)` | FTS5 accepts a column filter on a group |
| `truncated` | Only when a budget runs out | Reaching `limit` is not a cut answer |
| Order `best` with no full-text term to drive from | Path order | bm25 needs `fts MATCH` |
| The snippet of a unit hit | `excerpt` around the first match inside the unit (its words, case ignored, and its regexes), all of them marked; the unit's start when nothing positive matched (`line:(-x)`) | A section holds many lines: the snippet is the line that matched |
| `search` on a query that does not parse | No hits (P1-04b read `"to do` as a phrase to the end) | One parser; `query` gives the error |

**`regex` in the Wasm module.** Measured as `build-core.mjs` builds it (`cargo build
--release`, then `wasm-bindgen --target web`; `wasm-opt` was not installed), on
`robsidian-core-wasm`:

| `regex` features | `core_bg.wasm` | gzip -9 | A regex scan of 13 MiB of note text, native |
|---|---|---|---|
| none (a stub with the same API in its place) | 11,180,590 B | 2,813,295 B | |
| `std`, `unicode` (P5-01b's) | 11,960,309 B (+761 KiB) | 3,062,552 B (+243 KiB) | 300 to 340 ms |
| `std`, `unicode`, `perf-dfa` (**built**) | 12,057,534 B (+95 KiB more) | 3,093,796 B (+31 KiB more) | 22 ms |
| `std`, `unicode`, `perf` | 12,412,014 B (+441 KiB more) | 3,196,284 B (+131 KiB more) | 2 to 9 ms |

The scan times are from a native release build (`regex` alone, four patterns of the twenty
examples' kind, case ignored, one note at a time as the executor runs them, 5 runs each);
Wasm is slower still. Without a `perf` feature `regex` runs only its PikeVM.

`perf-dfa` is turned on. The cheapest build would take about a third of a second per 13 MiB
natively, so a regex query at the 64 MiB text budget would block the worker for seconds on
Wasm, on every keystroke of the panel and every re-run of a `query` block. The lazy DFA
makes it 13 times faster for 31 KiB of gzipped module. The rest of `perf` (literal
prefilters with `aho-corasick`, the one-pass and backtracking engines) is a further 2 to 10
times for 100 KiB more, and is left off; a later row can measure it in the browser.


## Query blocks (P5-02)

Row P5-02 ([#95](https://github.com/radumarias/robsidian/issues/95)). A fenced block whose
info string is `query` is drawn in Live Preview as the list of notes its text finds. The
block's text is the query; the file keeps the plain fenced block, so the note opens
unchanged in Obsidian, which renders the same block itself. No protocol was added: the block
uses the `query` request, through `LinkHost.query` (the link host the embeds already use, so
a `query` block in an embedded note works too).

- **Code.** `apps/web/src/editor/livepreview/renderers/query.ts` (the block renderer and the
  widget's DOM) and `query-live.ts` (`LiveQuery`: the request, the debounce, the dedup).
- **What is drawn.** Only a closed, top-level fence with a non-empty text, in an editor that
  has a vault to ask (the sample vault and unit tests have none, and see a code block). An
  unclosed fence is left as code, so typing a fence does not turn the rest of the note into
  a widget. The cursor on any line of the block shows the source, as for Mermaid; so does a
  click on the block.
- **Request.** `{ query: <text, trimmed>, matchCase: false, order: "path", limit: 200 }`:
  path order, as decided above (Obsidian sorts by file name).
- **Refresh.** The widget runs the query when it is drawn, and again after the vault has been
  quiet for 250 ms since the last change event (`indexUpdated`, and the created, renamed and
  deleted events: the host's `subscribe`). A newer run supersedes an older one, and the DOM
  is redrawn only when the list differs, so a keystroke in another note does not flicker the
  block. The previous list stays on screen while the next one is asked for.
- **Errors.** An `Invalid` reply shows each error's message in the block; a failed request
  shows its message. Neither throws, and the editor is unaffected.
- **A click on a result** opens that note (`LinkHost.open`). Results are drawn as text: a
  note name is never read as markup.
- **Left out** (not in this row): a table or snippets view, `limit:`/`sort:` settings in the
  block, property columns.

The check is `apps/web/e2e/query-blocks.mjs`.
