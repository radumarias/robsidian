//! Queries on the index (row P1-04b, docs/design/index.md, "Queries").
//!
//! Every function runs on the index's connection (`Index::read`, or through
//! `Vault::query_index`, which waits for the first build) and takes the ids the API uses;
//! an id the index does not hold gives no rows. Positions are UTF-16 code units, `line` is
//! 1-based, as everywhere on the API.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use rusqlite::types::{Type, Value};
use rusqlite::{Connection, Row, params, params_from_iter};

use super::cjk;
use super::keys::{tag_key, text_key};
use super::schema::{KIND_EMBED, KIND_PROPERTY, SYNTAX_MARKDOWN};
use crate::api::{
    AliasRef, FileId, FileRef, Heading, LinkKind, LinkOrigin, LinkRef, LinkTarget, Mention,
    SearchHit, Snippet, SnippetMark, Span, TagCount, Task, TaskRef, VaultPath,
};
use crate::markdown::parse_note;

type Res<T> = rusqlite::Result<T>;

/// The most hits `search` returns, whatever the caller asks for.
pub(crate) const MAX_HITS: u32 = 500;

/// The most notes `unlinked_mentions` reads: the first by path.
const MAX_MENTION_NOTES: usize = 300;

fn bad(i: usize, what: &str, s: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(i, Type::Text, format!("bad {what}: {s}").into())
}

fn id_at(r: &Row<'_>, i: usize) -> Res<FileId> {
    let s: String = r.get(i)?;
    FileId::parse(&s).map_err(|_| bad(i, "file id", &s))
}

fn opt_id_at(r: &Row<'_>, i: usize) -> Res<Option<FileId>> {
    let s: Option<String> = r.get(i)?;
    s.map(|s| FileId::parse(&s).map_err(|_| bad(i, "file id", &s)))
        .transpose()
}

fn path_at(r: &Row<'_>, i: usize) -> Res<VaultPath> {
    let s: String = r.get(i)?;
    VaultPath::new(s.as_str()).map_err(|_| bad(i, "path", &s))
}

fn opt_path_at(r: &Row<'_>, i: usize) -> Res<Option<VaultPath>> {
    let s: Option<String> = r.get(i)?;
    s.map(|s| VaultPath::new(s.as_str()).map_err(|_| bad(i, "path", &s)))
        .transpose()
}

fn num_at(r: &Row<'_>, i: usize) -> Res<usize> {
    Ok(usize::try_from(r.get::<_, i64>(i)?).unwrap_or(0))
}

fn id_text(id: FileId) -> Value {
    Value::Text(id.to_string())
}

// Links.

const LINK_SELECT: &str = "SELECT s.file_id, s.path, l.kind, l.syntax, l.target, l.heading,
        l.block, l.alias, l.prop, l.line, l.start, l.end, d.file_id, d.path
    FROM link l JOIN file s ON s.id = l.note LEFT JOIN file d ON d.id = l.dst";

/// Source path, then the body in document order, then property links in index order.
const LINK_ORDER: &str = "ORDER BY s.path, l.start IS NULL, l.start, l.rowid";

fn links(conn: &Connection, filter: &str, params: Vec<Value>) -> Res<Vec<LinkRef>> {
    let sql = format!("{LINK_SELECT} WHERE {filter} {LINK_ORDER}");
    conn.prepare(&sql)?
        .query_map(params_from_iter(params), |r| {
            let kind: i64 = r.get(2)?;
            let syntax: i64 = r.get(3)?;
            let start: Option<i64> = r.get(10)?;
            let end: Option<i64> = r.get(11)?;
            let span = match (start, end) {
                (Some(start), Some(end)) => Some(Span {
                    start: usize::try_from(start).unwrap_or(0),
                    end: usize::try_from(end).unwrap_or(0),
                    line: num_at(r, 9)?,
                }),
                _ => None,
            };
            Ok(LinkRef {
                from: id_at(r, 0)?,
                from_path: path_at(r, 1)?,
                origin: match kind {
                    KIND_EMBED => LinkOrigin::Embed,
                    KIND_PROPERTY => LinkOrigin::Property,
                    _ => LinkOrigin::Link,
                },
                syntax: if syntax == SYNTAX_MARKDOWN {
                    LinkKind::Markdown
                } else {
                    LinkKind::Wiki
                },
                target: LinkTarget {
                    path: r.get(4)?,
                    heading: r.get(5)?,
                    block: r.get(6)?,
                },
                alias: r.get(7)?,
                property: r.get(8)?,
                to: opt_id_at(r, 12)?,
                to_path: opt_path_at(r, 13)?,
                span,
            })
        })?
        .collect()
}

const NOTE_ROW: &str = "(SELECT id FROM file WHERE file_id = ?1)";

/// The links to `id` from other notes. A link of a note to itself is not a backlink.
pub(crate) fn backlinks(conn: &Connection, id: FileId) -> Res<Vec<LinkRef>> {
    links(
        conn,
        &format!("l.dst = {NOTE_ROW} AND l.note != l.dst"),
        vec![id_text(id)],
    )
}

/// The links, embeds and property links of `id`, resolved or not.
pub(crate) fn outgoing_links(conn: &Connection, id: FileId) -> Res<Vec<LinkRef>> {
    links(conn, &format!("l.note = {NOTE_ROW}"), vec![id_text(id)])
}

/// The links that resolve to no file: of one note, or of the whole vault.
pub(crate) fn unresolved_links(conn: &Connection, id: Option<FileId>) -> Res<Vec<LinkRef>> {
    match id {
        Some(id) => links(
            conn,
            &format!("l.dst IS NULL AND l.note = {NOTE_ROW}"),
            vec![id_text(id)],
        ),
        None => links(conn, "l.dst IS NULL", Vec::new()),
    }
}

// Tags.

#[derive(Default)]
struct TagAgg {
    count: u32,
    notes: HashSet<i64>,
    /// Spellings, counted.
    names: HashMap<String, u32>,
}

/// Every tag of the vault with its count. A tag counts under each of its parents, and
/// tags compare without case.
pub(crate) fn tags(conn: &Connection) -> Res<Vec<TagCount>> {
    let mut agg: BTreeMap<String, TagAgg> = BTreeMap::new();
    let mut stmt =
        conn.prepare("SELECT key, name, note, count(*) FROM tag GROUP BY key, name, note")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, u32>(3)?,
        ))
    })?;
    for row in rows {
        let (key, name, note, n) = row?;
        // The tag itself and every parent: `a/b/c` ends at each `/` and at its end.
        let mut ends: Vec<usize> = key
            .match_indices('/')
            .map(|(i, _)| i)
            .filter(|&i| i > 0 && !key[..i].ends_with('/'))
            .collect();
        ends.push(key.len());
        for end in ends {
            let segments = key[..end].matches('/').count() + 1;
            let spelling = name.split('/').take(segments).collect::<Vec<_>>().join("/");
            let entry = agg.entry(key[..end].to_owned()).or_default();
            entry.count += n;
            entry.notes.insert(note);
            *entry.names.entry(spelling).or_default() += n;
        }
    }
    Ok(agg
        .into_values()
        .map(|a| {
            let name = a
                .names
                .into_iter()
                .max_by(|(an, ac), (bn, bc)| ac.cmp(bc).then_with(|| bn.cmp(an)))
                .map_or_default(|(name, _)| name);
            TagCount {
                name,
                count: a.count,
                notes: u32::try_from(a.notes.len()).unwrap_or(u32::MAX),
            }
        })
        .collect())
}

/// The notes that use `tag` or a child of it, in path order. `tag` may start with `#`.
pub(crate) fn files_with_tag(conn: &Connection, tag: &str) -> Res<Vec<FileRef>> {
    let key = tag_key(tag.trim().trim_start_matches('#'));
    if key.is_empty() {
        return Ok(Vec::new());
    }
    // Children are the keys from `key/` up to `key0` ('0' follows '/').
    conn.prepare(
        "SELECT DISTINCT f.file_id, f.path FROM tag t JOIN file f ON f.id = t.note
         WHERE t.key = ?1 OR (t.key >= ?2 AND t.key < ?3) ORDER BY f.path",
    )?
    .query_map(params![key, format!("{key}/"), format!("{key}0")], |r| {
        Ok(FileRef {
            id: id_at(r, 0)?,
            path: path_at(r, 1)?,
        })
    })?
    .collect()
}

// Aliases, headings, tasks.

/// The aliases of one note, or of every note, in alias order.
pub(crate) fn aliases(conn: &Connection, id: Option<FileId>) -> Res<Vec<AliasRef>> {
    let mut sql =
        String::from("SELECT a.name, f.file_id, f.path FROM alias a JOIN file f ON f.id = a.note");
    let mut params = Vec::new();
    if let Some(id) = id {
        sql.push_str(" WHERE f.file_id = ?1");
        params.push(id_text(id));
    }
    sql.push_str(" ORDER BY a.key, f.path, a.name");
    conn.prepare(&sql)?
        .query_map(params_from_iter(params), |r| {
            Ok(AliasRef {
                alias: r.get(0)?,
                id: id_at(r, 1)?,
                path: path_at(r, 2)?,
            })
        })?
        .collect()
}

/// The headings of a note in document order.
pub(crate) fn outline(conn: &Connection, id: FileId) -> Res<Vec<Heading>> {
    conn.prepare(&format!(
        "SELECT level, text, line, start, end FROM heading WHERE note = {NOTE_ROW} ORDER BY start"
    ))?
    .query_map([id.to_string()], |r| {
        Ok(Heading {
            level: u8::try_from(r.get::<_, i64>(0)?).unwrap_or(1),
            text: r.get(1)?,
            span: Span {
                line: num_at(r, 2)?,
                start: num_at(r, 3)?,
                end: num_at(r, 4)?,
            },
        })
    })?
    .collect()
}

/// The tasks of one note, or of every note, in path and document order.
pub(crate) fn tasks(conn: &Connection, id: Option<FileId>) -> Res<Vec<TaskRef>> {
    let mut sql = String::from(
        "SELECT f.file_id, f.path, t.status, t.checked, t.text, t.depth, t.line, t.start, t.end
         FROM task t JOIN file f ON f.id = t.note",
    );
    let mut params = Vec::new();
    if let Some(id) = id {
        sql.push_str(" WHERE f.file_id = ?1");
        params.push(id_text(id));
    }
    sql.push_str(" ORDER BY f.path, t.start");
    conn.prepare(&sql)?
        .query_map(params_from_iter(params), |r| {
            let status: String = r.get(2)?;
            Ok(TaskRef {
                id: id_at(r, 0)?,
                path: path_at(r, 1)?,
                task: Task {
                    status: status.chars().next().unwrap_or(' '),
                    checked: r.get::<_, i64>(3)? != 0,
                    text: r.get(4)?,
                    depth: num_at(r, 5)?,
                    span: Span {
                        line: num_at(r, 6)?,
                        start: num_at(r, 7)?,
                        end: num_at(r, 8)?,
                    },
                },
            })
        })?
        .collect()
}

// Snippets.

/// The UTF-16 offset of byte `at` in `text`.
fn utf16_at(text: &str, at: usize) -> usize {
    text[..at].encode_utf16().count()
}

fn marks_of(text: &str, ranges: &[Range<usize>], shift: usize) -> Vec<SnippetMark> {
    let unit = |n: usize| u32::try_from(n + shift).unwrap_or(u32::MAX);
    ranges
        .iter()
        .map(|r| SnippetMark {
            start: unit(utf16_at(text, r.start)),
            end: unit(utf16_at(text, r.end)),
        })
        .collect()
}

/// Where each needle occurs in `text` (exactly), sorted, overlaps merged.
fn occurrences(text: &str, needles: &[String]) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = needles
        .iter()
        .filter(|n| !n.is_empty())
        .flat_map(|n| text.match_indices(n.as_str()).map(|(i, m)| i..i + m.len()))
        .collect();
    found.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in found {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

/// The text FTS5's `snippet()` returns, with `\u{1}` and `\u{2}` around matches, as a
/// snippet; line breaks become spaces.
fn parse_fts_snippet(raw: &str) -> Snippet {
    let mut text = String::with_capacity(raw.len());
    let mut marks = Vec::new();
    let mut at = 0u32;
    let mut open = 0u32;
    for c in raw.chars() {
        match c {
            '\u{1}' => open = at,
            '\u{2}' => marks.push(SnippetMark {
                start: open,
                end: at,
            }),
            c => {
                text.push(if c == '\n' || c == '\r' { ' ' } else { c });
                at += u32::try_from(c.len_utf16()).unwrap_or(1);
            }
        }
    }
    Snippet { text, marks }
}

const BEFORE: usize = 48;
const AFTER: usize = 96;

/// The line around `focus`, cut to a window of at most 48 characters before it and 96
/// after, with `…` where it was cut. Every exact occurrence of a needle inside the window
/// is marked.
fn excerpt(text: &str, focus: &Range<usize>, needles: &[String]) -> Snippet {
    let line_start = text[..focus.start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[focus.end..]
        .find('\n')
        .map_or(text.len(), |i| focus.end + i);
    let line_end = if line_end > focus.end && text[..line_end].ends_with('\r') {
        line_end - 1
    } else {
        line_end
    };
    let mut start = focus.start;
    for (i, _) in text[line_start..focus.start]
        .char_indices()
        .rev()
        .take(BEFORE)
    {
        start = line_start + i;
    }
    let mut end = focus.end;
    for (i, c) in text[focus.end..line_end].char_indices().take(AFTER) {
        end = focus.end + i + c.len_utf8();
    }
    let window = text[start..end].trim_end_matches('\r');
    let lead = start > line_start;
    let mut out = String::new();
    if lead {
        out.push('…');
    }
    out.push_str(window);
    if end < line_end {
        out.push('…');
    }
    let marks = marks_of(window, &occurrences(window, needles), usize::from(lead));
    Snippet { text: out, marks }
}

// The query language: words, `"phrases"`, and nothing else.

/// A query split by where each part is looked up.
#[derive(Debug, Default, PartialEq, Eq)]
struct Parsed {
    /// FTS5 expressions for `fts`: a prefix match for a word, a phrase for a quoted text.
    latin: Vec<String>,
    /// Runs of text in scripts written without spaces, for `fts_cjk`.
    cjk: Vec<String>,
}

/// Splits `s` into runs of unsegmented text (`true`) and the rest (`false`).
fn runs_of(s: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    for c in s.chars() {
        let kind = cjk::unsegmented(c);
        match out.last_mut() {
            Some((k, text)) if *k == kind => text.push(c),
            _ => out.push((kind, c.to_string())),
        }
    }
    out
}

fn has_word(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

fn parse_query(query: &str) -> Parsed {
    let mut tokens: Vec<(String, bool)> = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut flush = |cur: &mut String, quoted: bool| {
        let t = cur.trim();
        if !t.is_empty() {
            tokens.push((t.to_owned(), quoted));
        }
        cur.clear();
    };
    for c in query.chars() {
        if c == '"' {
            flush(&mut cur, quoted);
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            flush(&mut cur, quoted);
        } else {
            cur.push(c);
        }
    }
    flush(&mut cur, quoted);

    let mut parsed = Parsed::default();
    for (token, quoted) in tokens {
        let mut phrase: Vec<String> = Vec::new();
        for (is_cjk, text) in runs_of(&token) {
            if is_cjk {
                parsed.cjk.push(text);
            } else if quoted {
                phrase.push(text);
            } else if has_word(&text) {
                parsed.latin.push(format!("\"{text}\" *"));
            }
        }
        let phrase = phrase.join(" ");
        if quoted && has_word(&phrase) {
            parsed.latin.push(format!("\"{}\"", phrase.trim()));
        }
    }
    parsed
}

/// The `FROM … WHERE …` of a query for notes that match, and its parameters. It joins
/// `file f` and `fts`, so the select list can use both.
fn plan(parsed: &Parsed) -> (String, Vec<Value>) {
    let mut params = Vec::new();
    let mut sql = if parsed.latin.is_empty() {
        String::from("file f JOIN fts ON fts.rowid = f.id WHERE 1")
    } else {
        params.push(Value::Text(parsed.latin.join(" ")));
        String::from("fts JOIN file f ON f.id = fts.rowid WHERE fts MATCH ?")
    };
    for term in &parsed.cjk {
        if term.chars().count() >= 3 {
            sql.push_str(" AND f.id IN (SELECT rowid FROM fts_cjk WHERE fts_cjk MATCH ?)");
            params.push(Value::Text(format!("\"{term}\"")));
        } else {
            sql.push_str(" AND f.id IN (SELECT rowid FROM fts_cjk WHERE text LIKE ?)");
            params.push(Value::Text(format!("%{term}%")));
        }
    }
    (sql, params)
}

/// Full-text search over the notes' names and texts.
///
/// Every word of the query must match, as the start of a word, in the name or the text;
/// a `"quoted phrase"` must match as written. Case and diacritics do not matter. Text in
/// scripts without spaces (Chinese, Japanese, Korean, Thai and others) matches as a
/// substring. Best match first (a match in the name counts more), then by path.
pub(crate) fn search(conn: &Connection, query: &str, limit: u32) -> Res<Vec<SearchHit>> {
    let parsed = parse_query(query);
    let limit = limit.min(MAX_HITS);
    if (parsed.latin.is_empty() && parsed.cjk.is_empty()) || limit == 0 {
        return Ok(Vec::new());
    }
    let (from, mut params) = plan(&parsed);
    params.push(Value::Integer(i64::from(limit)));
    let sql = if parsed.latin.is_empty() {
        format!("SELECT f.file_id, f.path, f.name, fts.body FROM {from} ORDER BY f.path LIMIT ?")
    } else {
        format!(
            "SELECT f.file_id, f.path, f.name, snippet(fts, 1, char(1), char(2), '…', 24)
             FROM {from} ORDER BY bm25(fts, 5.0, 1.0), f.path LIMIT ?"
        )
    };
    let only_cjk = parsed.latin.is_empty();
    conn.prepare(&sql)?
        .query_map(params_from_iter(params), |r| {
            let text: String = r.get(3)?;
            let snippet = if only_cjk {
                let at = parsed
                    .cjk
                    .iter()
                    .filter_map(|n| text.find(n.as_str()).map(|i| i..i + n.len()))
                    .min_by_key(|r| r.start)
                    .unwrap_or(0..0);
                excerpt(&text, &at, &parsed.cjk)
            } else {
                let mut snippet = parse_fts_snippet(&text);
                if !parsed.cjk.is_empty() {
                    // Words of the query written without spaces are marked here: the
                    // FTS5 snippet knows only the words it matched itself.
                    let found = occurrences(&snippet.text, &parsed.cjk);
                    let mut marks = marks_of(&snippet.text, &found, 0);
                    marks.extend(snippet.marks);
                    marks.sort_by_key(|m| (m.start, m.end));
                    marks.dedup();
                    snippet.marks = marks;
                }
                snippet
            };
            Ok(SearchHit {
                id: id_at(r, 0)?,
                path: path_at(r, 1)?,
                title: r.get(2)?,
                snippet,
            })
        })?
        .collect()
}

// Unlinked mentions.

/// `s` lower-cased per character, with each folded byte's source character.
fn fold(s: &str) -> (String, Vec<Range<usize>>) {
    let mut out = String::with_capacity(s.len());
    let mut map = Vec::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        let end = i + c.len_utf8();
        for l in c.to_lowercase() {
            let before = out.len();
            out.push(l);
            map.extend((before..out.len()).map(|_| i..end));
        }
    }
    (out, map)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where `needle` (already folded) occurs in `text` without case, as whole words: the
/// characters around a match are not word characters, except for scripts written without
/// spaces, which need no boundary.
fn find_words(text: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let (folded, map) = fold(text);
    let first = needle.chars().next().unwrap_or(' ');
    let last = needle.chars().next_back().unwrap_or(' ');
    folded
        .match_indices(needle)
        .filter_map(|(at, m)| {
            let start = map[at].start;
            let end = map[at + m.len() - 1].end;
            let before = text[..start].chars().next_back();
            let after = text[end..].chars().next();
            let ok_before = cjk::unsegmented(first) || !before.is_some_and(is_word);
            let ok_after = cjk::unsegmented(last) || !after.is_some_and(is_word);
            (ok_before && ok_after).then_some(start..end)
        })
        .collect()
}

/// The names a note is mentioned by: its own and its aliases, once each without case.
fn mention_names(conn: &Connection, note: i64, title: String) -> Res<Vec<String>> {
    let mut names = vec![title];
    for alias in conn
        .prepare("SELECT name FROM alias WHERE note = ?1")?
        .query_map([note], |r| r.get::<_, String>(0))?
    {
        names.push(alias?);
    }
    let mut seen = HashSet::new();
    names.retain(|n| !n.trim().is_empty() && seen.insert(text_key(n)));
    Ok(names)
}

/// The notes (other than `note`) whose text holds one of `names`, as `(path, id, text)`,
/// the first `MAX_MENTION_NOTES` by path.
fn mention_candidates(
    conn: &Connection,
    note: i64,
    names: &[String],
) -> Res<Vec<(String, FileId, String)>> {
    let mut rows: HashSet<i64> = HashSet::new();
    for name in names {
        let parsed = parse_query(&format!("\"{}\"", name.replace('"', " ")));
        if parsed.latin.is_empty() && parsed.cjk.is_empty() {
            continue;
        }
        let (from, mut params) = plan(&parsed);
        params.push(Value::Integer(
            i64::try_from(MAX_MENTION_NOTES).unwrap_or(300),
        ));
        let sql = format!("SELECT f.id FROM {from} AND f.id != {note} LIMIT ?");
        for row in conn
            .prepare(&sql)?
            .query_map(params_from_iter(params), |r| r.get::<_, i64>(0))?
        {
            rows.insert(row?);
        }
    }
    let mut notes = Vec::new();
    for row in rows {
        let found = conn
            .prepare(
                "SELECT f.path, f.file_id, fts.body FROM file f JOIN fts ON fts.rowid = f.id
                 WHERE f.id = ?1",
            )?
            .query_map([row], |r| {
                Ok((r.get::<_, String>(0)?, id_at(r, 1)?, r.get::<_, String>(2)?))
            })?
            .next()
            .transpose()?;
        notes.extend(found);
    }
    notes.sort_by(|a, b| a.0.cmp(&b.0));
    notes.truncate(MAX_MENTION_NOTES);
    Ok(notes)
}

/// The byte ranges of a note's text that can hold no mention: the properties, links,
/// embeds, tags and link reference definitions (`[ref]: Welcome.md`).
fn no_mention_ranges(body: &str) -> Vec<Range<usize>> {
    let meta = parse_note(body);
    let mut skip: Vec<Range<usize>> = meta
        .links
        .iter()
        .chain(&meta.embeds)
        .map(|l| l.span.start..l.span.end)
        .chain(meta.tags.iter().map(|t| t.span.start..t.span.end))
        .collect();
    skip.extend(meta.frontmatter.iter().map(|f| f.span.start..f.span.end));
    let mut at = 0;
    for line in body.split_inclusive('\n') {
        let text = line.trim_start_matches(' ');
        if line.len() - text.len() < 4
            && text.starts_with('[')
            && !text.starts_with("[^")
            && text.contains("]:")
        {
            skip.push(at..at + line.len());
        }
        at += line.len();
    }
    skip
}

/// The places other notes write the name or an alias of note `id` as plain text, in path
/// and document order.
///
/// A match is a whole word (or a run of unsegmented script), without case. Text inside
/// the properties, a link (a reference definition too), an embed or a tag is not a
/// mention, and neither is anything in the note itself. Only the first 300 notes (by
/// path) that contain a name are read.
pub(crate) fn unlinked_mentions(conn: &Connection, id: FileId) -> Res<Vec<Mention>> {
    let Some((note, title)) = conn
        .prepare("SELECT id, name FROM file WHERE file_id = ?1")?
        .query_map([id.to_string()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?
        .next()
        .transpose()?
    else {
        return Ok(Vec::new());
    };
    let names = mention_names(conn, note, title)?;
    let folded: Vec<(String, &String)> = names
        .iter()
        .map(|n| (n.chars().flat_map(char::to_lowercase).collect(), n))
        .collect();

    let mut out = Vec::new();
    for (path, from, body) in mention_candidates(conn, note, &names)? {
        let Ok(path) = VaultPath::new(path.as_str()) else {
            continue;
        };
        let skip = no_mention_ranges(&body);
        let mut found: Vec<(Range<usize>, &String)> = Vec::new();
        for (needle, name) in &folded {
            for r in find_words(&body, needle) {
                if !skip.iter().any(|s| r.start < s.end && s.start < r.end) {
                    found.push((r, name));
                }
            }
        }
        // The longest name at each place wins: `Ada Lovelace` over its alias `Ada`.
        found.sort_by(|a, b| {
            a.0.start
                .cmp(&b.0.start)
                .then_with(|| b.0.end.cmp(&a.0.end))
        });
        let mut until = 0;
        for (r, name) in found {
            if r.start < until {
                continue;
            }
            until = r.end;
            let start = utf16_at(&body, r.start);
            out.push(Mention {
                id: from,
                path: path.clone(),
                name: name.clone(),
                span: Span {
                    start,
                    end: start + body[r.clone()].encode_utf16().count(),
                    line: 1 + body[..r.start].matches('\n').count(),
                },
                context: excerpt(&body, &r, &[body[r.clone()].to_owned()]),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_split_into_words_phrases_and_unsegmented_runs() {
        let p = parse_query("meet 会議 \"to do\" 東京a");
        assert_eq!(p.latin, ["\"meet\" *", "\"to do\"", "\"a\" *"]);
        assert_eq!(p.cjk, ["会議", "東京"]);
        assert_eq!(parse_query("  - & "), Parsed::default());
        // An unclosed quote is a phrase to the end.
        assert_eq!(parse_query("\"to do").latin, ["\"to do\""]);
    }

    #[test]
    fn mentions_match_whole_words_without_case() {
        let (f, _) = fold("Plan");
        assert_eq!(find_words("The plan, a Plan; planet; replan", &f).len(), 2);
        assert_eq!(find_words("東京の会議", "会議").len(), 1);
        assert_eq!(find_words("İstanbul plan", "plan"), vec![10..14]);
    }

    #[test]
    fn excerpts_cut_a_line_and_mark_in_utf16() {
        let text = "first line\nsome text with 😀 plan inside and more\nlast";
        let at = text.find("plan").unwrap();
        let s = excerpt(text, &(at..at + 4), &["plan".to_owned()]);
        assert_eq!(s.text, "some text with 😀 plan inside and more");
        // The emoji is two UTF-16 units.
        assert_eq!(s.marks, [SnippetMark { start: 18, end: 22 }]);
        let long = format!("{} plan {}", "a".repeat(100), "b".repeat(200));
        let at = long.find("plan").unwrap();
        let s = excerpt(&long, &(at..at + 4), &["plan".to_owned()]);
        assert!(s.text.starts_with('…') && s.text.ends_with('…'));
        let m = s.marks[0];
        let units: Vec<u16> = s.text.encode_utf16().collect();
        assert_eq!(
            String::from_utf16(&units[m.start as usize..m.end as usize]).unwrap(),
            "plan"
        );
    }

    #[test]
    fn fts_snippets_become_marks() {
        let s = parse_fts_snippet("…a \u{1}b\u{2}c d\u{1}e\u{2}\nf");
        assert_eq!(s.text, "…a bc de f");
        assert_eq!(
            s.marks,
            [
                SnippetMark { start: 3, end: 4 },
                SnippetMark { start: 7, end: 8 }
            ]
        );
    }
}
