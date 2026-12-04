//! A note's metadata as index rows, and the diff of a note's stored rows against new ones.

use std::collections::HashMap;

use rusqlite::types::{ToSqlOutput, Value, ValueRef};
use rusqlite::{Connection, ToSql, params_from_iter};

use super::keys::{link_key, loose, tag_key, text_key};
use super::schema::{
    KIND_EMBED, KIND_LINK, KIND_PROPERTY, NOTE_TABLES, PROP_BOOL, PROP_EMPTY, PROP_NUMBER,
    PROP_OBJECT, PROP_TEXT, SYNTAX_MARKDOWN, SYNTAX_WIKI,
};
use crate::markdown::{Link, LinkKind, LinkTarget, NoteMetadata, PropertyValue, Span};

/// One column value. Index rows hold only integers, text and null, so a row can be hashed
/// and compared.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Cell {
    Null,
    Int(i64),
    /// A real number, as the bits of the `f64` so that a row can be hashed (`prop.num`).
    Real(u64),
    Text(String),
}

impl ToSql for Cell {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Self::Null => ToSqlOutput::Owned(Value::Null),
            Self::Int(i) => ToSqlOutput::Owned(Value::Integer(*i)),
            Self::Real(bits) => ToSqlOutput::Owned(Value::Real(f64::from_bits(*bits))),
            Self::Text(s) => ToSqlOutput::Borrowed(ValueRef::Text(s.as_bytes())),
        })
    }
}

impl Cell {
    fn read(value: ValueRef<'_>) -> Self {
        match value {
            ValueRef::Integer(i) => Self::Int(i),
            ValueRef::Text(t) | ValueRef::Blob(t) => {
                Self::Text(String::from_utf8_lossy(t).into_owned())
            }
            ValueRef::Real(r) => Self::Real(r.to_bits()),
            ValueRef::Null => Self::Null,
        }
    }

    fn opt(s: Option<&str>) -> Self {
        s.map_or(Self::Null, |s| Self::Text(s.to_owned()))
    }

    fn text(s: &str) -> Self {
        Self::Text(s.to_owned())
    }

    fn int(i: impl TryInto<i64>) -> Self {
        Self::Int(i.try_into().unwrap_or(i64::MAX))
    }
}

/// A row without its `note` column, in the column order of [`NOTE_TABLES`].
pub(crate) type Row = Vec<Cell>;

/// A link row before its `dst` is known: what the resolver needs.
pub(crate) struct PendingLink {
    /// The row, with `dst` (index [`DST`]) still null.
    pub(crate) row: Row,
    /// The target's path part.
    pub(crate) target: String,
}

/// Where `dst` sits in a link row.
pub(crate) const DST: usize = 8;

/// The rows of one note, per table, in the order of [`NOTE_TABLES`] (links apart, since
/// they still need resolving).
pub(crate) struct NoteRows {
    pub(crate) links: Vec<PendingLink>,
    /// tag, alias, heading, task, prop.
    pub(crate) others: [Vec<Row>; 5],
}

fn span_cells(span: Option<&Span>) -> [Cell; 3] {
    match span {
        Some(s) => [Cell::int(s.line), Cell::int(s.start), Cell::int(s.end)],
        None => [Cell::Null, Cell::Null, Cell::Null],
    }
}

fn link_row(
    kind: i64,
    syntax: i64,
    target: &LinkTarget,
    alias: Option<&str>,
    prop: Option<&str>,
    span: Option<&Span>,
) -> PendingLink {
    let [line, start, end] = span_cells(span);
    PendingLink {
        row: vec![
            Cell::Int(kind),
            Cell::Int(syntax),
            Cell::text(&target.path),
            Cell::opt(target.heading.as_deref()),
            Cell::opt(target.block.as_deref()),
            Cell::opt(alias),
            Cell::opt(prop),
            Cell::Text(link_key(&target.path)),
            Cell::Null,
            line,
            start,
            end,
        ],
        target: target.path.clone(),
    }
}

fn body_link(kind: i64, link: &Link) -> PendingLink {
    let syntax = match link.kind {
        LinkKind::Wiki => SYNTAX_WIKI,
        LinkKind::Markdown => SYNTAX_MARKDOWN,
    };
    link_row(
        kind,
        syntax,
        &link.target,
        link.alias.as_deref(),
        None,
        Some(&link.span),
    )
}

/// The rows of a note's metadata. Spans must already be UTF-16.
pub(crate) fn note_rows(meta: &NoteMetadata) -> NoteRows {
    let mut links: Vec<PendingLink> = meta.links.iter().map(|l| body_link(KIND_LINK, l)).collect();
    links.extend(meta.embeds.iter().map(|l| body_link(KIND_EMBED, l)));
    links.extend(meta.property_links.iter().map(|p| {
        link_row(
            KIND_PROPERTY,
            SYNTAX_WIKI,
            &p.target,
            p.alias.as_deref(),
            Some(&p.key),
            None,
        )
    }));

    let mut tags: Vec<Row> = meta
        .frontmatter_tags
        .iter()
        .map(|t| {
            let [line, start, end] = span_cells(None);
            vec![
                Cell::text(t),
                Cell::Text(tag_key(t)),
                Cell::Int(0),
                line,
                start,
                end,
            ]
        })
        .collect();
    tags.extend(meta.tags.iter().map(|t| {
        let [line, start, end] = span_cells(Some(&t.span));
        vec![
            Cell::text(&t.name),
            Cell::Text(tag_key(&t.name)),
            Cell::Int(1),
            line,
            start,
            end,
        ]
    }));
    let aliases = meta
        .aliases
        .iter()
        .map(|a| vec![Cell::text(a), Cell::Text(text_key(a))])
        .collect();
    let headings = meta
        .headings
        .iter()
        .map(|h| {
            let [line, start, end] = span_cells(Some(&h.span));
            vec![Cell::int(h.level), Cell::text(&h.text), line, start, end]
        })
        .collect();
    let tasks = meta
        .tasks
        .iter()
        .map(|t| {
            let [line, start, end] = span_cells(Some(&t.span));
            vec![
                Cell::Text(t.status.to_string()),
                Cell::Int(i64::from(t.checked)),
                Cell::text(&t.text),
                Cell::int(t.depth),
                line,
                start,
                end,
            ]
        })
        .collect();
    NoteRows {
        links,
        others: [tags, aliases, headings, tasks, prop_rows(meta)],
    }
}

/// One `prop` row of a value: its kind, text, loose text and number.
#[allow(clippy::cast_precision_loss)]
fn prop_row(name: &str, value: &PropertyValue) -> Row {
    let (kind, text, num) = match value {
        PropertyValue::Null => (PROP_EMPTY, None, None),
        PropertyValue::Bool(b) => (PROP_BOOL, Some(b.to_string()), None),
        PropertyValue::Integer(n) => (PROP_NUMBER, Some(n.to_string()), Some(*n as f64)),
        PropertyValue::Float(n) => (
            PROP_NUMBER,
            Some(n.to_string()),
            n.is_finite().then_some(*n),
        ),
        PropertyValue::String(s) => (PROP_TEXT, Some(s.clone()), None),
        PropertyValue::List(_) | PropertyValue::Map(_) => (PROP_OBJECT, None, None),
    };
    vec![
        Cell::text(name),
        Cell::Text(text_key(name)),
        Cell::Int(kind),
        Cell::opt(text.as_deref()),
        text.as_deref().map_or(Cell::Null, |t| Cell::Text(loose(t))),
        num.map_or(Cell::Null, |n| Cell::Real(n.to_bits())),
    ]
}

/// The rows of the frontmatter's properties: one per scalar, one per item of a list, and
/// one for an empty value.
fn prop_rows(meta: &NoteMetadata) -> Vec<Row> {
    let Some(fm) = &meta.frontmatter else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for (name, value) in &fm.properties {
        match value {
            PropertyValue::List(items) if items.is_empty() => {
                rows.push(prop_row(name, &PropertyValue::Null));
            }
            PropertyValue::List(items) => {
                rows.extend(items.iter().map(|item| prop_row(name, item)));
            }
            other => rows.push(prop_row(name, other)),
        }
    }
    rows
}

/// The stored rows of one note in `table`, with their rowids.
pub(crate) fn stored(
    conn: &Connection,
    table: &str,
    columns: &[&str],
    note: i64,
) -> rusqlite::Result<Vec<(i64, Row)>> {
    let sql = format!(
        "SELECT rowid, {} FROM {table} WHERE note = ?1",
        columns.join(", ")
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([note], |r| {
        let rowid: i64 = r.get(0)?;
        let mut row = Vec::with_capacity(columns.len());
        for i in 0..columns.len() {
            row.push(Cell::read(r.get_ref(i + 1)?));
        }
        Ok((rowid, row))
    })?;
    rows.collect()
}

/// What a diff wrote.
#[derive(Default)]
pub(crate) struct Written {
    pub(crate) deleted: Vec<Row>,
    pub(crate) inserted: Vec<Row>,
}

/// Brings the note's rows in `table` to `new`: rows in both are left alone, stored rows
/// not in `new` are deleted, new rows not stored are inserted. Rows are compared as
/// multisets, so two equal rows (the same tag twice) count twice. `fresh` says the note
/// has no rows yet, which saves the read.
pub(crate) fn sync_table(
    conn: &Connection,
    table_index: usize,
    note: i64,
    new: Vec<Row>,
    fresh: bool,
) -> rusqlite::Result<Written> {
    let (table, columns) = NOTE_TABLES[table_index];
    let old = if fresh {
        Vec::new()
    } else {
        stored(conn, table, columns, note)?
    };
    let mut have: HashMap<Row, Vec<i64>> = HashMap::with_capacity(old.len());
    for (rowid, row) in old {
        have.entry(row).or_default().push(rowid);
    }
    let mut written = Written::default();
    let mut insert = Vec::new();
    for row in new {
        match have.get_mut(&row).and_then(Vec::pop) {
            Some(_) => {}
            None => insert.push(row),
        }
    }
    if !have.values().all(Vec::is_empty) {
        let mut del = conn.prepare_cached(&format!("DELETE FROM {table} WHERE rowid = ?1"))?;
        for (row, rowids) in have {
            for rowid in rowids {
                del.execute([rowid])?;
                written.deleted.push(row.clone());
            }
        }
    }
    if !insert.is_empty() {
        let marks = vec!["?"; columns.len() + 1].join(", ");
        let mut ins = conn.prepare_cached(&format!(
            "INSERT INTO {table} (note, {}) VALUES ({marks})",
            columns.join(", ")
        ))?;
        for row in insert {
            let note = Cell::Int(note);
            ins.execute(params_from_iter(core::iter::once(&note).chain(row.iter())))?;
            written.inserted.push(row);
        }
    }
    Ok(written)
}
