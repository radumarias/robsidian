//! The executor (row P5-01c, docs/design/query-language.md, "The plan").
//!
//! It runs the planner's statement on the index's connection, then checks the candidate
//! rows in order, reading a note's text (from `fts.body`, never from the vault) only when a
//! check needs it. It stops at the limit, or when a byte budget runs out: limits are
//! counted, never timed, so the same query on the same index always gives the same answer.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use regex::Regex;
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

use super::plan::{Compiled, Eval, Tree, UCheck, UnitKind};
use super::request::{QueryOrder, QueryReply, QueryRequest};
use crate::api::{SearchHit, Snippet};
use crate::index::query::{
    MAX_HITS, excerpt, id_at, marks_of, occurrences, parse_fts_snippet, path_at,
};

type Res<T> = rusqlite::Result<T>;

/// How much text a query may read, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Budgets {
    /// Note text read by checks.
    pub text: usize,
    /// Unit text inserted into `q_unit`.
    pub units: usize,
}

/// The budgets of the design note's "Limits".
pub(crate) const BUDGETS: Budgets = Budgets {
    text: 64 << 20,
    units: 16 << 20,
};

/// The temporary table the units of one candidate go into, never stored.
const UNIT_TABLE: &str = "CREATE VIRTUAL TABLE IF NOT EXISTS temp.q_unit USING fts5 (
  text,
  tokenize = 'unicode61 remove_diacritics 2'
);";

/// Runs a query on the index.
///
/// # Errors
///
/// A SQLite failure. A bad query is not an error: it is [`QueryReply::Invalid`].
pub(crate) fn run(conn: &Connection, request: &QueryRequest) -> Res<QueryReply> {
    run_with(conn, request, BUDGETS)
}

/// P1-04b's search: the same executor with case ignored, best first. A query that does not
/// parse finds nothing.
pub(crate) fn search(conn: &Connection, query: &str, limit: u32) -> Res<Vec<SearchHit>> {
    let request = QueryRequest {
        query: query.to_owned(),
        match_case: false,
        order: QueryOrder::Best,
        limit,
    };
    Ok(match run(conn, &request)? {
        QueryReply::Hits { hits, .. } => hits,
        QueryReply::Invalid { .. } => Vec::new(),
    })
}

fn no_hits() -> QueryReply {
    QueryReply::Hits {
        hits: Vec::new(),
        truncated: false,
    }
}

pub(crate) fn run_with(
    conn: &Connection,
    request: &QueryRequest,
    budgets: Budgets,
) -> Res<QueryReply> {
    let text = &request.query;
    let query = match super::parse(text) {
        Ok(query) => query,
        Err(errors) => return Ok(QueryReply::Invalid { errors }),
    };
    let unsupported = query.unsupported(text);
    if !unsupported.is_empty() {
        return Ok(QueryReply::Invalid {
            errors: unsupported,
        });
    }
    let limit = request.limit.min(MAX_HITS);
    let Some(root) = &query.root else {
        return Ok(no_hits());
    };
    let plan = match super::plan::plan(root, request.match_case) {
        Ok(Some(plan)) => plan,
        Ok(None) => return Ok(no_hits()),
        Err(issue) => {
            return Ok(QueryReply::Invalid {
                errors: vec![issue.render(text)],
            });
        }
    };
    if limit == 0 {
        return Ok(no_hits());
    }
    let compiled = plan.compile(request.order);
    let mut run = Run {
        conn,
        budgets,
        text_read: 0,
        unit_read: 0,
    };
    let (found, truncated) = run.rows(&compiled, limit)?;
    let mut hits = Vec::with_capacity(found.len());
    for (row, witness) in found {
        let snippet = run.snippet(&row, witness, &compiled)?;
        hits.push(SearchHit {
            id: row.file_id,
            path: row.path,
            title: row.name,
            snippet,
        });
    }
    Ok(QueryReply::Hits { hits, truncated })
}

/// One candidate row.
struct Row {
    id: i64,
    file_id: crate::api::FileId,
    path: crate::api::VaultPath,
    name: String,
    has_text: bool,
    snippet: Option<String>,
    cols: Vec<bool>,
}

/// A hit and what its checks found.
type Found = (Row, Option<Witness>);

/// Where a check found its match, for the snippet: the text, the match, what to mark.
struct Witness {
    text: Rc<str>,
    focus: Range<usize>,
    needles: Vec<String>,
}

/// A row being checked: its text once read, and the first match a check found.
struct RowCtx<'r> {
    row: &'r Row,
    body: Option<Rc<str>>,
    witness: Option<Witness>,
}

/// Why the checks stopped.
enum Stop {
    Budget,
    Sql(rusqlite::Error),
}

impl From<rusqlite::Error> for Stop {
    fn from(e: rusqlite::Error) -> Self {
        Stop::Sql(e)
    }
}

struct Run<'c> {
    conn: &'c Connection,
    budgets: Budgets,
    text_read: usize,
    unit_read: usize,
}

impl Run<'_> {
    /// The hits in order, each with what its checks found, and whether a budget cut them.
    fn rows(&mut self, c: &Compiled, limit: u32) -> Res<(Vec<Found>, bool)> {
        let mut params = c.params.clone();
        if c.exact {
            params.push(Value::Integer(i64::from(limit)));
        }
        let rows: Vec<Row> = self
            .conn
            .prepare(&c.sql)?
            .query_map(params_from_iter(params), |r| {
                let n = r.as_ref().column_count();
                let mut cols = Vec::with_capacity(n.saturating_sub(6));
                for i in 6..n {
                    cols.push(r.get::<_, bool>(i)?);
                }
                Ok(Row {
                    id: r.get(0)?,
                    file_id: id_at(r, 1)?,
                    path: path_at(r, 2)?,
                    name: r.get(3)?,
                    has_text: r.get(4)?,
                    snippet: r.get(5)?,
                    cols,
                })
            })?
            .collect::<Res<_>>()?;
        if c.exact {
            return Ok((rows.into_iter().map(|r| (r, None)).collect(), false));
        }
        if c.unit_table {
            self.conn.execute_batch(UNIT_TABLE)?;
        }
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let mut hits = Vec::new();
        let mut truncated = false;
        for row in rows {
            if hits.len() >= limit {
                break;
            }
            let mut ctx = RowCtx {
                row: &row,
                body: None,
                witness: None,
            };
            match self.eval(&c.eval, &mut ctx, true) {
                Ok(true) => {
                    let witness = ctx.witness;
                    hits.push((row, witness));
                }
                Ok(false) => {}
                Err(Stop::Budget) => {
                    truncated = true;
                    break;
                }
                Err(Stop::Sql(e)) => return Err(e),
            }
        }
        if c.unit_table {
            self.conn.execute_batch("DELETE FROM q_unit;")?;
        }
        Ok((hits, truncated))
    }

    /// The note's text, read once per row and counted against the budget.
    fn body(&mut self, ctx: &mut RowCtx<'_>) -> Result<Rc<str>, Stop> {
        if let Some(body) = &ctx.body {
            return Ok(Rc::clone(body));
        }
        let body: String = self
            .conn
            .prepare_cached("SELECT body FROM fts WHERE rowid = ?1")?
            .query_row([ctx.row.id], |r| r.get(0))
            .optional()?
            .unwrap_or_default();
        if self.text_read + body.len() > self.budgets.text {
            return Err(Stop::Budget);
        }
        self.text_read += body.len();
        let body: Rc<str> = Rc::from(body);
        ctx.body = Some(Rc::clone(&body));
        Ok(body)
    }

    /// Evaluates the checks on a row. `positive` is false under an odd number of `Not`s,
    /// where a match is not what makes the row a hit and is not kept for the snippet.
    fn eval(&mut self, e: &Eval, ctx: &mut RowCtx<'_>, positive: bool) -> Result<bool, Stop> {
        Ok(match e {
            Eval::Const(b) => *b,
            Eval::Col(i) => ctx.row.cols.get(*i).copied().unwrap_or(false),
            Eval::And(v) => {
                for x in v {
                    if !self.eval(x, ctx, positive)? {
                        return Ok(false);
                    }
                }
                true
            }
            Eval::Or(v) => {
                for x in v {
                    if self.eval(x, ctx, positive)? {
                        return Ok(true);
                    }
                }
                false
            }
            Eval::Not(x) => !self.eval(x, ctx, !positive)?,
            Eval::Name { path, m } => {
                let target = if *path {
                    ctx.row.path.as_str()
                } else {
                    ctx.row.path.file_name()
                };
                m.matches(target)
            }
            Eval::Text { re, body } => {
                if !ctx.row.has_text {
                    return Ok(false);
                }
                if !*body && re.is_match(&ctx.row.name) {
                    return Ok(true);
                }
                let text = self.body(ctx)?;
                match re.find(&text) {
                    Some(m) => {
                        if positive && ctx.witness.is_none() {
                            ctx.witness = Some(Witness {
                                focus: m.range(),
                                needles: vec![m.as_str().to_owned()],
                                text: Rc::clone(&text),
                            });
                        }
                        true
                    }
                    None => false,
                }
            }
            Eval::PropRe { key, re } => {
                let values: Vec<Option<String>> = self
                    .conn
                    .prepare_cached("SELECT value FROM prop WHERE note = ?1 AND key = ?2")?
                    .query_map(params![ctx.row.id, key], |r| r.get(0))?
                    .collect::<Res<_>>()?;
                values.iter().flatten().any(|v| re.is_match(v))
            }
            Eval::Unit {
                kind,
                arg,
                cand,
                fts,
                marks,
            } => {
                if cand.is_some_and(|i| !ctx.row.cols.get(i).copied().unwrap_or(false))
                    || !ctx.row.has_text
                {
                    return Ok(false);
                }
                let (source, units) = self.units(*kind, ctx)?;
                let Some(i) = self.matching_unit(&source, &units, arg, fts)? else {
                    return Ok(false);
                };
                if positive && ctx.witness.is_none() {
                    ctx.witness = Some(unit_witness(&source, &units[i], marks));
                }
                true
            }
        })
    }

    /// The units of a note, as ranges of one text.
    fn units(
        &mut self,
        kind: UnitKind,
        ctx: &mut RowCtx<'_>,
    ) -> Result<(Rc<str>, Vec<Range<usize>>), Stop> {
        Ok(match kind {
            UnitKind::Line => {
                let body = self.body(ctx)?;
                let lines = lines(&body);
                (body, lines)
            }
            UnitKind::Section => {
                let body = self.body(ctx)?;
                let heads: Vec<i64> = self
                    .conn
                    .prepare_cached("SELECT line FROM heading WHERE note = ?1 ORDER BY start")?
                    .query_map([ctx.row.id], |r| r.get(0))?
                    .collect::<Res<_>>()?;
                let sections = sections(&body, &heads);
                (body, sections)
            }
            UnitKind::Task(checked) => {
                let texts: Vec<String> = match checked {
                    None => self
                        .conn
                        .prepare_cached("SELECT text FROM task WHERE note = ?1 ORDER BY start")?
                        .query_map([ctx.row.id], |r| r.get(0))?
                        .collect::<Res<_>>()?,
                    Some(done) => self
                        .conn
                        .prepare_cached(
                            "SELECT text FROM task WHERE note = ?1 AND checked = ?2 ORDER BY start",
                        )?
                        .query_map(params![ctx.row.id, done], |r| r.get(0))?
                        .collect::<Res<_>>()?,
                };
                // One task per line of one text, so a snippet is cut from the task's text.
                let mut joined = String::new();
                let mut ranges = Vec::with_capacity(texts.len());
                for t in texts {
                    let t = t.replace(['\n', '\r'], " ");
                    if !joined.is_empty() {
                        joined.push('\n');
                    }
                    ranges.push(joined.len()..joined.len() + t.len());
                    joined.push_str(&t);
                }
                (Rc::from(joined), ranges)
            }
        })
    }

    /// The first unit the argument holds on.
    fn matching_unit(
        &mut self,
        source: &str,
        units: &[Range<usize>],
        arg: &Tree<UCheck>,
        fts: &[String],
    ) -> Result<Option<usize>, Stop> {
        if units.is_empty() {
            return Ok(None);
        }
        let mut sets: Vec<HashSet<i64>> = Vec::with_capacity(fts.len());
        if !fts.is_empty() {
            let total: usize = units.iter().map(ExactSizeIterator::len).sum();
            if self.unit_read + total > self.budgets.units {
                return Err(Stop::Budget);
            }
            self.unit_read += total;
            self.conn.execute_batch("DELETE FROM q_unit;")?;
            let mut insert = self
                .conn
                .prepare_cached("INSERT INTO q_unit (rowid, text) VALUES (?1, ?2)")?;
            for (i, r) in units.iter().enumerate() {
                insert.execute(params![rowid(i), &source[r.clone()]])?;
            }
            let mut select = self
                .conn
                .prepare_cached("SELECT rowid FROM q_unit WHERE q_unit MATCH ?1")?;
            for expr in fts {
                sets.push(
                    select
                        .query_map([expr], |r| r.get(0))?
                        .collect::<Res<_>>()?,
                );
            }
        }
        Ok(units
            .iter()
            .enumerate()
            .position(|(i, r)| unit_holds(arg, &source[r.clone()], rowid(i), &sets)))
    }

    /// The snippet of a hit: around what a check found, else FTS5's around the words it
    /// matched, else around a run without spaces; empty for a hit by name, path or tag.
    fn snippet(&self, row: &Row, witness: Option<Witness>, c: &Compiled) -> Res<Snippet> {
        if let Some(w) = witness {
            return Ok(excerpt(&w.text, &w.focus, &w.needles));
        }
        if let Some(raw) = &row.snippet {
            return Ok(with_runs(parse_fts_snippet(raw), &c.snippet_cjk));
        }
        if !row.has_text {
            return Ok(empty_snippet());
        }
        for expr in &c.snippet_fts {
            let raw: Option<String> = self
                .conn
                .prepare_cached(
                    "SELECT snippet(fts, 1, char(1), char(2), '…', 24) FROM fts
                     WHERE fts MATCH ?1 AND rowid = ?2",
                )?
                .query_row(params![expr, row.id], |r| r.get(0))
                .optional()?;
            if let Some(raw) = raw {
                return Ok(with_runs(parse_fts_snippet(&raw), &c.snippet_cjk));
            }
        }
        if !c.snippet_cjk.is_empty() {
            let body: String = self
                .conn
                .prepare_cached("SELECT body FROM fts WHERE rowid = ?1")?
                .query_row([row.id], |r| r.get(0))
                .optional()?
                .unwrap_or_default();
            if let Some(at) = c
                .snippet_cjk
                .iter()
                .filter_map(|n| body.find(n.as_str()).map(|i| i..i + n.len()))
                .min_by_key(|r| r.start)
            {
                return Ok(excerpt(&body, &at, &c.snippet_cjk));
            }
        }
        Ok(empty_snippet())
    }
}

fn empty_snippet() -> Snippet {
    Snippet {
        text: String::new(),
        marks: Vec::new(),
    }
}

/// An FTS5 snippet with the runs without spaces of the query marked too: FTS5 marks only
/// the words it matched itself.
fn with_runs(mut snippet: Snippet, runs: &[String]) -> Snippet {
    if !runs.is_empty() {
        let found = occurrences(&snippet.text, runs);
        let mut marks = marks_of(&snippet.text, &found, 0);
        marks.extend(snippet.marks);
        marks.sort_by_key(|m| (m.start, m.end));
        marks.dedup();
        snippet.marks = marks;
    }
    snippet
}

fn rowid(i: usize) -> i64 {
    i64::try_from(i).unwrap_or(i64::MAX - 1) + 1
}

/// Whether the argument holds on one unit.
fn unit_holds(t: &Tree<UCheck>, text: &str, rowid: i64, sets: &[HashSet<i64>]) -> bool {
    match t {
        Tree::And(v) => v.iter().all(|x| unit_holds(x, text, rowid, sets)),
        Tree::Or(v) => v.iter().any(|x| unit_holds(x, text, rowid, sets)),
        Tree::Not(x) => !unit_holds(x, text, rowid, sets),
        Tree::Leaf(UCheck::Fts(n)) => sets.get(*n).is_some_and(|s| s.contains(&rowid)),
        Tree::Leaf(UCheck::Cjk(run)) => text.contains(run.as_str()),
        Tree::Leaf(UCheck::Re(re)) => re.is_match(text),
    }
}

/// The first match of any mark in a unit, and every match to mark.
fn unit_witness(source: &Rc<str>, unit: &Range<usize>, marks: &[Regex]) -> Witness {
    let text = &source[unit.clone()];
    let mut focus: Option<Range<usize>> = None;
    let mut needles: Vec<String> = Vec::new();
    for re in marks {
        for m in re.find_iter(text) {
            if m.is_empty() {
                continue;
            }
            if focus
                .as_ref()
                .is_none_or(|f| m.start() < f.start - unit.start)
            {
                focus = Some(unit.start + m.start()..unit.start + m.end());
            }
            if !needles.iter().any(|n| n == m.as_str()) {
                needles.push(m.as_str().to_owned());
            }
        }
    }
    Witness {
        text: Rc::clone(source),
        focus: focus.unwrap_or(unit.start..unit.start),
        needles,
    }
}

/// The lines of a text, without their line break or a final `\r`.
fn lines(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let len = line.strip_suffix('\r').unwrap_or(line).len();
        out.push(at..at + len);
        at += line.len() + 1;
    }
    out
}

/// The sections of a text: from line 1 to the first heading's line, then from each
/// heading's line to the next one's. `heads` are 1-based lines. Empty sections are left out.
fn sections(text: &str, heads: &[i64]) -> Vec<Range<usize>> {
    let mut starts = vec![0usize];
    starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let line_start = |line: usize| starts.get(line.saturating_sub(1)).copied();
    let mut cuts: Vec<usize> = vec![1];
    cuts.extend(heads.iter().filter_map(|&l| usize::try_from(l).ok()));
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    for (i, &from) in cuts.iter().enumerate() {
        let Some(start) = line_start(from) else {
            continue;
        };
        let end = cuts
            .get(i + 1)
            .and_then(|&next| line_start(next))
            .map_or(text.len(), |s| s.saturating_sub(1));
        if end > start {
            out.push(start..end);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_sections_cut_the_text() {
        let text = "a\r\nb\n# H\nc\n## I\nd";
        let got: Vec<&str> = lines(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(got, ["a", "b", "# H", "c", "## I", "d"]);
        let got: Vec<&str> = sections(text, &[3, 5])
            .into_iter()
            .map(|r| &text[r])
            .collect();
        assert_eq!(got, ["a\r\nb", "# H\nc", "## I\nd"]);
        // A heading on line 1 leaves no section before it.
        let text = "# H\nx";
        let got: Vec<&str> = sections(text, &[1]).into_iter().map(|r| &text[r]).collect();
        assert_eq!(got, ["# H\nx"]);
    }
}
