//! The index's tables (docs/design/index.md, "Schema").
//!
//! Every row a note owns carries `note`, the `file.id` of that note, so "the rows of one
//! note" is always `WHERE note = ?`. Positions are UTF-16 code units, as the editor counts
//! them; `line` is 1-based.

/// The schema version, kept in `PRAGMA user_version`. A persisted index (P2-05) whose
/// version differs is dropped and rebuilt, never migrated: it is derived data.
pub(crate) const VERSION: i64 = 2;

/// Creates every table of an empty database.
pub(crate) const SCHEMA: &str = "
CREATE TABLE file (
  id       INTEGER PRIMARY KEY,
  file_id  TEXT NOT NULL UNIQUE,
  path     TEXT NOT NULL,
  name     TEXT NOT NULL,
  name_key TEXT NOT NULL,
  is_note  INTEGER NOT NULL,
  title    TEXT,
  hash     BLOB
);
CREATE INDEX file_name_key ON file (name_key);
CREATE INDEX file_path ON file (path);

CREATE TABLE link (
  note    INTEGER NOT NULL,
  kind    INTEGER NOT NULL,
  syntax  INTEGER NOT NULL,
  target  TEXT NOT NULL,
  heading TEXT,
  block   TEXT,
  alias   TEXT,
  prop    TEXT,
  key     TEXT NOT NULL,
  dst     INTEGER,
  line    INTEGER,
  start   INTEGER,
  end     INTEGER
);
CREATE INDEX link_note ON link (note);
CREATE INDEX link_dst ON link (dst);
CREATE INDEX link_key ON link (key);

CREATE TABLE tag (
  note   INTEGER NOT NULL,
  name   TEXT NOT NULL,
  key    TEXT NOT NULL,
  inline INTEGER NOT NULL,
  line   INTEGER,
  start  INTEGER,
  end    INTEGER
);
CREATE INDEX tag_note ON tag (note);
CREATE INDEX tag_key ON tag (key);

CREATE TABLE alias (
  note INTEGER NOT NULL,
  name TEXT NOT NULL,
  key  TEXT NOT NULL
);
CREATE INDEX alias_note ON alias (note);
CREATE INDEX alias_key ON alias (key);

CREATE TABLE heading (
  note  INTEGER NOT NULL,
  level INTEGER NOT NULL,
  text  TEXT NOT NULL,
  line  INTEGER NOT NULL,
  start INTEGER NOT NULL,
  end   INTEGER NOT NULL
);
CREATE INDEX heading_note ON heading (note);

CREATE TABLE task (
  note    INTEGER NOT NULL,
  status  TEXT NOT NULL,
  checked INTEGER NOT NULL,
  text    TEXT NOT NULL,
  depth   INTEGER NOT NULL,
  line    INTEGER NOT NULL,
  start   INTEGER NOT NULL,
  end     INTEGER NOT NULL
);
CREATE INDEX task_note ON task (note);

CREATE TABLE prop (
  note  INTEGER NOT NULL,
  name  TEXT NOT NULL,
  key   TEXT NOT NULL,
  kind  INTEGER NOT NULL,
  value TEXT,
  vkey  TEXT,
  num   REAL
);
CREATE INDEX prop_note ON prop (note);
CREATE INDEX prop_key ON prop (key);

CREATE VIRTUAL TABLE fts USING fts5 (
  title,
  body,
  tokenize = 'unicode61 remove_diacritics 2'
);
CREATE VIRTUAL TABLE fts_cjk USING fts5 (
  text,
  tokenize = 'trigram'
);
";

/// The tables whose rows belong to one note, with the columns after `note` that make a
/// row. The diff of a note's rows compares these columns.
pub(crate) const NOTE_TABLES: &[(&str, &[&str])] = &[
    (
        "link",
        &[
            "kind", "syntax", "target", "heading", "block", "alias", "prop", "key", "dst", "line",
            "start", "end",
        ],
    ),
    ("tag", &["name", "key", "inline", "line", "start", "end"]),
    ("alias", &["name", "key"]),
    ("heading", &["level", "text", "line", "start", "end"]),
    (
        "task",
        &["status", "checked", "text", "depth", "line", "start", "end"],
    ),
    ("prop", &["name", "key", "kind", "value", "vkey", "num"]),
];

/// `prop.kind`: what a row's value is.
pub(crate) const PROP_EMPTY: i64 = 0;
pub(crate) const PROP_BOOL: i64 = 1;
pub(crate) const PROP_NUMBER: i64 = 2;
pub(crate) const PROP_TEXT: i64 = 3;
pub(crate) const PROP_OBJECT: i64 = 4;

/// `link.kind`.
pub(crate) const KIND_LINK: i64 = 0;
pub(crate) const KIND_EMBED: i64 = 1;
pub(crate) const KIND_PROPERTY: i64 = 2;

/// `link.syntax`.
pub(crate) const SYNTAX_WIKI: i64 = 0;
pub(crate) const SYNTAX_MARKDOWN: i64 = 1;
