# The vault index: notes, links, tags, headings, tasks and full text

Row: P1-04a ([#24](https://github.com/radumarias/robsidian/issues/24)). Status: first
version, built. P1-04b ([#25](https://github.com/radumarias/robsidian/issues/25)) wrote the
queries on it ([Queries](#queries)); P2-05 decides whether it is kept on disk; P5-01 plans
Obsidian's search operators onto it.

Done when: "A 5,000-note vault indexes within the budget the note sets; an edit updates
only its own rows." The budgets are in [Budgets](#budgets), the checks in
[How it is checked](#how-it-is-checked).

| What | Where |
|---|---|
| The index: schema, `Index::apply`, the diff, link resolution | `crates/core/src/index/` |
| The keys links are found by | `crates/core/src/index/keys.rs` |
| The resolver seam, and Obsidian's rules (P1-03's) behind it | `crates/core/src/index/resolve.rs` |
| Scripts without spaces (the CJK table) | `crates/core/src/index/cjk.rs` |
| The deterministic synthetic vault (feature `test-util`) | `crates/core/src/index/synthetic.rs` |
| The bridge to the vault: pending files, the build, the after-change sync | `crates/core/src/vault/indexing.rs` |
| The queries (P1-04b): SQL and snippets; the public `Vault` methods; their records | `crates/core/src/index/query.rs`; `crates/core/src/vault/queries.rs`; `crates/core/src/api/query.rs` |
| Tests: rows, diff, renames, the budget natively | `crates/core/src/index/tests.rs`, `crates/core/src/vault/tests/index.rs` |
| Query tests against the fixture vault | `crates/core/src/links/tests/queries.rs`, with `fixtures/vaults/expected-queries.json` |
| The budget in a browser | `crates/core/tests/index_browser.rs` |

## Decisions in one list

1. **The index is an in-memory SQLite database of its own**, not tables in the
   `StateStore`. It is derived data: it is rebuilt when a vault opens and kept current
   after every change. Whether to keep it on disk is open (see
   [Persisted or rebuilt](#persisted-or-rebuilt-the-open-decision)); the schema is ready
   for both.
2. **One database, plain tables**: `file`, `link`, `tag`, `alias`, `heading`, `task`, and
   two FTS5 tables. Every row a note owns carries `note`, the note's `file.id`, so "the
   rows of one note" is always `WHERE note = ?`.
3. **An update is a diff.** A changed note is parsed again and its rows in each table are
   compared with the new rows as multisets: rows in both stay, the rest are deleted or
   inserted. An edit writes only the rows of the note that changed. A note whose text hash
   did not change is not parsed at all.
4. **Full text: `unicode61 remove_diacritics 2`** on the file name and the whole text, plus
   a **`trigram` table for runs of text written without spaces** (Chinese, Japanese,
   Korean, Thai, Lao, Khmer, Myanmar). Trigram on everything was measured and rejected:
   4.8 times slower to build and 2.5 times larger.
5. **Links resolve through a seam.** The index finds the candidates (every file whose name
   key equals the link's key) and a `LinkResolver` picks one. The vault's resolver is
   `ObsidianResolver`, P1-03's rules run over the candidates. Links are resolved again
   only under the keys whose files appeared, moved or went, and for notes that moved.
6. **The vault keeps it in step at one place**: the after-change step, plus the two flows
   that change a note's text without one (a local edit, an outside merge). Each runs the
   pending files through one `Index::apply` and sends one `IndexUpdated`.
7. **The first build runs after the scan**, before `Ready`: every path first, then the
   texts in batches of 200, yielding between batches.
8. **Positions are UTF-16 code units**, as the editor counts them; `line` is 1-based.

## Where the index lives

Three inputs pulled two ways. The plan says "in-memory SQLite" for this row, "an index
rebuild on load" for P1-15a and "on-disk index, a restart does not rebuild" for P2-05.
storage.md said the index lives in the `StateStore` and commits with the note on the web.

Chosen: **a separate in-memory database, rebuilt at open**, for these reasons:

- **The index is derived.** It can always be rebuilt from the notes, so it needs no
  durability, no op log, no migrations and no recovery rules. Keeping it out of the
  `StateStore` keeps those rules (P1-02b, P1-15a) about the data that cannot be rebuilt.
- **Edits are cheap in memory.** An editor update re-indexes its note at once. In OPFS
  every index write would be part of a durable commit: P0-S1 measured 2.4 ms per commit,
  and FTS5 rewrites several pages per changed row. In memory an edit of a 20 KB note costs
  2 to 4 ms on the web, parse included.
- **The schema can change freely.** P1-04b and P5-01 will add columns; an in-memory
  database is simply built with the new schema.
- **Rebuilding fits the budget.** A 5,000-note vault rebuilds in about 2.6 s on the web,
  after the scan (see [Budgets](#budgets)).

What it costs: memory (33 MB for the synthetic vault's 13 MB of text, mostly the FTS5
content and its index), and the rebuild on every open.

The connection is opened with SQLite's query planner stability guarantee
(`SQLITE_DBCONFIG_ENABLE_QPSG`, P5-09h), as the storage's are, so that no plan depends on a
bound value. Without it, a cached statement whose plan looked at one (the lookups by
`name_key` and by link `key` in every apply, the query language's read of a note's tasks, and
FTS5's own term lookups) was prepared again at every run, because rusqlite clears the
bindings of each statement it returns to its cache. The cost and the numbers are in
[performance.md, Statements prepared once (P5-09h)](performance.md#statements-prepared-once-p5-09h).

The colocated write sketched in storage.md (`index::update(tx, ...)` inside the note's
transaction) is therefore not used; storage.md now says so.

### Persisted or rebuilt: the open decision

The schema does not depend on where the database is. To keep it on disk later (P2-05
natively; the web if P1-16b finds the rebuild too slow on real devices):

- The same `SCHEMA` in a file, with `PRAGMA user_version` = `schema::VERSION`. A version
  that differs drops the file and rebuilds; there are no migrations of derived data.
- At open, a note is current when its `file.path` and `file.hash` (SHA-256 of the indexed
  text) match the vault's view and the note's text; only the others are applied. The
  cheap check is the path and the document's state vector, which would then be stored
  next to the hash.
- Writes can be lazy: a crash loses only index rows, which the check at open repairs.

The decision belongs to P2-05 with numbers from real devices, and to P1-16b for the web.

## Schema

```sql
CREATE TABLE file (
  id       INTEGER PRIMARY KEY,   -- the index's own key, used by every other table
  file_id  TEXT NOT NULL UNIQUE,  -- the FileId
  path     TEXT NOT NULL,
  name     TEXT NOT NULL,         -- file name, a note's without ".md"
  name_key TEXT NOT NULL,         -- name_key(path): what links are looked up by
  is_note  INTEGER NOT NULL,
  title    TEXT,                  -- the `title` property
  hash     BLOB                   -- SHA-256 of the indexed text; NULL: no text
);
CREATE TABLE link (
  note INTEGER NOT NULL,          -- file.id of the note the link is in
  kind INTEGER NOT NULL,          -- 0 link, 1 embed, 2 property link
  syntax INTEGER NOT NULL,        -- 0 wikilink, 1 Markdown link
  target TEXT NOT NULL,           -- path part as written; '' for [[#Heading]]
  heading TEXT, block TEXT, alias TEXT,
  prop TEXT,                      -- the property a property link is under
  key TEXT NOT NULL,              -- link_key(target)
  dst INTEGER,                    -- file.id it resolves to; NULL: unresolved
  line INTEGER, start INTEGER, end INTEGER   -- NULL for property links
);
CREATE TABLE tag     (note, name, key, inline, line, start, end); -- inline 0: from `tags`
CREATE TABLE alias   (note, name, key);
CREATE TABLE prop    (note, name, key, kind, value, vkey, num);  -- P5-05: one row per value or list item
CREATE TABLE heading (note, level, text, line, start, end);
CREATE TABLE task    (note, status, checked, text, depth, line, start, end);
CREATE VIRTUAL TABLE fts     USING fts5 (title, body, tokenize = 'unicode61 remove_diacritics 2');
CREATE VIRTUAL TABLE fts_cjk USING fts5 (text, tokenize = 'trigram');
```

The exact text, with types and indexes, is `crates/core/src/index/schema.rs`. Indexes:
`file (name_key)`, `file (path)`, every table on `note`, `link (dst)` for backlinks,
`link (key)` for re-resolution, `tag (key)`, `alias (key)`.

- `fts.rowid` and `fts_cjk.rowid` are `file.id`. Only notes with a text have an `fts`
  row; only notes with text in a script without spaces have an `fts_cjk` row, holding
  those runs one per line.
- Keys (`keys.rs`) fold as `VaultPath::key` does: NFC, lower case, NFC. `name_key` is the
  file name, a note's without `.md`; `link_key` is the target's last segment, a trailing
  `.md` removed. A link can resolve only to a file whose `name_key` equals its `key`.
- Attachments are `file` rows without `hash`, so embeds and links resolve to them.
- `prop` (P5-05) holds the frontmatter's properties, one row per value or list item, for
  `[property]` search ([properties.md](properties.md)). Rows the row did not ask for and
  P0-04 already parses (block ids, callouts) are not indexed yet; a later row adds a table when
  a query needs it.

## Full text and its tokenizers

Measured natively on the synthetic vault (13 MB of text):

| Tokenizer, both columns | Build | Database |
|---|---|---|
| `unicode61 remove_diacritics 2` | 139 ms | 22 MB |
| `trigram case_sensitive 0 remove_diacritics 1` | 664 ms | 54 MB |

`unicode61` folds case and removes diacritics (`cafe` finds `Café`), and FTS5 prefix
queries (`meet*`) cover most of what Obsidian's partial-word matching finds. It makes one
token of a run of Chinese or Japanese, so a word inside the run cannot be found. Those
runs (`cjk::runs`) also go into `fts_cjk`, whose trigram tokenizer finds any substring of
three characters or more by `MATCH`, and shorter ones by `LIKE '%…%'` on `fts_cjk.text`
(a scan of that table only, which holds nothing but those runs).

For P1-04b and P5-01:

- A query term with a character of those scripts (`cjk::unsegmented`) goes to `fts_cjk`:
  `MATCH '"…"'` from three characters, `text LIKE '%…%'` below.
- Every other term goes to `fts`, as a word or a prefix.
- Snippets come from `snippet()` on `fts`; for a hit found through `fts_cjk` the snippet
  is cut from `fts.body` around the match, in Rust.

## Link resolution

```rust
pub trait LinkResolver: MaybeSend + MaybeSync + 'static {
    /// The index into `candidates` of the file `target` points to from the note at
    /// `from`, or `None`. `candidates` all share the target's key, sorted by path.
    fn resolve(&self, from: &VaultPath, target: &str, candidates: &[&VaultPath]) -> Option<usize>;
}
```

- A resolver must be a pure function of its arguments.
- `[[#Heading]]` (an empty target) resolves to its own note without the resolver.
- **`ObsidianResolver`** runs P1-03's rules (`links::LinkIndex`,
  [link-resolution.md](link-resolution.md)) over the candidates only. Every file those
  rules can return for a target has the target's last segment as its file name, so it is
  among the candidates, and the answer is the one the whole vault gives. The exception is
  a target ending in `.` or `..` (`[[..]]`), which names a folder's note through the
  folder's name: such a link stays unresolved in the index. The vault builds its `Index`
  with `ObsidianResolver` in `vault/open.rs`.
- On the fixture vault the index resolves all 155 links of `expected-links.json` as
  written there (140 to a file, 15 unresolved), on the three test backends:
  `links::tests::fixture::the_index_resolves_the_fixture_as_obsidian_does`. Fragments are
  not indexed, so they are not compared.

Resolved again, writing only the `dst`s that differ:

| Event | Links resolved again |
|---|---|
| A file appears, moves, or goes | Every link whose `key` is the file's old or new `name_key` |
| A note moves | The note's own links (the resolver sees `from`) |
| A note's text changes | Its links are parsed and resolved again as part of its diff |

## Update rules

`Index::apply(Vec<Change>)` runs one transaction:

```rust
pub enum Change {
    Put { id: FileId, path: VaultPath, text: Option<String> },   // text: None for attachments and notes held as bytes
    Remove { id: FileId },
}
```

1. **Paths.** Each `Put` inserts or updates the `file` row. A new path marks the old and
   new keys; a move of a note whose text is unchanged updates only `file` and the `fts`
   title.
2. **Texts.** Each `Put` whose text hash differs from the stored `hash` is parsed
   (`parse_note`, spans to UTF-16), its links resolved against the paths of step 1, and
   each table diffed for that note. The `fts` and `fts_cjk` rows are replaced.
3. **Removals** delete the note's rows in every table, its full-text rows and its `file`
   row, and mark its key.
4. **Links resolved again** under the marked keys and for the moved notes, as above.

It returns the files whose rows changed or whose backlinks changed (the old and new `dst`
of every link row written). That set is the `IndexUpdated` event's `ids`; above 256 ids
the event says `all`.

### In the vault

| Where | What it does |
|---|---|
| `Model::commit` | A row that changes a note's document (`Commit`, `Rebase`) marks the note pending |
| The after-change step (`after.rs`) | Marks every file whose view path appeared, changed or went; then applies the pending files |
| `apply_local_update` (an editor's update) | Applies the pending files when no after-change step runs |
| `merge_file` (an outside change) | Applies the pending files after the merge |
| `flush_all` | Applies the pending files (a merge found while writing) |

Applying (`vault::indexing::sync`): each pending id becomes a `Put` with its view path
and, for a note with a document, its text (from the loaded document, else decoded from
state), or a `Remove` when it is not visible. `Index::apply` runs through
`Env::spawn_blocking`. A failure is sent as a `Warning`, and the ids stay pending for the
next change.

### Building

At open, after the scan and before `Ready` (`vault::indexing::build`):

1. One `apply` of every visible file's path without text, so that links resolve against
   the whole vault from the first note on and no link is resolved twice.
2. The pending files (every visible file, plus anything the scan changed) in batches of
   200: each batch takes the model lock, reads the stored documents of the batch in one
   state transaction, decodes their texts, applies them, releases the lock and yields.
3. `Ready`. From then on changes apply at once.

Changes made while the build runs only mark files pending; the build picks them up. A
failed batch is warned about and retried once at the end.

## Budgets

The reference machine for these numbers is the container the row was built on (four
cores, Linux), Chromium headless for the web. P1-16b measures them on the reference
laptop and on phones. Each budget leaves about 1.5 to 2 times the measured value.
The native build went from 0.94–1.0 s to 1.2–1.3 s when P1-03's rules replaced the
first stand-in resolver (`LinkIndex` is built over the candidates for each link); that
leaves less than the usual margin natively, still under the budget.
P1-16b measured them again with the app around them: all met
([performance.md](performance.md)).

| Measure, 5,000-note synthetic vault (13 MB of text) | Web budget | Web measured | Native budget | Native measured |
|---|---|---|---|---|
| Build the index from the notes' texts | **3 s** | 1.6 to 2.0 s | 1.5 s | 1.2 to 1.3 s |
| Index phase of a reopen: documents decoded from state and the index built (after the scan) | **5 s** | 2.3 to 3.3 s (OPFS) | | |
| Whole reopen of the vault to `Ready` (scan included) | | 7.4 to 12.2 s (OPFS) | 3 s | 1.7 to 1.8 s (memory) |
| One edit of a 20 KB note: parse, diff, write | **8 ms** | 2.4 to 4.5 ms | 4 ms | 1.7 to 2.3 ms |
| Index in memory | | | | 33 MB |

The synthetic vault (`synthetic_vault(5_000, 42)`): 50 folders; 40 percent of notes with
properties (aliases, tags, a property link); 2 to 5 sections each with paragraphs in
Latin, Greek, Cyrillic, accented and CJK text; wikilinks with headings and aliases, one in
ten unresolved; Markdown links; embeds of 250 attachments; inline tags; tasks. It holds
66,085 links, 19,327 tags, 4,066 aliases, 22,577 headings and 14,575 tasks. Notes average
2.6 KB, larger than most real vaults.

### A finding for P1-15a

On OPFS, a SQLite statement outside an explicit transaction costs about a millisecond
(journal mode `delete` on sahpool: each one is a transaction of its own). Reading the
5,000 notes' documents one statement at a time took 7.0 s; one transaction per batch
took 2.6 s with the same queries, and one query per batch (`persist::load_note_updates`)
is what the build uses. The scan of an unchanged vault has the same cost today: 4.8 to
9.6 s of the reopen above is the scan's per-file `stat`, which is P1-01b's and P1-02b's
code. Running each scan batch in one read transaction should bring it near the index's
numbers. It is not changed here; it is P1-15a's.

Done by P1-15a, in another way: the browser connection keeps its lock between
transactions (`locking_mode = EXCLUSIVE`, storage.md), so a statement outside a
transaction no longer costs a transaction of its own. The scan of the unchanged vault takes
0.58 to 0.65 s, with no change to the scan's code, and a whole reopen to `Ready` 3.6 to 5.5
s.

## How it is checked

| Check | Command |
|---|---|
| Rows, diff, renames, removals, attachments, CJK and diacritics, the fixture vault | `cargo test -p robsidian-core --lib index::` |
| The fixture's expected links hold through the index | `cargo test -p robsidian-core --lib the_index_resolves_the_fixture` |
| The vault keeps the index in step: edits, creates, renames, deletes, outside changes, sync, a reopen rebuilding the same rows, on both backends | `cargo test -p robsidian-core --lib vault::tests::index` |
| An edit writes only its own rows: temporary triggers log every row write by note (`Index::log_writes`, `take_writes`), and a dump of every other note's rows is unchanged (`Index::dump`) | `index::tests::an_edit_writes_only_its_own_rows`, and in the vault and browser tests |
| The native budgets (timing tests, run alone) | `cargo test --release -p robsidian-core --lib -- --test-threads=1 five_thousand --nocapture` |
| The web budgets in Chromium, in a dedicated worker | `scripts/test-wasm-browser.sh --release --test index_browser -- --nocapture` (a debug build checks the rows and reports the times without asserting them) |

## Queries

Row P1-04b. Done when: "Backlink, tag and heading queries match the fixture's expected
results." Every query is a public `async fn` on `Vault` that waits for `Ready` (the first
build), reads the index through `Vault::query_index` (`Env::spawn_blocking`), and is also a
worker request (`Read` class; [worker-protocol.md](worker-protocol.md)) with a typed method
on the web client (`CoreClient.backlinks`, `.tags`, `.search`, ...). A query about one
note takes its `FileId`; a merged id answers for its keeper, and an id that is not visible
is `notFound`. The records are in `api/query.rs`, exported to TypeScript; positions are
UTF-16 code units, `line` is 1-based.

| Method (request) | Returns | The SQL, in short |
|---|---|---|
| `backlinks(id)` (`backlinks`) | `LinkRef[]`: links, embeds and property links in other notes that resolve to `id`, by source path, then document order, property links last | `link WHERE dst = ? AND note != dst`, joined to `file` for the source |
| `outgoing_links(id)` (`outgoingLinks`) | `LinkRef[]` of the note, resolved or not | `link WHERE note = ?` |
| `unresolved_links(id?)` (`unresolvedLinks`) | `LinkRef[]` with `to = null`, of one note or the vault | `link WHERE dst IS NULL` |
| `unlinked_mentions(id)` (`unlinkedMentions`) | `Mention[]`: where other notes write the name or an alias as plain text | fts candidates, then a scan; see below |
| `tags()` (`tags`) | `TagCount[]` `{ name, count, notes }`, by name | `tag` grouped by key, rolled up in Rust |
| `files_with_tag(tag)` (`filesWithTag`) | `FileRef[]` by path | `tag.key = ? OR key in [k/, k0)` |
| `aliases(id?)` (`aliases`) | `AliasRef[]` by alias | `alias` joined to `file` |
| `outline(id)` (`outline`) | `Heading[]` (`level`, plain `text`, `span`) | `heading WHERE note = ? ORDER BY start` |
| `tasks(id?)` (`tasks`) | `TaskRef[]` `{ id, path, task }` by path, then position | `task` joined to `file` |
| `search(query, limit)` (`search`) | `SearchHit[]` `{ id, path, title, snippet }`, best first, at most 500 | `fts` and `fts_cjk`; see below |
| `graph(options)` (`graph`) | `VaultGraph` `{ nodes, edges }` (P5-06): files in path order, then unresolved targets by name; edges by `(source, target)` with `links` and `embeds` counts | `file` and `link`, counted in Rust (`index/graph.rs`); see "The graph" below |

Decisions:

1. **A link of a note to itself is not a backlink.** `[[#Heading]]` and a link to the
   note's own name resolve to the note (`outgoing_links` shows them) but the backlinks panel
   lists other notes.
2. **Backlinks include embeds and property links**, told apart by `origin`
   (`link`, `embed`, `property`) so a panel can filter. A property link has no `span`
   (the index keeps no position inside the properties) and says its `property`.
3. **Tags compare without case and nest.** `a/b/c` is also an occurrence of `a/b` and of
   `a`, as in Obsidian's tag pane. `count` is occurrences (a tag used twice in one note
   counts twice, as the tag pane does); `notes` is the notes that use the tag or a child.
   The name is the spelling used most often, ties to the smaller spelling. `files_with_tag`
   includes children, like Obsidian's `tag:` search, and accepts a leading `#`.
4. **Order is by path in bytes, not by locale**, so that the result is the same on every
   backend. A panel sorts for display.
5. **Property links keep the order the index stored them in**, which is document order
   after a build and may change after edits to the properties. Nothing depends on it.
6. **The ids are the API's `FileId`s**, never the index's row numbers.

### Full-text search

`search` follows the plan of [Full text and its tokenizers](#full-text-and-its-tokenizers):

- Words separated by spaces, all of which must match, each as the **start of a word**
  (`gra` finds `Grace`), and `"quoted phrases"` that match as written. A query with no word
  in it finds nothing. Since P5-01c `search` is the query language's executor with case
  ignored and the best match first ([query-language.md](query-language.md)), so the
  operators (`tag:`, `-word`, `OR`, regular expressions) work too, and a query that does not
  parse finds nothing; `query` returns its errors.
- Text is split into runs of scripts without spaces and the rest. The rest becomes an FTS5
  query on `fts` (the name and the whole text; case and diacritics do not matter: `cafe`
  finds `Café`). Each run goes to `fts_cjk`: `MATCH` from three characters, `LIKE` below.
  Every part must match, so `ノート welcome` needs both.
- Best match first: `bm25(fts, 5, 1)`, so a match in the name outranks one in the text;
  ties by path. A query of unsegmented text only is ordered by path.
- The snippet is FTS5's `snippet(fts, 1, …)` on the text (24 tokens, `…` where it was
  cut, line breaks as spaces), with the matched words as UTF-16 `marks`. A hit found only
  through `fts_cjk` gets a snippet cut from the text around the first match, in Rust, at
  most 48 characters before and 96 after within the line. `title` is the note's name.
- A snippet is cut around the words `fts` matched; when a query mixes both kinds the
  unsegmented run is marked only if it falls inside that window.
- The snippet has no position in the note. A panel that opens the note finds the match
  with the editor's own search, or a later row adds `span` to the hit.

### Unlinked mentions

Obsidian lists the notes that write a note's name or alias without linking it.
`unlinked_mentions(id)`:

1. Names are the note's name and its aliases, once each without case.
2. Candidates are the notes whose `fts` text holds the name as a phrase (through `fts_cjk`
   for unsegmented names), other than the note itself; the first 300 by path are read.
3. Each candidate's text is parsed once and scanned for the names: whole words without
   case (scripts without spaces need no boundary), leaving out the properties, links,
   embeds, tags and link reference definitions (`[ref]: Welcome.md`). Where a name and a
   longer name overlap (`Ada` in `Ada Lovelace`) the longer wins.
4. Each mention has the name that matched, its `span`, and the line around it as a
   `Snippet` with the mention marked.

A note that links to the target and also mentions it in plain text is listed for that
plain text, one mention at a time. Not matched: spellings that differ only in Unicode
normalization (the scan folds case, not NFC), and text inside code blocks is not left out.

### The graph

`graph(options)` (row P5-06) is what the graph view draws: the vault's files and the links
between them, computed from `file` and `link` in one pass and never stored.

1. **Nodes.** Every note, in path order; attachments (any file that is not a note) when
   `showAttachments` is set; then one node per unresolved link name, by name key, when
   `showUnresolved` is set. Links to one missing name written in several ways (`[[Ghost]]`,
   `[[ghost]]`, `[[Folder/Ghost]]`) are one node, labelled with the smallest spelling.
2. **Edges.** One per (note, target) pair, directed, with `links` (body links and property
   links) and `embeds` counted apart. A note's link to itself is not an edge. An edge needs
   both ends shown.
3. **Orphans.** After the filters above, a node with no edge is an orphan; `showOrphans`
   off drops it. A note whose only links go to hidden attachments or unresolved names is an
   orphan too, as in Obsidian.
4. **Tag filter.** `tag` keeps the notes that use the tag or a nested tag (the rule of
   `files_with_tag`), and what they link to; edges from or to other notes go.
5. **Order.** Nodes as in 1, edges by `(source, target)`: the same vault and options give
   the same bytes. Obsidian's "Tags" nodes, "Existing files only" and search filter are not
   modelled; "Existing files only" is `showUnresolved: false`.

### How it is checked

`fixtures/vaults/expected-queries.json` holds what Obsidian shows for the sample vault,
written by reading the notes and not by running the code (the header of the file says
how each part was derived), and `expected-links.json` gives the link relation:

| Check | Command |
|---|---|
| Backlinks of 13 files against the file, and of every file of the vault against the inverse of `expected-links.json` (self links left out); outgoing and unresolved links of every note, on the three test backends | `cargo test -p robsidian-core --lib links::tests::queries` |
| Tags: 101 tags with counts and notes, nested tags counted under their parents, case folded; files for 16 tags | same |
| Outlines of 9 notes (one empty) (levels, plain text, lines, UTF-16 spans); aliases of the vault; tasks of 4 notes (and one empty) with status, depth and line; mentions of 4 notes | same |
| Search: 23 queries as sets of notes (diacritics, phrases, prefixes, scripts without spaces, mixed, empty); snippets and marks; limit and ranking | same |
| Edits, renames, deletes and a reopen change the answers as they should | same |
| The graph of the sample vault against `expected-links.json`: every edge of the table, with its link and embed counts, and nothing else; the nodes; the filters; orphans, unresolved names and tags in a small vault (P5-06) | `cargo test -p robsidian-core --lib links::tests::graph` |
| The requests through the dispatcher | `cargo test -p robsidian-core --lib protocol::vault_tests::index_queries` |
| The queries on the browser's SQLite (FTS5 `snippet`, `bm25`, trigram) | `scripts/test-wasm-browser.sh --test index_browser` |
| The typed client | `pnpm vitest run src/core/client.test.ts` in `apps/web` |

Where reading the notes disagreed with the first run, the notes were read again: the
fixture's `#span-tag` in inline HTML (`<span>html #span-tag</span>`) is a tag, since only
HTML blocks are skipped; and `gra` also finds `Grandchild` in the tasks note.

## Changes to other notes

| Note | Was | Now |
|---|---|---|
| storage.md | "P1-04a: the index lives in the `StateStore` database and commits with the note on the web"; `index::update(tx, …)` in the colocated write; "P1-04a appends version 3" | The index is an in-memory database of its own, rebuilt at open; no state migration |
| core-api.md, `IndexUpdated` | `ids` unspecified | The files whose index rows changed and those whose backlinks changed |
| core-api.md, `Vault::ready` | "Resolves when the first scan and index build are done" | Unchanged; now true |
| core-api.md, `Vault` and the type tables | "P1-04b, P1-06c: suggest_links, search, backlinks"; `SearchHit`, `LinkRef`, outline and tag records reserved | The ten queries above and their records are listed; `suggest_links` and `resolve_link` stay P1-06c's |
| worker-protocol.md | no index requests | Ten read requests and eight replies |

## Open questions

1. Persist the index (P2-05 natively, the web after P1-16b)? See
   [Persisted or rebuilt](#persisted-or-rebuilt-the-open-decision).
2. `[[..]]` and `[[.]]` stay unresolved in the index. If they matter, the index looks
   them up by folder name, outside the candidates.
3. Editor updates are indexed one by one. If P1-05a sends an update per keystroke, the
   index of a very long note (200 KB) costs about ten times the 20 KB numbers per
   keystroke; a short coalescing delay in `apply_local_update` would fix it.
4. Tag extraction follows the parser's rules (P0-04): the fixture's `#trailing/` is the tag
   `trailing`, and `#🚀` is a tag. The counts here inherit whatever those rules decide.
5. A search hit has no position in the note; a later row may add the span of the first
   match (it needs the match offsets FTS5 does not give).
