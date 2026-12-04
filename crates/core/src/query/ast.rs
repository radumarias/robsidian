//! The parsed query: the AST of `docs/design/query-language.md`, "AST".
//!
//! Spans are byte ranges into the query text. [`QueryError`](super::QueryError) carries the
//! UTF-16 positions the API uses.

use std::ops::Range;

use serde::Serialize;

/// A parsed query. `root` is `None` when the text holds only white space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Query {
    /// The whole query, or `None` for an empty one.
    pub root: Option<Node>,
}

/// One node of the tree, with where it is in the query text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Node {
    /// What the node is.
    pub expr: Expr,
    /// Where the node is in the query text, in bytes. The parentheses of a group are not
    /// part of the span of what is inside; an operator's or a `-`'s span runs through the
    /// closing parenthesis of its group.
    pub span: Range<usize>,
}

/// The kinds of node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Expr {
    /// Two or more, flattened: `a b c` is one `And` of three.
    And(Vec<Node>),
    /// Two or more, flattened.
    Or(Vec<Node>),
    /// `-term`, `-(group)`, `-operator:...`.
    Not(Box<Node>),
    /// A word, a phrase or a regex.
    Term(Term),
    /// `file:x`, `line:(a b)`, `match-case:X`.
    Op {
        /// The operator.
        op: Op,
        /// Where the operator's name is, without the colon.
        op_span: Range<usize>,
        /// What the operator holds.
        arg: Box<Node>,
    },
    /// `[name]` or `[name:value]`.
    Property {
        /// The property's name, with the quotes and escapes of a phrase resolved.
        name: String,
        /// What it is compared with, when the query says.
        value: Option<PropValue>,
    },
}

/// A leaf of the query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Term {
    /// As written, without the escapes. A `tag:` word keeps its `#` here.
    Word(String),
    /// The text between the quotes, escapes resolved.
    Phrase(String),
    /// The pattern between the slashes, `\/` turned into `/`.
    Regex(String),
}

/// The operators of v1: a lower-case name, a colon and a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum Op {
    /// `file:`
    File,
    /// `path:`
    Path,
    /// `content:`
    Content,
    /// `tag:`
    Tag,
    /// `line:`
    Line,
    /// `block:`
    Block,
    /// `section:`
    Section,
    /// `task:`
    Task,
    /// `task-todo:`
    TaskTodo,
    /// `task-done:`
    TaskDone,
    /// `match-case:`
    MatchCase,
    /// `ignore-case:`
    IgnoreCase,
}

impl Op {
    /// Every operator, in the order of the grammar's `op_name`.
    pub const ALL: [Op; 12] = [
        Op::File,
        Op::Path,
        Op::Content,
        Op::Tag,
        Op::Line,
        Op::Block,
        Op::Section,
        Op::Task,
        Op::TaskTodo,
        Op::TaskDone,
        Op::MatchCase,
        Op::IgnoreCase,
    ];

    /// The name as written in a query, without the colon: `task-todo`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Op::File => "file",
            Op::Path => "path",
            Op::Content => "content",
            Op::Tag => "tag",
            Op::Line => "line",
            Op::Block => "block",
            Op::Section => "section",
            Op::Task => "task",
            Op::TaskTodo => "task-todo",
            Op::TaskDone => "task-done",
            Op::MatchCase => "match-case",
            Op::IgnoreCase => "ignore-case",
        }
    }
}

/// What a `[property:value]` is compared with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum PropValue {
    /// `[p:null]`
    Null,
    /// `[p:<5]`: the text after the sign, compared by P5-05.
    Less(String),
    /// `[p:>5]`: the text after the sign, compared by P5-05.
    Greater(String),
    /// Any other value: words, phrases, regex, `OR`, groups.
    Match(Box<Node>),
}
