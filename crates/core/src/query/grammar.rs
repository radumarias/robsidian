//! The second pass: tokens to the AST, with `chumsky`.
//!
//! The grammar is total over the tokens `lex` makes: whatever the text, the parser finishes
//! and reports what is wrong through `Emitter`, so one run finds every error of the
//! structure (an unclosed group, a dangling `OR`, ...) and does not stop at the first. A
//! failure of `chumsky` itself (`PErr::unexpected`) is a bug and is reported as one.

use chumsky::error::{Error, LabelError};
use chumsky::input::{Input, MapExtra, ValueInput};
use chumsky::prelude::*;
use chumsky::util::MaybeRef;

use super::ast::{Expr, Node, Op, PropValue, Term};
use super::error::{Issue, QueryErrorKind, STRAY_CLOSE};
use super::lex::Tok;

/// The error type of the parser: an issue found at a span of tokens.
#[derive(Debug, Clone)]
pub(super) struct PErr {
    issue: Issue,
}

impl PErr {
    fn new(kind: QueryErrorKind, span: SimpleSpan) -> Self {
        Self {
            issue: Issue::new(kind, span.start..span.end),
        }
    }

    fn with(kind: QueryErrorKind, span: SimpleSpan, detail: impl Into<String>) -> Self {
        Self {
            issue: Issue::with(kind, span.start..span.end, detail),
        }
    }

    /// `chumsky` found tokens that no rule takes. The grammar accepts every token stream,
    /// so this is a bug, and the message says so.
    fn unexpected(span: SimpleSpan) -> Self {
        Self::with(QueryErrorKind::UnexpectedClose, span, UNEXPECTED)
    }

    pub(super) fn into_issue(self) -> Issue {
        self.issue
    }
}

/// The message of a parser failure that the grammar should make impossible.
pub(super) const UNEXPECTED: &str =
    "Unexpected input. This is a bug in the query parser: please report the query.";

impl<'a, I: Input<'a, Span = SimpleSpan>, L> LabelError<'a, I, L> for PErr {
    fn expected_found<E: IntoIterator<Item = L>>(
        _expected: E,
        _found: Option<MaybeRef<'a, I::Token>>,
        span: I::Span,
    ) -> Self {
        Self::unexpected(span)
    }
}

impl<'a, I: Input<'a, Span = SimpleSpan>> Error<'a, I> for PErr {}

fn range(span: SimpleSpan) -> std::ops::Range<usize> {
    span.start..span.end
}

/// A node that stands in for something already reported as an error.
fn placeholder(span: SimpleSpan) -> Node {
    Node {
        expr: Expr::And(Vec::new()),
        span: range(span),
    }
}

fn leaf(term: Term, span: SimpleSpan) -> Node {
    Node {
        expr: Expr::Term(term),
        span: range(span),
    }
}

/// Two or more nodes as one `And` or `Or`; one node as itself; none as `None`.
fn join(nodes: Vec<Node>, make: fn(Vec<Node>) -> Expr) -> Option<Node> {
    match nodes.len() {
        0 => None,
        1 => nodes.into_iter().next(),
        _ => {
            let span = nodes[0].span.start..nodes[nodes.len() - 1].span.end;
            Some(Node {
                expr: make(nodes),
                span,
            })
        }
    }
}

/// Whether a word is a `prop_word`: no `:` and no `[` (the lexer has taken the rest out).
fn is_prop_word(w: &str) -> bool {
    !w.is_empty() && !w.contains([':', '[', ']'])
}

/// The grammar of `docs/design/query-language.md`, over the tokens. It gives the root, or
/// `None` for a query with no term.
#[allow(clippy::too_many_lines, reason = "one grammar, read top to bottom")]
pub(super) fn query<'a, I>() -> impl Parser<'a, I, Option<Node>, extra::Err<PErr>>
where
    I: ValueInput<'a, Token = Tok, Span = SimpleSpan>,
{
    let expr = recursive(|expr| {
        // Leaves.
        let term = select! {
            Tok::Word(w) => Term::Word(w),
            Tok::Phrase(p) => Term::Phrase(p),
            Tok::Regex(r) => Term::Regex(r),
        }
        .map_with(|t, e| leaf(t, e.span()));
        // What the lexer already reported, and what only follows an error.
        let bad = select! { Tok::Bad => () }.map_with(|(), e| placeholder(e.span()));

        // `( or_expr )`. The parentheses are not part of the inner node's span.
        let group = just(Tok::LParen)
            .map_with(|_, e| e.span())
            .then(expr.clone())
            .then(just(Tok::RParen).map_with(|_, e| e.span()).or_not())
            .validate(
                |((open, inner), close): ((SimpleSpan, Option<Node>), Option<SimpleSpan>),
                 e,
                 emitter| {
                    match (&inner, close) {
                        (_, None) => {
                            emitter.emit(PErr::new(QueryErrorKind::UnclosedGroup, open));
                        }
                        (None, Some(close)) => emitter.emit(PErr::new(
                            QueryErrorKind::EmptyGroup,
                            (open.start..close.end).into(),
                        )),
                        _ => {}
                    }
                    inner.unwrap_or_else(|| placeholder(e.span()))
                },
            );

        // `name:value`. The lexer guarantees a value right after `Tok::Op`.
        let op_value = choice((group.clone(), term, bad));
        let op = select! { Tok::Op(op) => op }
            .map_with(|op, e| (op, e.span()))
            .then(op_value)
            .map_with(|((op, name), arg): ((Op, SimpleSpan), Node), e| Node {
                expr: Expr::Op {
                    op,
                    op_span: name.start..name.end - 1,
                    arg: Box::new(arg),
                },
                span: range(e.span()),
            });
        let op_bare = select! { Tok::OpBare(op) => op }.validate(|op, e, emitter| {
            emitter.emit(PErr::with(
                QueryErrorKind::MissingValue,
                e.span(),
                op.name(),
            ));
            placeholder(e.span())
        });

        // `[name]`, `[name:value]`.
        let prop_close = just(Tok::PropClose).rewind();
        let value_null = select! { Tok::Word(w) if w == "null" => PropValue::Null }
            .then_ignore(prop_close.clone());
        let value_cmp_joined = select! {
            Tok::Word(w) if w.len() > 1 && (w.starts_with('<') || w.starts_with('>')) && is_prop_word(&w[1..]) => w,
        }
        .map(|w| {
            let rest = w[1..].to_owned();
            if w.starts_with('<') { PropValue::Less(rest) } else { PropValue::Greater(rest) }
        })
        .then_ignore(prop_close.clone());
        let value_cmp_apart = select! {
            Tok::Word(w) if w == "<" || w == ">" => w,
        }
        .then(select! { Tok::Word(w) if is_prop_word(&w) => w })
        .map(|(sign, rest)| {
            if sign == "<" {
                PropValue::Less(rest)
            } else {
                PropValue::Greater(rest)
            }
        })
        .then_ignore(prop_close);
        let value_match = expr.clone().try_map(|inner: Option<Node>, span| {
            inner
                .map(|n| PropValue::Match(Box::new(n)))
                .ok_or_else(|| PErr::unexpected(span))
        });
        let prop_value = choice((value_null, value_cmp_joined, value_cmp_apart, value_match));
        let prop_ok = just(Tok::PropOpen)
            .map_with(|_, e| e.span())
            .then(select! { Tok::PropName(n) => n })
            .then(just(Tok::Colon).ignore_then(prop_value).or_not())
            .then(just(Tok::PropClose).map_with(|_, e| e.span()))
            .map(
                |(((open, name), value), close): (
                    ((SimpleSpan, String), Option<PropValue>),
                    SimpleSpan,
                )| Node {
                    expr: Expr::Property { name, value },
                    span: open.start..close.end,
                },
            );
        // Anything else after a `[`: skip to its `]`, over the properties inside it.
        let skip = recursive(|skip| {
            choice((
                just(Tok::PropOpen)
                    .ignore_then(skip.repeated())
                    .ignore_then(just(Tok::PropClose).or_not())
                    .ignored(),
                any()
                    .filter(|t| !matches!(t, Tok::PropOpen | Tok::PropClose))
                    .ignored(),
            ))
        });
        let prop_bad = just(Tok::PropOpen)
            .map_with(|_, e| e.span())
            .then_ignore(skip.repeated())
            .then(just(Tok::PropClose).or_not())
            .validate(|(open, close): (SimpleSpan, Option<Tok>), e, emitter| {
                let detail = if close.is_some() {
                    "[ does not start a property. Write [name], [name:value] or [\"two words\":value]. To search for text that starts with [, write [[."
                } else {
                    "[ is not closed. Add a ] after the property, or write [[ to search for text that starts with [."
                };
                emitter.emit(PErr::with(QueryErrorKind::UnclosedProperty, open, detail));
                placeholder(e.span())
            });
        let property = choice((prop_ok, prop_bad));

        let primary = choice((group, op, op_bare, property, term, bad));

        // `-` binds tightest. `--` is an error, once.
        let neg = just(Tok::Neg)
            .map_with(|_, e| e.span())
            .repeated()
            .at_least(1)
            .collect::<Vec<SimpleSpan>>();
        let negated = neg.then(primary.clone()).validate(
            |(negs, inner): (Vec<SimpleSpan>, Node),
             e: &mut MapExtra<'a, '_, I, extra::Err<PErr>>,
             emitter| {
                if negs.len() > 1 {
                    emitter.emit(PErr::new(
                        QueryErrorKind::DoubleNegation,
                        (negs[0].start..negs[1].end).into(),
                    ));
                }
                Node {
                    expr: Expr::Not(Box::new(inner)),
                    span: range(e.span()),
                }
            },
        );
        let unary = choice((negated, primary));

        // White space is an and, `OR` is an or. A side with nothing in it is an error.
        let and_seq = unary.repeated().collect::<Vec<Node>>();
        let or_tok = just(Tok::Or).map_with(|_, e| e.span());
        and_seq
            .clone()
            .then(or_tok.then(and_seq).repeated().collect::<Vec<_>>())
            .validate(
                |(first, rest): (Vec<Node>, Vec<(SimpleSpan, Vec<Node>)>), e, emitter| {
                    if rest.is_empty() {
                        return join(first, Expr::And);
                    }
                    let mut ors = Vec::new();
                    let mut sides = vec![first];
                    for (or, side) in rest {
                        ors.push(or);
                        sides.push(side);
                    }
                    // An empty side is reported at the `OR` before it, or after it when it is
                    // the first side, so that `a OR OR b` is one error.
                    let mut flagged = Vec::new();
                    for (j, side) in sides.iter().enumerate() {
                        let i = j.saturating_sub(1);
                        if side.is_empty() && !flagged.contains(&i) {
                            flagged.push(i);
                            emitter.emit(PErr::new(QueryErrorKind::DanglingOr, ors[i]));
                        }
                    }
                    let nodes: Vec<Node> = sides
                        .into_iter()
                        .filter_map(|side| join(side, Expr::And))
                        .collect();
                    join(nodes, Expr::Or).or_else(|| Some(placeholder(e.span())))
                },
            )
    });

    // Top level: a `)` here closes nothing. Parse on after it, to find the rest.
    let stray = just(Tok::RParen).map_with(|_, e| e.span());
    expr.clone()
        .then(
            stray
                .then_ignore(expr)
                .repeated()
                .collect::<Vec<SimpleSpan>>(),
        )
        .then_ignore(end())
        .validate(|(root, strays), _, emitter| {
            for span in strays {
                emitter.emit(PErr::with(
                    QueryErrorKind::UnexpectedClose,
                    span,
                    STRAY_CLOSE,
                ));
            }
            root
        })
}
