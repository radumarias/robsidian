//! The planner (row P5-01c, docs/design/query-language.md, "The plan").
//!
//! A parsed query becomes a tree of leaves. A leaf is **exact** when SQL answers it (words
//! and phrases through FTS5, runs without spaces through `fts_cjk`, tags) and **checked**
//! when Rust must look at the candidate (exact case, regexes, file names and paths, lines,
//! sections and tasks). [`Plan::compile`] turns the tree into one SQL statement, which
//! selects the candidates, and an [`Eval`] tree, which Rust runs on each candidate row.
//!
//! User text reaches FTS5 only inside a quoted string, and SQL only as a bound parameter.

use std::ops::Range;

use regex::{Regex, RegexBuilder};
use rusqlite::types::Value;

use super::REGEX_SIZE_LIMIT;
use super::ast::{Expr, Node, Op, PropValue, Term};
use super::check::regex_issue;
use super::error::Issue;
use super::request::QueryOrder;
use crate::index::{cjk, tag_key, text_key};

type Res<T> = Result<T, Issue>;

/// A boolean tree over leaves.
#[derive(Debug)]
pub(super) enum Tree<L> {
    And(Vec<Tree<L>>),
    Or(Vec<Tree<L>>),
    Not(Box<Tree<L>>),
    Leaf(L),
}

/// A full-text expression for FTS5.
#[derive(Debug, Clone)]
pub(super) struct Fts {
    /// The expression, without its column filter.
    pub expr: String,
    /// Only the `body` column (`content:`, and the candidates of a unit).
    pub body: bool,
    /// The words and phrases it looks for, as written: what a snippet marks.
    pub words: Vec<String>,
}

impl Fts {
    /// The MATCH text, with its column filter.
    pub(super) fn text(&self) -> String {
        if self.body {
            format!("body : ({})", self.expr)
        } else {
            self.expr.clone()
        }
    }
}

/// A leaf on the note.
#[derive(Debug)]
pub(super) enum Leaf {
    /// Exact: words and phrases, case ignored.
    Fts(Fts),
    /// Exact: a run of a script written without spaces, in the text.
    Cjk(String),
    /// Exact: a tag key, its children included.
    Tag(String),
    /// Checked: a word or phrase in exact case. `cand` is its full-text leaf.
    Case { re: Regex, body: bool, cand: Fts },
    /// Checked: a regex on the name (unless `body`) and the text.
    Regex { re: Regex, body: bool },
    /// Checked: the file name (`file:`) or the path (`path:`).
    Name { path: bool, m: NameMatch },
    /// Checked: `line:`, `section:`, `task:`, `task-todo:`, `task-done:`.
    Unit(Unit),
    /// Exact: a property of the note (P5-05).
    Prop(String, PropTest),
    /// Checked: a regex on the values of a property (P5-05).
    PropRe { key: String, re: Regex },
}

/// What a `[property]` leaf asks of the rows of one property.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum PropTest {
    /// `[p]`: the note has the property, empty or not.
    Has,
    /// `[p:null]`: the property is there and empty.
    Null,
    /// `[p:<5]`: a number below.
    NumLess(f64),
    /// `[p:>5]`: a number above.
    NumGreater(f64),
    /// `[p:<2026-12-01]`: a text below, compared loose.
    TextLess(String),
    /// `[p:>2026-12-01]`: a text above, compared loose.
    TextGreater(String),
    /// A word or phrase in a value: a substring of it, loose.
    Contains(String),
}

/// How a `file:` or `path:` term matches.
#[derive(Debug)]
pub(crate) enum NameMatch {
    /// A substring, both sides loose (no case, no diacritics). Holds the loose needle.
    Loose(String),
    /// A substring as written.
    Exact(String),
    /// A regex on the name or path as written.
    Regex(Regex),
}

impl NameMatch {
    pub(crate) fn matches(&self, target: &str) -> bool {
        match self {
            NameMatch::Loose(needle) => loose(target).contains(needle.as_str()),
            NameMatch::Exact(needle) => target.contains(needle.as_str()),
            NameMatch::Regex(re) => re.is_match(target),
        }
    }
}

/// What a unit operator cuts the note into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnitKind {
    /// The lines of the text.
    Line,
    /// The text between headings, each heading line with the section it starts.
    Section,
    /// The tasks: every one, the open ones (`Some(false)`) or the done ones (`Some(true)`).
    Task(Option<bool>),
}

/// A leaf inside a unit operator, before the full-text leaves are numbered.
#[derive(Debug)]
pub(super) enum ULeaf {
    Fts(Fts),
    Cjk(String),
    Case { re: Regex, cand: Fts },
    Re(Regex),
}

/// A check on one unit's text.
#[derive(Debug)]
pub(crate) enum UCheck {
    /// The unit's rowid is in the answer of the unit's FTS5 expression `n`.
    Fts(usize),
    /// The unit holds this run.
    Cjk(String),
    /// The regex matches the unit (a user regex or an exact-case word).
    Re(Regex),
}

/// A unit operator.
#[derive(Debug)]
pub(super) struct Unit {
    pub kind: UnitKind,
    pub arg: Tree<UCheck>,
    /// The note-level condition every note with a matching unit meets.
    pub cand: Cond,
    /// The FTS5 expressions `UCheck::Fts` refers to, run on `q_unit`.
    pub fts: Vec<String>,
    /// What a snippet marks in the matching unit.
    pub marks: Vec<Regex>,
}

// Words, phrases and runs without spaces.

/// Whether `c` counts as a word character for rule 6: a letter, a digit, or a character of
/// a script written without spaces.
fn word_char(c: char) -> bool {
    c.is_alphanumeric() || cjk::unsegmented(c)
}

fn has_word(s: &str) -> bool {
    s.chars().any(word_char)
}

/// `s` as one FTS5 string: in quotes, each quote doubled.
fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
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

/// A part of a word or phrase.
enum Part {
    /// For `fts`: the FTS5 expression, the text as written, and whether it is a phrase.
    Latin {
        expr: String,
        literal: String,
        phrase: bool,
    },
    /// For `fts_cjk`.
    Cjk(String),
}

/// The parts of a word or phrase, as P1-04b splits them. Empty when nothing is left.
fn parts(text: &str, phrase: bool) -> Vec<Part> {
    let mut out = Vec::new();
    if phrase {
        let mut latin = Vec::new();
        for (is_cjk, run) in runs_of(text) {
            if is_cjk {
                out.push(Part::Cjk(run));
            } else {
                latin.push(run);
            }
        }
        let joined = latin.join(" ");
        let joined = joined.trim();
        if has_word(joined) {
            out.insert(
                0,
                Part::Latin {
                    expr: quoted(joined),
                    literal: joined.to_owned(),
                    phrase: true,
                },
            );
        }
    } else {
        for (is_cjk, run) in runs_of(text) {
            if is_cjk {
                out.push(Part::Cjk(run));
            } else if has_word(&run) {
                out.push(Part::Latin {
                    expr: format!("{} *", quoted(&run)),
                    literal: run,
                    phrase: false,
                });
            }
        }
    }
    out
}

fn is_re_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The exact-case pattern of a word (the start of a word) or a phrase (whole words).
fn case_pattern(literal: &str, phrase: bool) -> String {
    let words: Vec<String> = literal.split_whitespace().map(regex::escape).collect();
    let mut pattern = String::new();
    if literal.trim_start().chars().next().is_some_and(is_re_word) {
        pattern.push_str(r"\b");
    }
    pattern.push_str(&words.join(r"\s+"));
    if phrase
        && literal
            .trim_end()
            .chars()
            .next_back()
            .is_some_and(is_re_word)
    {
        pattern.push_str(r"\b");
    }
    pattern
}

/// `s` made loose for names: NFD, combining marks removed, lower case, NFC.
pub(crate) fn loose(s: &str) -> String {
    crate::index::loose(s)
}

fn build_regex(pattern: &str, case: bool, span: &Range<usize>) -> Res<Regex> {
    RegexBuilder::new(pattern)
        .case_insensitive(!case)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| regex_issue(&e, span))
}

// Lowering the AST.

/// Where a term stands, which decides what it means.
#[derive(Clone, Copy)]
enum Scope {
    /// The query, a group, `-`: the name and the text.
    Top,
    /// `content:`: the text only.
    Content,
    /// `file:` (false) or `path:` (true).
    Name(bool),
    /// `tag:`.
    Tag,
}

/// Two or more nodes joined by `make`; one node alone; or nothing.
fn group<L>(items: Vec<Tree<L>>, make: fn(Vec<Tree<L>>) -> Tree<L>) -> Option<Tree<L>> {
    let mut items = items;
    match items.len() {
        0 => None,
        1 => items.pop(),
        _ => Some(make(items)),
    }
}

/// `Not(x)`, with `Not(Not(x))` folded into `x`.
fn negate<L>(t: Tree<L>) -> Tree<L> {
    match t {
        Tree::Not(inner) => *inner,
        t => Tree::Not(Box::new(t)),
    }
}

fn lower(node: &Node, scope: Scope, case: bool) -> Res<Option<Tree<Leaf>>> {
    let all = |nodes: &[Node]| -> Res<Vec<Tree<Leaf>>> {
        let mut out = Vec::new();
        for n in nodes {
            out.extend(lower(n, scope, case)?);
        }
        Ok(out)
    };
    Ok(match &node.expr {
        Expr::And(nodes) => group(all(nodes)?, Tree::And),
        Expr::Or(nodes) => group(all(nodes)?, Tree::Or),
        Expr::Not(inner) => lower(inner, scope, case)?.map(negate),
        Expr::Term(term) => term_leaf(term, &node.span, scope, case)?,
        Expr::Op { op, arg, .. } => match op {
            Op::File => lower(arg, Scope::Name(false), case)?,
            Op::Path => lower(arg, Scope::Name(true), case)?,
            Op::Content => lower(arg, Scope::Content, case)?,
            Op::Tag => lower(arg, Scope::Tag, case)?,
            Op::MatchCase => lower(arg, scope, true)?,
            Op::IgnoreCase => lower(arg, scope, false)?,
            Op::Line => unit(arg, UnitKind::Line, case)?,
            Op::Section => unit(arg, UnitKind::Section, case)?,
            Op::Task => unit(arg, UnitKind::Task(None), case)?,
            Op::TaskTodo => unit(arg, UnitKind::Task(Some(false)), case)?,
            Op::TaskDone => unit(arg, UnitKind::Task(Some(true)), case)?,
            // `Query::unsupported` answers these before the planner runs.
            Op::Block => None,
        },
        Expr::Property { name, value } => property(name, value.as_ref(), case)?,
    })
}

/// `[name]`, `[name:null]`, `[name:<5]`, `[name:value]`: the property is there, and the
/// value, when the query says one, holds on one of its rows.
fn property(name: &str, value: Option<&PropValue>, case: bool) -> Res<Option<Tree<Leaf>>> {
    let key = text_key(name.trim());
    if key.is_empty() {
        return Ok(None);
    }
    let has = Tree::Leaf(Leaf::Prop(key.clone(), PropTest::Has));
    let test = match value {
        None => return Ok(Some(has)),
        Some(PropValue::Null) => PropTest::Null,
        Some(PropValue::Less(v) | PropValue::Greater(v)) => {
            let less = matches!(value, Some(PropValue::Less(_)));
            match v.trim().parse::<f64>() {
                Ok(n) if n.is_finite() => {
                    if less {
                        PropTest::NumLess(n)
                    } else {
                        PropTest::NumGreater(n)
                    }
                }
                _ if less => PropTest::TextLess(loose(v.trim())),
                _ => PropTest::TextGreater(loose(v.trim())),
            }
        }
        Some(PropValue::Match(node)) => {
            let Some(tree) = prop_value(node, &key, case)? else {
                return Ok(Some(has));
            };
            return Ok(Some(Tree::And(vec![has, tree])));
        }
    };
    Ok(Some(Tree::And(vec![
        has,
        Tree::Leaf(Leaf::Prop(key, test)),
    ])))
}

/// The words, phrases and regexes of a property's value, joined as the query joined them.
fn prop_value(node: &Node, key: &str, case: bool) -> Res<Option<Tree<Leaf>>> {
    let all = |nodes: &[Node]| -> Res<Vec<Tree<Leaf>>> {
        let mut out = Vec::new();
        for n in nodes {
            out.extend(prop_value(n, key, case)?);
        }
        Ok(out)
    };
    Ok(match &node.expr {
        Expr::And(nodes) => group(all(nodes)?, Tree::And),
        Expr::Or(nodes) => group(all(nodes)?, Tree::Or),
        Expr::Not(inner) => prop_value(inner, key, case)?.map(negate),
        Expr::Term(Term::Regex(pattern)) => {
            let re = build_regex(pattern, case, &node.span)?;
            Some(Tree::Leaf(Leaf::PropRe {
                key: key.to_owned(),
                re,
            }))
        }
        Expr::Term(Term::Word(w) | Term::Phrase(w)) => {
            let needle = loose(w.trim());
            has_word(&needle)
                .then(|| Tree::Leaf(Leaf::Prop(key.to_owned(), PropTest::Contains(needle))))
        }
        // The parser allows nothing else inside a property.
        Expr::Op { .. } | Expr::Property { .. } => None,
    })
}

fn term_leaf(
    term: &Term,
    span: &Range<usize>,
    scope: Scope,
    case: bool,
) -> Res<Option<Tree<Leaf>>> {
    match scope {
        Scope::Top | Scope::Content => {
            let body = matches!(scope, Scope::Content);
            let (text, phrase) = match term {
                Term::Regex(pattern) => {
                    let re = build_regex(pattern, case, span)?;
                    return Ok(Some(Tree::Leaf(Leaf::Regex { re, body })));
                }
                Term::Word(w) => (w, false),
                Term::Phrase(p) => (p, true),
            };
            let mut leaves = Vec::new();
            for part in parts(text, phrase) {
                leaves.push(Tree::Leaf(match part {
                    Part::Cjk(run) => Leaf::Cjk(run),
                    Part::Latin {
                        expr,
                        literal,
                        phrase,
                    } => {
                        let fts = Fts {
                            expr,
                            body,
                            words: vec![literal.clone()],
                        };
                        if case {
                            let re = build_regex(&case_pattern(&literal, phrase), true, span)?;
                            Leaf::Case {
                                re,
                                body,
                                cand: fts,
                            }
                        } else {
                            Leaf::Fts(fts)
                        }
                    }
                }));
            }
            Ok(group(leaves, Tree::And))
        }
        Scope::Name(path) => {
            let m = match term {
                Term::Regex(pattern) => NameMatch::Regex(build_regex(pattern, case, span)?),
                Term::Word(w) | Term::Phrase(w) if has_word(w) => {
                    if case {
                        NameMatch::Exact(w.clone())
                    } else {
                        NameMatch::Loose(loose(w))
                    }
                }
                Term::Word(_) | Term::Phrase(_) => return Ok(None),
            };
            Ok(Some(Tree::Leaf(Leaf::Name { path, m })))
        }
        Scope::Tag => match term {
            Term::Word(w) => {
                let key = tag_key(w.trim().trim_start_matches('#'));
                Ok(has_word(&key).then(|| Tree::Leaf(Leaf::Tag(key))))
            }
            // The parser rejects these (`badTag`).
            Term::Phrase(_) | Term::Regex(_) => Ok(None),
        },
    }
}

fn lower_unit(node: &Node, case: bool) -> Res<Option<Tree<ULeaf>>> {
    let all = |nodes: &[Node]| -> Res<Vec<Tree<ULeaf>>> {
        let mut out = Vec::new();
        for n in nodes {
            out.extend(lower_unit(n, case)?);
        }
        Ok(out)
    };
    Ok(match &node.expr {
        Expr::And(nodes) => group(all(nodes)?, Tree::And),
        Expr::Or(nodes) => group(all(nodes)?, Tree::Or),
        Expr::Not(inner) => lower_unit(inner, case)?.map(negate),
        Expr::Op {
            op: Op::MatchCase,
            arg,
            ..
        } => lower_unit(arg, true)?,
        Expr::Op {
            op: Op::IgnoreCase,
            arg,
            ..
        } => lower_unit(arg, false)?,
        // The parser allows nothing else inside a unit.
        Expr::Op { .. } | Expr::Property { .. } => None,
        Expr::Term(Term::Regex(pattern)) => Some(Tree::Leaf(ULeaf::Re(build_regex(
            pattern, case, &node.span,
        )?))),
        Expr::Term(Term::Word(text) | Term::Phrase(text)) => {
            let phrase = matches!(node.expr, Expr::Term(Term::Phrase(_)));
            let mut leaves = Vec::new();
            for part in parts(text, phrase) {
                leaves.push(Tree::Leaf(match part {
                    Part::Cjk(run) => ULeaf::Cjk(run),
                    Part::Latin {
                        expr,
                        literal,
                        phrase,
                    } => {
                        let fts = Fts {
                            expr,
                            body: false,
                            words: vec![literal.clone()],
                        };
                        if case {
                            let re =
                                build_regex(&case_pattern(&literal, phrase), true, &node.span)?;
                            ULeaf::Case { re, cand: fts }
                        } else {
                            ULeaf::Fts(fts)
                        }
                    }
                }));
            }
            group(leaves, Tree::And)
        }
    })
}

/// A unit operator: its argument per unit, and its candidates on the note.
fn unit(arg: &Node, kind: UnitKind, case: bool) -> Res<Option<Tree<Leaf>>> {
    let Some(tree) = lower_unit(arg, case)? else {
        return Ok(None);
    };
    let tree = merge(tree);
    let lifted = lift(&tree).map(merge).map_or(Cond::True, |t| may(&t));
    let task = match kind {
        UnitKind::Line | UnitKind::Section => Cond::True,
        UnitKind::Task(None) => Cond::sql("f.id IN (SELECT note FROM task)", vec![]),
        UnitKind::Task(Some(false)) => {
            Cond::sql("f.id IN (SELECT note FROM task WHERE checked = 0)", vec![])
        }
        UnitKind::Task(Some(true)) => {
            Cond::sql("f.id IN (SELECT note FROM task WHERE checked = 1)", vec![])
        }
    };
    let mut marks = Vec::new();
    let mut words = Vec::new();
    unit_marks(&tree, true, &mut words, &mut marks);
    if !words.is_empty() {
        // Words matched as the start of a word, case ignored; runs as substrings.
        let alternatives: Vec<String> = words
            .iter()
            .map(|w| {
                if cjk::unsegmented(w.chars().next().unwrap_or(' ')) {
                    regex::escape(w)
                } else {
                    case_pattern(w, false)
                }
            })
            .collect();
        if let Ok(re) = RegexBuilder::new(&alternatives.join("|"))
            .case_insensitive(true)
            .size_limit(REGEX_SIZE_LIMIT)
            .build()
        {
            marks.insert(0, re);
        }
    }
    let mut fts = Vec::new();
    let arg = number_fts(tree, &mut fts);
    Ok(Some(Tree::Leaf(Leaf::Unit(Unit {
        kind,
        arg,
        cand: Cond::and(vec![lifted, task]),
        fts,
        marks,
    }))))
}

/// The words, runs and regexes of a unit argument that stand under no `-`.
fn unit_marks(t: &Tree<ULeaf>, positive: bool, words: &mut Vec<String>, res: &mut Vec<Regex>) {
    match t {
        Tree::And(v) | Tree::Or(v) => {
            for x in v {
                unit_marks(x, positive, words, res);
            }
        }
        Tree::Not(x) => unit_marks(x, !positive, words, res),
        Tree::Leaf(_) if !positive => {}
        Tree::Leaf(ULeaf::Fts(f)) => words.extend(f.words.iter().cloned()),
        Tree::Leaf(ULeaf::Cjk(run)) => words.push(run.clone()),
        Tree::Leaf(ULeaf::Case { re, .. } | ULeaf::Re(re)) => res.push(re.clone()),
    }
}

/// The unit argument with its full-text leaves numbered.
fn number_fts(t: Tree<ULeaf>, fts: &mut Vec<String>) -> Tree<UCheck> {
    match t {
        Tree::And(v) => Tree::And(v.into_iter().map(|x| number_fts(x, fts)).collect()),
        Tree::Or(v) => Tree::Or(v.into_iter().map(|x| number_fts(x, fts)).collect()),
        Tree::Not(x) => Tree::Not(Box::new(number_fts(*x, fts))),
        Tree::Leaf(ULeaf::Fts(f)) => {
            fts.push(f.text());
            Tree::Leaf(UCheck::Fts(fts.len() - 1))
        }
        Tree::Leaf(ULeaf::Cjk(run)) => Tree::Leaf(UCheck::Cjk(run)),
        Tree::Leaf(ULeaf::Case { re, .. } | ULeaf::Re(re)) => Tree::Leaf(UCheck::Re(re)),
    }
}

/// A unit argument lifted to the note: each word becomes a `body` full-text leaf, each
/// `Not` and each regex `TRUE` (`None`).
fn lift(t: &Tree<ULeaf>) -> Option<Tree<Leaf>> {
    match t {
        Tree::Leaf(ULeaf::Fts(f) | ULeaf::Case { cand: f, .. }) => {
            Some(Tree::Leaf(Leaf::Fts(Fts {
                body: true,
                ..f.clone()
            })))
        }
        Tree::Leaf(ULeaf::Cjk(run)) => Some(Tree::Leaf(Leaf::Cjk(run.clone()))),
        Tree::Leaf(ULeaf::Re(_)) | Tree::Not(_) => None,
        Tree::And(v) => group(v.iter().filter_map(lift).collect(), Tree::And),
        Tree::Or(v) => {
            let lifted: Option<Vec<Tree<Leaf>>> = v.iter().map(lift).collect();
            group(lifted?, Tree::Or)
        }
    }
}

// Merging full-text leaves into one FTS5 expression.

trait FtsLeaf: Sized {
    fn as_fts(&self) -> Option<&Fts>;
    fn from_fts(fts: Fts) -> Self;
}

impl FtsLeaf for Leaf {
    fn as_fts(&self) -> Option<&Fts> {
        match self {
            Leaf::Fts(f) => Some(f),
            _ => None,
        }
    }
    fn from_fts(fts: Fts) -> Self {
        Leaf::Fts(fts)
    }
}

impl FtsLeaf for ULeaf {
    fn as_fts(&self) -> Option<&Fts> {
        match self {
            ULeaf::Fts(f) => Some(f),
            _ => None,
        }
    }
    fn from_fts(fts: Fts) -> Self {
        ULeaf::Fts(fts)
    }
}

fn leaf_fts<L: FtsLeaf>(t: &Tree<L>) -> Option<&Fts> {
    match t {
        Tree::Leaf(l) => l.as_fts(),
        _ => None,
    }
}

/// One expression of `pos` joined by `op`, then `NOT` each of `neg`. Every part is in
/// parentheses. Parts of different columns keep their own column filter.
fn join(pos: &[Fts], neg: &[Fts], op: &str) -> Fts {
    let body = pos.iter().chain(neg).all(|f| f.body);
    let same = pos.iter().chain(neg).all(|f| f.body == body);
    let text = |f: &Fts| if same { f.expr.clone() } else { f.text() };
    let mut expr = pos
        .iter()
        .map(|f| format!("({})", text(f)))
        .collect::<Vec<_>>()
        .join(op);
    for f in neg {
        expr.push_str(" NOT (");
        expr.push_str(&text(f));
        expr.push(')');
    }
    Fts {
        expr,
        body: same && body,
        words: pos.iter().flat_map(|f| f.words.iter().cloned()).collect(),
    }
}

/// Merges every subtree whose leaves are all full text into one leaf. FTS5's `NOT` needs a
/// positive term on its left, so a `Not` merges only next to one.
fn merge<L: FtsLeaf>(t: Tree<L>) -> Tree<L> {
    match t {
        Tree::Leaf(_) => t,
        Tree::Not(x) => Tree::Not(Box::new(merge(*x))),
        Tree::Or(v) => {
            let v: Vec<Tree<L>> = v.into_iter().map(merge).collect();
            let parts: Option<Vec<Fts>> = v.iter().map(|c| leaf_fts(c).cloned()).collect();
            match parts {
                Some(parts) => Tree::Leaf(L::from_fts(join(&parts, &[], " OR "))),
                None => Tree::Or(v),
            }
        }
        Tree::And(v) => {
            let v: Vec<Tree<L>> = v.into_iter().map(merge).collect();
            let has_pos = v.iter().any(|c| leaf_fts(c).is_some());
            if !has_pos {
                return Tree::And(v);
            }
            let (mut pos, mut neg, mut rest) = (Vec::new(), Vec::new(), Vec::new());
            // The merged leaf stands where its first part stood.
            let mut at = 0;
            for c in v {
                if let Some(f) = leaf_fts(&c) {
                    if pos.is_empty() {
                        at = rest.len();
                    }
                    pos.push(f.clone());
                } else if let Tree::Not(inner) = &c
                    && let Some(f) = leaf_fts(inner)
                {
                    neg.push(f.clone());
                } else {
                    rest.push(c);
                }
            }
            let merged = if pos.len() == 1 && neg.is_empty() {
                pos.remove(0)
            } else {
                join(&pos, &neg, " AND ")
            };
            let merged = Tree::Leaf(L::from_fts(merged));
            if rest.is_empty() {
                merged
            } else {
                rest.insert(at, merged);
                Tree::And(rest)
            }
        }
    }
}

// SQL conditions.

/// A condition on `file f`, with constants folded.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Cond {
    True,
    False,
    Sql(&'static str, Vec<Value>),
    And(Vec<Cond>),
    Or(Vec<Cond>),
    Not(Box<Cond>),
}

impl Cond {
    fn sql(text: &'static str, params: Vec<Value>) -> Cond {
        Cond::Sql(text, params)
    }

    fn and(items: Vec<Cond>) -> Cond {
        let mut out = Vec::new();
        for c in items {
            match c {
                Cond::True => {}
                Cond::False => return Cond::False,
                Cond::And(v) => out.extend(v),
                c => out.push(c),
            }
        }
        match out.len() {
            0 => Cond::True,
            1 => out.remove(0),
            _ => Cond::And(out),
        }
    }

    fn or(items: Vec<Cond>) -> Cond {
        let mut out = Vec::new();
        for c in items {
            match c {
                Cond::False => {}
                Cond::True => return Cond::True,
                Cond::Or(v) => out.extend(v),
                c => out.push(c),
            }
        }
        match out.len() {
            0 => Cond::False,
            1 => out.remove(0),
            _ => Cond::Or(out),
        }
    }

    fn not(c: Cond) -> Cond {
        match c {
            Cond::True => Cond::False,
            Cond::False => Cond::True,
            Cond::Not(inner) => *inner,
            c => Cond::Not(Box::new(c)),
        }
    }

    /// Appends the condition's SQL to `sql` and its values to `params`, in order.
    pub(super) fn render(&self, sql: &mut String, params: &mut Vec<Value>) {
        let list = |items: &[Cond], op: &str, sql: &mut String, params: &mut Vec<Value>| {
            sql.push('(');
            for (i, c) in items.iter().enumerate() {
                if i > 0 {
                    sql.push_str(op);
                }
                c.render(sql, params);
            }
            sql.push(')');
        };
        match self {
            Cond::True => sql.push('1'),
            Cond::False => sql.push('0'),
            Cond::Sql(text, values) => {
                sql.push_str(text);
                params.extend(values.iter().cloned());
            }
            Cond::And(items) => list(items, " AND ", sql, params),
            Cond::Or(items) => list(items, " OR ", sql, params),
            Cond::Not(inner) => {
                sql.push_str("NOT (");
                inner.render(sql, params);
                sql.push(')');
            }
        }
    }
}

fn fts_cond(f: &Fts) -> Cond {
    Cond::sql(
        "f.id IN (SELECT rowid FROM fts WHERE fts MATCH ?)",
        vec![Value::Text(f.text())],
    )
}

fn cjk_cond(run: &str) -> Cond {
    if run.chars().count() >= 3 {
        Cond::sql(
            "f.id IN (SELECT rowid FROM fts_cjk WHERE fts_cjk MATCH ?)",
            vec![Value::Text(quoted(run))],
        )
    } else {
        let escaped = run
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        Cond::sql(
            "f.id IN (SELECT rowid FROM fts_cjk WHERE text LIKE ? ESCAPE '\\')",
            vec![Value::Text(format!("%{escaped}%"))],
        )
    }
}

fn tag_cond(key: &str) -> Cond {
    // Children are the keys from `key/` up to `key0` ('0' follows '/').
    Cond::sql(
        "f.id IN (SELECT note FROM tag WHERE key = ? OR (key >= ? AND key < ?))",
        vec![
            Value::Text(key.to_owned()),
            Value::Text(format!("{key}/")),
            Value::Text(format!("{key}0")),
        ],
    )
}

fn prop_cond(key: &str, test: &PropTest) -> Cond {
    let k = || Value::Text(key.to_owned());
    match test {
        PropTest::Has => Cond::sql("f.id IN (SELECT note FROM prop WHERE key = ?)", vec![k()]),
        PropTest::Null => Cond::sql(
            "f.id IN (SELECT note FROM prop WHERE key = ? AND kind = 0)",
            vec![k()],
        ),
        PropTest::NumLess(n) => Cond::sql(
            "f.id IN (SELECT note FROM prop WHERE key = ? AND kind = 2 AND num < ?)",
            vec![k(), Value::Real(*n)],
        ),
        PropTest::NumGreater(n) => Cond::sql(
            "f.id IN (SELECT note FROM prop WHERE key = ? AND kind = 2 AND num > ?)",
            vec![k(), Value::Real(*n)],
        ),
        PropTest::TextLess(t) => Cond::sql(
            "f.id IN (SELECT note FROM prop WHERE key = ? AND kind = 3 AND vkey < ?)",
            vec![k(), Value::Text(t.clone())],
        ),
        PropTest::TextGreater(t) => Cond::sql(
            "f.id IN (SELECT note FROM prop WHERE key = ? AND kind = 3 AND vkey > ?)",
            vec![k(), Value::Text(t.clone())],
        ),
        PropTest::Contains(t) => Cond::sql(
            "f.id IN (SELECT note FROM prop WHERE key = ? AND instr(vkey, ?) > 0)",
            vec![k(), Value::Text(t.clone())],
        ),
    }
}

/// The SQL of an exact leaf; `None` for a checked one.
fn exact(leaf: &Leaf) -> Option<Cond> {
    match leaf {
        Leaf::Prop(key, test) => Some(prop_cond(key, test)),
        Leaf::Fts(f) => Some(fts_cond(f)),
        Leaf::Cjk(run) => Some(cjk_cond(run)),
        Leaf::Tag(key) => Some(tag_cond(key)),
        Leaf::Case { .. }
        | Leaf::Regex { .. }
        | Leaf::Name { .. }
        | Leaf::Unit(_)
        | Leaf::PropRe { .. } => None,
    }
}

/// True for every file that can match.
fn may(t: &Tree<Leaf>) -> Cond {
    match t {
        Tree::Leaf(leaf) => exact(leaf).unwrap_or_else(|| match leaf {
            Leaf::Case { cand, .. } => fts_cond(cand),
            Leaf::Unit(u) => u.cand.clone(),
            Leaf::PropRe { key, .. } => prop_cond(key, &PropTest::Has),
            _ => Cond::True,
        }),
        Tree::And(v) => Cond::and(v.iter().map(may).collect()),
        Tree::Or(v) => Cond::or(v.iter().map(may).collect()),
        Tree::Not(x) => Cond::not(must(x)),
    }
}

/// True only for files that surely match.
fn must(t: &Tree<Leaf>) -> Cond {
    match t {
        Tree::Leaf(leaf) => exact(leaf).unwrap_or(Cond::False),
        Tree::And(v) => Cond::and(v.iter().map(must).collect()),
        Tree::Or(v) => Cond::or(v.iter().map(must).collect()),
        Tree::Not(x) => Cond::not(may(x)),
    }
}

// The plan.

/// A query planned: the tree of leaves, merged.
#[derive(Debug)]
pub(super) struct Plan {
    root: Tree<Leaf>,
}

/// What Rust checks on a candidate row.
#[derive(Debug)]
pub(crate) enum Eval {
    And(Vec<Eval>),
    Or(Vec<Eval>),
    Not(Box<Eval>),
    Const(bool),
    /// An exact leaf, answered by the row's column `n`.
    Col(usize),
    /// `file:` (false) or `path:` (true).
    Name {
        path: bool,
        m: NameMatch,
    },
    /// A regex on the name (unless `body`) and the text.
    Text {
        re: Regex,
        body: bool,
    },
    /// A regex on the values of the property `key`.
    PropRe {
        key: String,
        re: Regex,
    },
    /// A unit operator; `cand` is the column of its candidate condition.
    Unit {
        kind: UnitKind,
        arg: Tree<UCheck>,
        cand: Option<usize>,
        fts: Vec<String>,
        marks: Vec<Regex>,
    },
}

impl Eval {
    /// 0: a column, 1: a name, 2: needs the text or the unit rows.
    fn cost(&self) -> u8 {
        match self {
            Eval::Const(_) | Eval::Col(_) => 0,
            Eval::Name { .. } => 1,
            Eval::Text { .. } | Eval::Unit { .. } | Eval::PropRe { .. } => 2,
            Eval::Not(x) => x.cost(),
            Eval::And(v) | Eval::Or(v) => v.iter().map(Eval::cost).max().unwrap_or(0),
        }
    }
}

/// The SQL of a plan and what Rust does with its rows.
///
/// The statement selects, in order: `f.id`, `f.file_id`, `f.path`, `f.name`, whether the
/// file has text, an FTS5 snippet or `NULL`, then one column per entry of `cols`.
#[derive(Debug)]
pub(crate) struct Compiled {
    pub sql: String,
    pub params: Vec<Value>,
    /// No checks: every row is a hit, and the statement ends in `LIMIT ?`.
    pub exact: bool,
    /// The checks, when not `exact`.
    pub eval: Eval,
    /// Whether a unit check needs the `q_unit` table.
    pub unit_table: bool,
    /// Full-text expressions a hit's snippet can come from, best first.
    pub snippet_fts: Vec<String>,
    /// Runs without spaces the snippet marks, or is cut around.
    pub snippet_cjk: Vec<String>,
}

/// The FTS5 text a leaf can drive the statement with: a positive full-text leaf, or the
/// candidates of an exact-case one.
fn drive_of(t: &Tree<Leaf>) -> Option<String> {
    match t {
        Tree::Leaf(Leaf::Fts(f) | Leaf::Case { cand: f, .. }) => Some(f.text()),
        _ => None,
    }
}

/// Whether a `file:` or `path:` leaf stands under an even number of `Not`s.
fn names_files(t: &Tree<Leaf>, positive: bool) -> bool {
    match t {
        Tree::Leaf(Leaf::Name { .. }) => positive,
        Tree::Leaf(_) => false,
        Tree::Not(x) => names_files(x, !positive),
        Tree::And(v) | Tree::Or(v) => v.iter().any(|x| names_files(x, positive)),
    }
}

fn is_checked(t: &Tree<Leaf>) -> bool {
    match t {
        Tree::Leaf(leaf) => exact(leaf).is_none(),
        Tree::Not(x) => is_checked(x),
        Tree::And(v) | Tree::Or(v) => v.iter().any(is_checked),
    }
}

/// The full-text expressions and runs that stand under no `Not`, in tree order.
fn positives(t: &Tree<Leaf>, positive: bool, fts: &mut Vec<String>, cjk_runs: &mut Vec<String>) {
    match t {
        Tree::Leaf(_) if !positive => {}
        Tree::Leaf(Leaf::Fts(f) | Leaf::Case { cand: f, .. }) => fts.push(f.text()),
        Tree::Leaf(Leaf::Cjk(run)) => cjk_runs.push(run.clone()),
        Tree::Leaf(_) => {}
        Tree::Not(x) => positives(x, !positive, fts, cjk_runs),
        Tree::And(v) | Tree::Or(v) => {
            for x in v {
                positives(x, positive, fts, cjk_runs);
            }
        }
    }
}

/// The checks of a tree; exact leaves become columns. A `known` node is one whose
/// candidates the statement already requires (a top-level conjunct): an exact leaf is then
/// true, and a checked one needs no candidate column.
fn to_eval(t: Tree<Leaf>, cols: &mut Vec<Cond>, known: bool) -> Eval {
    let mut col = |c: Cond| {
        cols.push(c);
        Eval::Col(cols.len() - 1)
    };
    match t {
        Tree::Leaf(leaf) => {
            if let Some(c) = exact(&leaf) {
                return if known { Eval::Const(true) } else { col(c) };
            }
            match leaf {
                Leaf::Case { re, body, cand } => {
                    let check = Eval::Text { re, body };
                    if known {
                        check
                    } else {
                        Eval::And(vec![col(fts_cond(&cand)), check])
                    }
                }
                Leaf::Regex { re, body } => Eval::Text { re, body },
                Leaf::PropRe { key, re } => Eval::PropRe { key, re },
                Leaf::Name { path, m } => Eval::Name { path, m },
                Leaf::Unit(u) => Eval::Unit {
                    kind: u.kind,
                    cand: (!known && u.cand != Cond::True).then(|| {
                        cols.push(u.cand);
                        cols.len() - 1
                    }),
                    arg: u.arg,
                    fts: u.fts,
                    marks: u.marks,
                },
                Leaf::Fts(_) | Leaf::Cjk(_) | Leaf::Tag(_) | Leaf::Prop(..) => Eval::Const(false),
            }
        }
        Tree::Not(x) => Eval::Not(Box::new(to_eval(*x, cols, false))),
        Tree::And(v) => {
            let mut v: Vec<Eval> = v.into_iter().map(|x| to_eval(x, cols, false)).collect();
            v.sort_by_key(Eval::cost);
            Eval::And(v)
        }
        Tree::Or(v) => {
            let mut v: Vec<Eval> = v.into_iter().map(|x| to_eval(x, cols, false)).collect();
            v.sort_by_key(Eval::cost);
            Eval::Or(v)
        }
    }
}

fn has_unit_fts(e: &Eval) -> bool {
    match e {
        Eval::Unit { fts, .. } => !fts.is_empty(),
        Eval::Not(x) => has_unit_fts(x),
        Eval::And(v) | Eval::Or(v) => v.iter().any(has_unit_fts),
        _ => false,
    }
}

/// Plans a parsed query. `Ok(None)` when nothing is left to search for (rule 6). With
/// `match_case`, the whole query is under `match-case:`.
pub(super) fn plan(root: &Node, match_case: bool) -> Result<Option<Plan>, Issue> {
    Ok(lower(root, Scope::Top, match_case)?.map(|root| Plan { root: merge(root) }))
}

impl Plan {
    /// The statement and the checks.
    pub(super) fn compile(self, order: QueryOrder) -> Compiled {
        let root = self.root;
        let all_files = names_files(&root, true);
        let checked = is_checked(&root);
        let (mut snippet_fts, mut snippet_cjk) = (Vec::new(), Vec::new());
        positives(&root, true, &mut snippet_fts, &mut snippet_cjk);

        // Drive from `fts` when the root is, or ands, positive full-text leaves.
        let (drive, rest, eval_root) = match root {
            Tree::And(children) => {
                let (driving, others): (Vec<_>, Vec<_>) =
                    children.into_iter().partition(|c| drive_of(c).is_some());
                let parts: Vec<String> = driving.iter().filter_map(drive_of).collect();
                let rest = Cond::and(others.iter().map(may).collect());
                (drive_text(&parts), rest, (driving, others))
            }
            t => match drive_of(&t) {
                Some(text) => (Some(text), Cond::True, (vec![t], Vec::new())),
                None => (None, may(&t), (Vec::new(), vec![t])),
            },
        };

        let mut cols = Vec::new();
        let (driving, others) = eval_root;
        let mut evals = Vec::new();
        // Every top-level conjunct is required by the statement: the driving ones by its
        // MATCH, the others by its WHERE.
        for t in driving.into_iter().chain(others) {
            evals.push(to_eval(t, &mut cols, true));
        }
        evals.sort_by_key(Eval::cost);
        let eval = if evals.len() == 1 {
            evals.remove(0)
        } else {
            Eval::And(evals)
        };
        if !checked {
            cols.clear();
        }

        let mut sql = String::from("SELECT f.id, f.file_id, f.path, f.name, f.hash IS NOT NULL, ");
        let mut params = Vec::new();
        sql.push_str(if !checked && drive.is_some() {
            "snippet(fts, 1, char(1), char(2), '…', 24)"
        } else {
            "NULL"
        });
        for c in &cols {
            sql.push_str(", ");
            c.render(&mut sql, &mut params);
        }
        if let Some(text) = &drive {
            sql.push_str(" FROM fts JOIN file f ON f.id = fts.rowid WHERE fts MATCH ?");
            params.push(Value::Text(text.clone()));
        } else {
            sql.push_str(" FROM file f WHERE ");
            sql.push_str(if all_files { "1" } else { "f.hash IS NOT NULL" });
        }
        if rest != Cond::True {
            sql.push_str(" AND ");
            rest.render(&mut sql, &mut params);
        }
        if drive.is_some() && order == QueryOrder::Best {
            sql.push_str(" ORDER BY bm25(fts, 5.0, 1.0), f.path");
        } else {
            sql.push_str(" ORDER BY f.path");
        }
        if !checked {
            sql.push_str(" LIMIT ?");
        }
        if let Some(text) = &drive {
            snippet_fts.retain(|t| t != text);
            snippet_fts.insert(0, text.clone());
        }
        Compiled {
            sql,
            params,
            exact: !checked,
            unit_table: has_unit_fts(&eval),
            eval,
            snippet_fts,
            snippet_cjk,
        }
    }
}

/// The parts the statement is driven from, as one FTS5 text.
fn drive_text(parts: &[String]) -> Option<String> {
    match parts {
        [] => None,
        [one] => Some(one.clone()),
        many => Some(
            many.iter()
                .map(|p| format!("({p})"))
                .collect::<Vec<_>>()
                .join(" AND "),
        ),
    }
}
