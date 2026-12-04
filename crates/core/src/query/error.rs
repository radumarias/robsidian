//! Query errors: a kind, a span in UTF-16 code units and a message.
//!
//! The kinds and their spans are the table "Errors and their positions" of
//! `docs/design/query-language.md`.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::api::Span;

/// What is wrong with a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum QueryErrorKind {
    /// A phrase with no closing `"`.
    UnclosedQuote,
    /// A regex with no closing `/`.
    UnclosedRegex,
    /// A `(` with no `)`.
    UnclosedGroup,
    /// A `)` that closes nothing.
    UnexpectedClose,
    /// `()`.
    EmptyGroup,
    /// An `OR` with no term on one side.
    DanglingOr,
    /// `--`.
    DoubleNegation,
    /// An operator with no value right after its colon.
    MissingValue,
    /// An operator or property inside one that cannot hold it.
    NotAllowedHere,
    /// A `tag:` with a phrase or a regex.
    BadTag,
    /// A regex that the `regex` crate rejects.
    BadRegex,
    /// A regex that compiles to more than 1 MiB.
    RegexTooBig,
    /// A `[` with no `]`, or one that does not start a property.
    UnclosedProperty,
    /// Valid, but not run yet: `block:` and `[property]`.
    Unsupported,
    /// A query of more than 1,024 characters.
    TooLong,
    /// More than 32 levels of nesting.
    TooDeep,
    /// More than 64 terms.
    TooManyTerms,
}

/// One error of a query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct QueryError {
    /// What is wrong.
    pub kind: QueryErrorKind,
    /// Where, in UTF-16 code units of the query text, with the 1-based line of `start`.
    pub span: Span,
    /// The text at fault and how to fix it, for a person or for a model that retries.
    pub message: String,
}

/// What an unmatched `)` says.
pub(super) const STRAY_CLOSE: &str =
    ") closes nothing. Remove it, or add a ( before the terms it should close.";

/// An error found by one stage, with its span in bytes. It becomes a [`QueryError`] once
/// the query text is at hand.
#[derive(Debug, Clone)]
pub(super) struct Issue {
    pub kind: QueryErrorKind,
    pub span: Range<usize>,
    /// What the message needs besides the text at fault: an operator's name, the `regex`
    /// crate's reason.
    pub detail: String,
}

impl Issue {
    pub(super) fn new(kind: QueryErrorKind, span: Range<usize>) -> Self {
        Self {
            kind,
            span,
            detail: String::new(),
        }
    }

    pub(super) fn with(
        kind: QueryErrorKind,
        span: Range<usize>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            span,
            detail: detail.into(),
        }
    }

    /// Turns the issue into an error with UTF-16 positions and a message.
    pub(super) fn render(&self, text: &str) -> QueryError {
        let at = quote(text, &self.span);
        let d = &self.detail;
        let message = match self.kind {
            // These carry their whole message, written where the error is found.
            QueryErrorKind::UnexpectedClose
            | QueryErrorKind::NotAllowedHere
            | QueryErrorKind::UnclosedProperty
            | QueryErrorKind::Unsupported => d.clone(),
            QueryErrorKind::UnclosedQuote => format!(
                "The phrase {at} has no closing \". Add a \" after it, or write \\\" for a quote inside the phrase."
            ),
            QueryErrorKind::UnclosedRegex => format!(
                "The regex {at} has no closing /. Add a / after it. Write \\/ for a slash inside the regex, or quote the text to search for it."
            ),
            QueryErrorKind::UnclosedGroup => {
                "( is not closed. Add a ) after the group, or remove the (.".to_owned()
            }
            QueryErrorKind::EmptyGroup => format!(
                "Nothing inside the parentheses {at}. Put a term between them, or remove them."
            ),
            QueryErrorKind::DanglingOr => {
                "OR needs a term on each side. Add the missing term, or remove OR. To search for the word, write it in quotes or in lower case."
                    .to_owned()
            }
            QueryErrorKind::DoubleNegation => format!(
                "One - is enough: {at} negates twice. Remove one, or write -(-term) to negate a negation."
            ),
            QueryErrorKind::MissingValue => format!(
                "{at} needs a value right after the colon, with no space: {d}:word, {d}:\"two words\" or {d}:(a OR b)."
            ),
            QueryErrorKind::BadTag => format!(
                "tag: takes a tag name such as tag:#work, not {at}. Use a word, or OR, - and parentheses around words."
            ),
            QueryErrorKind::BadRegex => format!("The regex {at} is not valid: {d}."),
            QueryErrorKind::RegexTooBig => format!(
                "The regex {at} compiles to more than 1 MiB. Make it smaller, for example with fewer or smaller repetitions."
            ),
            QueryErrorKind::TooLong => {
                "Queries are limited to 1,024 characters. Cut the query here.".to_owned()
            }
            QueryErrorKind::TooDeep => {
                "At most 32 levels of nesting: this ( is the 33rd. Flatten the query.".to_owned()
            }
            QueryErrorKind::TooManyTerms => {
                "At most 64 terms: this is the 65th. Split the query in two.".to_owned()
            }
        };
        QueryError {
            kind: self.kind,
            span: utf16_span(text, &self.span),
            message,
        }
    }
}

/// The text of a span for a message: in backticks, cut at 24 characters.
fn quote(text: &str, span: &Range<usize>) -> String {
    let part = text.get(span.clone()).unwrap_or_default();
    let mut shown: String = part.chars().take(24).collect();
    if part.chars().nth(24).is_some() {
        shown.push('…');
    }
    format!("`{shown}`")
}

/// Converts a byte span of `text` to UTF-16 code units, with the 1-based line of its start.
pub(super) fn utf16_span(text: &str, span: &Range<usize>) -> Span {
    let before = |at: usize| {
        let at = at.min(text.len());
        text.get(..at).unwrap_or_else(|| {
            let mut i = at;
            while !text.is_char_boundary(i) {
                i -= 1;
            }
            &text[..i]
        })
    };
    let head = before(span.start);
    let start = head.encode_utf16().count();
    let len = text
        .get(span.start.min(text.len())..span.end.min(text.len()))
        .map_or(0, |s| s.encode_utf16().count());
    let line = 1 + head.bytes().filter(|&b| b == b'\n').count();
    Span {
        start,
        end: start + len,
        line,
    }
}
