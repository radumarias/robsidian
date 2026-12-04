//! The checks that run on the AST after the grammar: the term limit, what each operator may
//! hold, tag values and regexes. `unsupported` finds what parses but does not run yet.

use std::ops::Range;

use regex::RegexBuilder;

use super::ast::{Expr, Node, Op, PropValue, Query, Term};
use super::error::{Issue, QueryError, QueryErrorKind};
use super::{MAX_TERMS, REGEX_SIZE_LIMIT};

/// What a node sits in, which decides what it may hold.
#[derive(Clone, Copy)]
enum Scope {
    /// The query, a group or a `-`: everything.
    Free,
    /// The value of an operator.
    In(Op),
    /// The value of a property.
    InProperty,
}

/// Counts the terms and returns the first one over the limit.
fn count_terms(node: &Node, count: &mut usize, over: &mut Option<Range<usize>>) {
    match &node.expr {
        Expr::And(nodes) | Expr::Or(nodes) => {
            for n in nodes {
                count_terms(n, count, over);
            }
        }
        Expr::Not(inner) | Expr::Op { arg: inner, .. } => count_terms(inner, count, over),
        Expr::Term(_) | Expr::Property { .. } => {
            *count += 1;
            if *count == MAX_TERMS + 1 {
                *over = Some(node.span.clone());
            }
            if let Expr::Property {
                value: Some(PropValue::Match(inner)),
                ..
            } = &node.expr
            {
                count_terms(inner, count, over);
            }
        }
    }
}

/// Whether `scope` may hold the operator `op`.
fn may_hold(scope: Scope, op: Op) -> bool {
    match scope {
        Scope::Free => true,
        // Terms, `OR`, `-`, groups, and the two case operators. `tag:` takes words only,
        // and the case operators take terms only.
        Scope::In(Op::Tag | Op::MatchCase | Op::IgnoreCase) | Scope::InProperty => false,
        Scope::In(_) => matches!(op, Op::MatchCase | Op::IgnoreCase),
    }
}

fn walk(node: &Node, scope: Scope, issues: &mut Vec<Issue>) {
    match &node.expr {
        Expr::And(nodes) | Expr::Or(nodes) => {
            for n in nodes {
                walk(n, scope, issues);
            }
        }
        Expr::Not(inner) => walk(inner, scope, issues),
        Expr::Term(term) => {
            if let (Scope::In(Op::Tag), Term::Phrase(_) | Term::Regex(_)) = (scope, term) {
                issues.push(Issue::new(QueryErrorKind::BadTag, node.span.clone()));
            }
            if let Term::Regex(pattern) = term {
                check_regex(pattern, &node.span, issues);
            }
        }
        Expr::Op { op, op_span, arg } => {
            if may_hold(scope, *op) {
                walk(arg, Scope::In(*op), issues);
            } else {
                let inside = match scope {
                    Scope::In(outer) => format!("`{}:`", outer.name()),
                    Scope::Free | Scope::InProperty => "a property".to_owned(),
                };
                issues.push(Issue::with(
                    QueryErrorKind::NotAllowedHere,
                    op_span.clone(),
                    format!(
                        "`{}` cannot be used inside {inside}. Move it outside, or remove it.",
                        op.name()
                    ),
                ));
            }
        }
        Expr::Property { value, .. } => {
            if matches!(scope, Scope::Free) {
                if let Some(PropValue::Match(inner)) = value {
                    walk(inner, Scope::InProperty, issues);
                }
            } else {
                let inside = match scope {
                    Scope::In(outer) => format!("`{}:`", outer.name()),
                    Scope::Free | Scope::InProperty => "a property".to_owned(),
                };
                issues.push(Issue::with(
                    QueryErrorKind::NotAllowedHere,
                    node.span.clone(),
                    format!(
                        "A property cannot be used inside {inside}. Move it outside, or remove it."
                    ),
                ));
            }
        }
    }
}

/// Compiles the pattern as the executor will, to find a pattern that cannot run.
fn check_regex(pattern: &str, span: &Range<usize>, issues: &mut Vec<Issue>) {
    let built = RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build();
    if let Err(e) = built {
        issues.push(regex_issue(&e, span));
    }
}

/// The error of a pattern the `regex` crate does not build: too big, or not valid.
pub(super) fn regex_issue(e: &regex::Error, span: &Range<usize>) -> Issue {
    match e {
        regex::Error::CompiledTooBig(_) => Issue::new(QueryErrorKind::RegexTooBig, span.clone()),
        e => Issue::with(
            QueryErrorKind::BadRegex,
            span.clone(),
            reason(&e.to_string()),
        ),
    }
}

/// The reason in a `regex` error, with the character at fault when the error points at one.
///
/// The error reads `regex parse error:`, the pattern and a line of `^` under the fault, and
/// `error: <reason>`.
fn reason(message: &str) -> String {
    let lines: Vec<&str> = message.lines().collect();
    let Some(last) = lines.last() else {
        return message.to_owned();
    };
    let why = last.strip_prefix("error: ").unwrap_or(last);
    if let [_, pattern, carets, _] = lines.as_slice()
        && let (Some(pattern), Some(carets)) =
            (pattern.strip_prefix("    "), carets.strip_prefix("    "))
    {
        let column = carets.chars().take_while(|&c| c == ' ').count();
        let width = carets.chars().filter(|&c| c == '^').count();
        let at: String = pattern.chars().skip(column).take(width).collect();
        if !at.is_empty() {
            return format!("{why}, at `{at}` (character {} of the pattern)", column + 1);
        }
    }
    why.to_owned()
}

/// Runs the checks on a parsed query.
pub(super) fn check(root: &Node) -> Vec<Issue> {
    let (mut count, mut over) = (0, None);
    count_terms(root, &mut count, &mut over);
    if let Some(span) = over {
        return vec![Issue::new(QueryErrorKind::TooManyTerms, span)];
    }
    let mut issues = Vec::new();
    walk(root, Scope::Free, &mut issues);
    issues
}

fn find_unsupported(node: &Node, issues: &mut Vec<Issue>) {
    match &node.expr {
        Expr::And(nodes) | Expr::Or(nodes) => {
            for n in nodes {
                find_unsupported(n, issues);
            }
        }
        Expr::Not(inner) => find_unsupported(inner, issues),
        Expr::Op { op: Op::Block, op_span, .. } => issues.push(Issue::with(
            QueryErrorKind::Unsupported,
            op_span.clone(),
            "`block:` is not supported yet. Remove it, or search the text with `line:` or `section:`.",
        )),
        Expr::Op { arg, .. } => find_unsupported(arg, issues),
        Expr::Property { .. } => issues.push(Issue::with(
            QueryErrorKind::Unsupported,
            node.span.clone(),
            "Property search is not supported yet (it comes with P5-05). Remove the [property] term.",
        )),
        Expr::Term(_) => {}
    }
}

impl Query {
    /// The `unsupported` errors of a query that parsed: each `block:` and each `[property]`.
    /// The executor answers a query that has any with these (design note, "Operators in v1
    /// and left out"). `text` is the text the query was parsed from.
    #[must_use]
    pub fn unsupported(&self, text: &str) -> Vec<QueryError> {
        let mut issues = Vec::new();
        if let Some(root) = &self.root {
            find_unsupported(root, &mut issues);
        }
        issues.sort_by_key(|i| i.span.start);
        issues.truncate(super::MAX_ERRORS);
        issues.iter().map(|i| i.render(text)).collect()
    }
}
