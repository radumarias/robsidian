//! The query language (row P5-01b; the design is `docs/design/query-language.md`).
//!
//! [`parse`] turns the text of a search into a [`Query`], or into the [`QueryError`]s that
//! say what is wrong and where. It is a pure function: it reads no index and no note.
//!
//! The planner and executor (row P5-01c) answer a [`QueryRequest`] on the index with a
//! [`QueryReply`]: `plan` turns the AST into one SQL statement over FTS5 and the metadata
//! tables plus the checks Rust runs on its rows, and `exec` runs both
//! ([`Vault::query`](crate::Vault::query)).
//!
//! The parse runs in four steps, each one small:
//!
//! 1. The length limit, counted in characters before anything else is read.
//! 2. `lex` cuts the text into tokens. It decides what depends on where a term starts
//!    (`OR`, operator names, `[[`, a word that stops at `]`) and finds the unclosed phrases
//!    and regexes.
//! 3. The depth limit, counted on the tokens before the parser recurses, so that the
//!    parser's recursion is at most 32 levels deep on any input, Wasm included.
//! 4. `grammar`, a `chumsky` parser over the tokens, builds the tree and reports the
//!    errors of its structure. When the structure is sound, `check` runs the term limit,
//!    the scope rules, the tag rule and the regex compile.
//!
//! `block:` and `[property]` parse. [`Query::unsupported`] finds `block:`, for the executor to
//! answer. Obsidian's own search is the reference for the syntax; the differences are listed
//! in the design note.

mod ast;
mod check;
mod error;
pub(crate) mod exec;
mod grammar;
mod lex;
mod plan;
mod request;

#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod tests;

use chumsky::Parser;
use chumsky::input::{Input, Stream};
use chumsky::span::SimpleSpan;

pub use ast::{Expr, Node, Op, PropValue, Query, Term};
pub use error::{QueryError, QueryErrorKind};
pub use request::{QueryOrder, QueryReply, QueryRequest};

use error::Issue;
use lex::Tok;

/// The longest query, in characters.
pub const MAX_QUERY_CHARS: usize = 1024;
/// The deepest nesting of groups.
pub const MAX_DEPTH: usize = 32;
/// The most terms in a query.
pub const MAX_TERMS: usize = 64;
/// The most errors one parse reports, in order of position.
pub const MAX_ERRORS: usize = 8;
/// The size a regex may compile to, in bytes (`size_limit` and `dfa_size_limit`).
pub const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// Parses the text of a query.
///
/// An empty or white-space query is `Ok` with no root. A bad query gives one to
/// [`MAX_ERRORS`] errors, in order of position, with spans in UTF-16 code units.
///
/// # Errors
///
/// The [`QueryError`]s of a query that is too long or too deep, that does not parse, or
/// whose operators, tags, regexes or number of terms are not allowed.
pub fn parse(text: &str) -> Result<Query, Vec<QueryError>> {
    let fail = |mut issues: Vec<Issue>| {
        issues.sort_by_key(|i| (i.span.start, i.span.end));
        issues.dedup_by(|a, b| a.kind == b.kind && a.span == b.span);
        issues.truncate(MAX_ERRORS);
        Err(issues.iter().map(|i| i.render(text)).collect())
    };

    if let Some(at) = too_long(text) {
        return fail(vec![at]);
    }
    let (tokens, mut issues) = lex::lex(text);
    if let Some(at) = too_deep(&tokens) {
        return fail(vec![at]);
    }

    let stream =
        Stream::from_iter(tokens).map(SimpleSpan::from(text.len()..text.len()), |(t, s)| (t, s));
    let (root, errors) = grammar::query().parse(stream).into_output_errors();
    issues.extend(errors.into_iter().map(grammar::PErr::into_issue));
    let root = root.flatten();
    if issues.is_empty()
        && let Some(root) = &root
    {
        issues = check::check(root);
    }
    if issues.is_empty() {
        Ok(Query { root })
    } else {
        fail(issues)
    }
}

/// The first character over the limit, as an error.
fn too_long(text: &str) -> Option<Issue> {
    // A character is at most 4 bytes: a text of 1,024 bytes or fewer is never too long.
    if text.len() <= MAX_QUERY_CHARS {
        return None;
    }
    let (at, c) = text.char_indices().nth(MAX_QUERY_CHARS)?;
    Some(Issue::new(QueryErrorKind::TooLong, at..at + c.len_utf8()))
}

/// The first `(` over the depth limit, as an error.
fn too_deep(tokens: &[(Tok, SimpleSpan)]) -> Option<Issue> {
    let mut depth = 0usize;
    for (tok, span) in tokens {
        match tok {
            Tok::LParen => {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Some(Issue::new(QueryErrorKind::TooDeep, span.start..span.end));
                }
            }
            Tok::RParen => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}
