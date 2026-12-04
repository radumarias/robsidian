//! Tests of the parser: the twenty examples of the design note, one test per error kind,
//! the limits, and a property test that the parser never panics.
#![allow(clippy::unwrap_used, reason = "tests")]

use super::*;

// ---------------------------------------------------------------------------------------
// A short way to write the ASTs of the note, which leaves the spans out.
// ---------------------------------------------------------------------------------------

fn node(expr: Expr) -> Node {
    Node { expr, span: 0..0 }
}
fn w(s: &str) -> Node {
    node(Expr::Term(Term::Word(s.to_owned())))
}
fn ph(s: &str) -> Node {
    node(Expr::Term(Term::Phrase(s.to_owned())))
}
fn re(s: &str) -> Node {
    node(Expr::Term(Term::Regex(s.to_owned())))
}
fn and<const N: usize>(nodes: [Node; N]) -> Node {
    node(Expr::And(nodes.into()))
}
fn or<const N: usize>(nodes: [Node; N]) -> Node {
    node(Expr::Or(nodes.into()))
}
fn not(n: Node) -> Node {
    node(Expr::Not(Box::new(n)))
}
fn op(op: Op, arg: Node) -> Node {
    node(Expr::Op {
        op,
        op_span: 0..0,
        arg: Box::new(arg),
    })
}
fn prop(name: &str, value: Option<PropValue>) -> Node {
    node(Expr::Property {
        name: name.to_owned(),
        value,
    })
}

/// The tree with every span set to `0..0`, to compare with what the note writes.
fn strip(mut n: Node) -> Node {
    n.span = 0..0;
    n.expr = match n.expr {
        Expr::And(v) => Expr::And(v.into_iter().map(strip).collect()),
        Expr::Or(v) => Expr::Or(v.into_iter().map(strip).collect()),
        Expr::Not(i) => Expr::Not(Box::new(strip(*i))),
        Expr::Op { op, arg, .. } => Expr::Op {
            op,
            op_span: 0..0,
            arg: Box::new(strip(*arg)),
        },
        Expr::Property { name, value } => Expr::Property {
            name,
            value: value.map(|v| match v {
                PropValue::Match(i) => PropValue::Match(Box::new(strip(*i))),
                other => other,
            }),
        },
        t @ Expr::Term(_) => t,
    };
    n
}

fn parsed(text: &str) -> Node {
    let query = parse(text).unwrap_or_else(|e| panic!("{text:?} gave {e:?}"));
    strip(query.root.unwrap_or_else(|| panic!("{text:?} has no root")))
}

/// `(kind, start, end)` of every error of a query.
fn errors(text: &str) -> Vec<(QueryErrorKind, usize, usize)> {
    parse(text)
        .expect_err(text)
        .iter()
        .map(|e| (e.kind, e.span.start, e.span.end))
        .collect()
}

/// The one error of a query.
fn one(text: &str) -> QueryError {
    let mut errs = parse(text).expect_err(text);
    assert_eq!(errs.len(), 1, "{text:?} gave {errs:?}");
    errs.remove(0)
}

fn at(text: &str, kind: QueryErrorKind, start: usize, end: usize) {
    let e = one(text);
    assert_eq!(
        (e.kind, e.span.start, e.span.end),
        (kind, start, end),
        "{text:?}: {}",
        e.message
    );
    assert_ne!(e.message, "");
}

// ---------------------------------------------------------------------------------------
// The twenty examples of docs/design/query-language.md, "Twenty examples".
// ---------------------------------------------------------------------------------------

#[test]
fn the_twenty_examples_parse_to_the_asts_of_the_note() {
    use Op::{Content, File, IgnoreCase, Line, MatchCase, Path, Section, Tag, TaskTodo};
    let examples: Vec<(&str, Node)> = vec![
        // 1
        ("meeting work", and([w("meeting"), w("work")])),
        // 2
        (
            "meeting work OR meetup personal",
            or([
                and([w("meeting"), w("work")]),
                and([w("meetup"), w("personal")]),
            ]),
        ),
        // 3
        ("meeting -work", and([w("meeting"), not(w("work"))])),
        // 4
        (
            "meeting -(work meetup)",
            and([w("meeting"), not(and([w("work"), w("meetup")]))]),
        ),
        // 5
        ("\"release plan\"", ph("release plan")),
        // 6
        (
            r#""they said \"hello\" to each other""#,
            ph("they said \"hello\" to each other"),
        ),
        // 7
        ("ノート welcome", and([w("ノート"), w("welcome")])),
        // 8
        ("content:\"deep work\"", op(Content, ph("deep work"))),
        // 9
        ("file:2026-12", op(File, w("2026-12"))),
        // 10
        (
            "file:.png OR tag:#reference",
            or([op(File, w(".png")), op(Tag, w("#reference"))]),
        ),
        // 11
        (
            "path:Projects -path:Archive",
            and([op(Path, w("Projects")), not(op(Path, w("Archive")))]),
        ),
        // 12
        (
            r"path:/\d{4}-\d{2}-\d{2}/",
            op(Path, re(r"\d{4}-\d{2}-\d{2}")),
        ),
        // 13
        (
            "tag:#meeting -tag:#meeting/weekly",
            and([op(Tag, w("#meeting")), not(op(Tag, w("#meeting/weekly")))]),
        ),
        // 14
        (
            "task-todo:(priority OR recurring)",
            op(TaskTodo, or([w("priority"), w("recurring")])),
        ),
        // 15
        (r"/\d{4}-\d{2}-\d{2}/", re(r"\d{4}-\d{2}-\d{2}")),
        // 16
        ("line:(mix flour)", op(Line, and([w("mix"), w("flour")]))),
        // 17
        (
            "-line:(grace compiler)",
            not(op(Line, and([w("grace"), w("compiler")]))),
        ),
        // 18
        (
            "section:(agenda release)",
            op(Section, and([w("agenda"), w("release")])),
        ),
        // 19
        (
            "match-case:Deep ignore-case:WORK",
            and([op(MatchCase, w("Deep")), op(IgnoreCase, w("WORK"))]),
        ),
        // 20
        (r"meeting /v\d+/", and([w("meeting"), re(r"v\d+")])),
    ];
    assert_eq!(examples.len(), 20);
    for (text, want) in examples {
        assert_eq!(parsed(text), want, "{text}");
    }
}

/// The spans of a few examples, to the byte.
#[test]
fn spans_are_byte_ranges_of_the_query() {
    let q = parse("meeting -(work meetup) file:x")
        .unwrap()
        .root
        .unwrap();
    let Expr::And(top) = &q.expr else {
        panic!("{q:?}")
    };
    assert_eq!(q.span, 0..29);
    assert_eq!(top[0].span, 0..7);
    // `-` through the closing parenthesis; what is inside, without its parentheses.
    assert_eq!(top[1].span, 8..22);
    let Expr::Not(inner) = &top[1].expr else {
        panic!()
    };
    assert_eq!(inner.span, 10..21);
    // An operator through its value; its name alone for `op_span`.
    assert_eq!(top[2].span, 23..29);
    let Expr::Op { op_span, arg, .. } = &top[2].expr else {
        panic!()
    };
    assert_eq!(*op_span, 23..27);
    assert_eq!(arg.span, 28..29);

    let q = parse("line:(a b)").unwrap().root.unwrap();
    assert_eq!(q.span, 0..10);
    let q = parse("é \"ü\"").unwrap().root.unwrap();
    // Bytes, not UTF-16: `é` and `ü` are two bytes each.
    assert_eq!(q.span, 0..7);
}

// ---------------------------------------------------------------------------------------
// What the grammar says in words.
// ---------------------------------------------------------------------------------------

#[test]
fn an_empty_query_has_no_root() {
    assert_eq!(parse("").unwrap().root, None);
    assert_eq!(parse(" \t\n\u{3000}").unwrap().root, None);
}

#[test]
fn precedence_binds_minus_then_and_then_or() {
    assert_eq!(parsed("-a b"), and([not(w("a")), w("b")]));
    assert_eq!(
        parsed("a b OR c d"),
        or([and([w("a"), w("b")]), and([w("c"), w("d")])])
    );
    assert_eq!(parsed("a OR b c"), or([w("a"), and([w("b"), w("c")])]));
    assert_eq!(parsed("a OR b OR c"), or([w("a"), w("b"), w("c")]));
    assert_eq!(parsed("a b c"), and([w("a"), w("b"), w("c")]));
}

#[test]
fn groups_keep_their_shape() {
    assert_eq!(parsed("a (b c)"), and([w("a"), and([w("b"), w("c")])]));
    assert_eq!(parsed("a(b)"), and([w("a"), w("b")]));
    assert_eq!(parsed("(a)"), w("a"));
    assert_eq!(parsed("((a b))"), and([w("a"), w("b")]));
    assert_eq!(parsed("-(-x)"), not(not(w("x"))));
    assert_eq!(parsed("( a OR b ) c"), and([or([w("a"), w("b")]), w("c")]));
}

#[test]
fn or_is_a_keyword_only_as_a_whole_word_in_capitals() {
    assert_eq!(parsed("a or b"), and([w("a"), w("or"), w("b")]));
    assert_eq!(parsed("a Or b"), and([w("a"), w("Or"), w("b")]));
    assert_eq!(parsed("ORegon"), w("ORegon"));
    assert_eq!(parsed("a \"OR\" b"), and([w("a"), ph("OR"), w("b")]));
    assert_eq!(parsed("file:OR"), op(Op::File, w("OR")));
    assert_eq!(parsed("-OR"), not(w("OR")));
    // A word stops at `(`, `)` and `"`, so these are whole words too.
    assert_eq!(parsed("(a)OR(b)"), or([w("a"), w("b")]));
}

#[test]
fn an_operator_needs_its_lower_case_name_a_colon_and_a_value() {
    assert_eq!(parsed("http://x"), w("http://x"));
    assert_eq!(parsed("12:30"), w("12:30"));
    assert_eq!(parsed("foo:bar"), w("foo:bar"));
    assert_eq!(parsed("File:x"), w("File:x"));
    assert_eq!(parsed("tags:x"), w("tags:x"));
    assert_eq!(parsed("a file:x"), and([w("a"), op(Op::File, w("x"))]));
    // The value of an operator is never an operator.
    assert_eq!(parsed("file:tag:x"), op(Op::File, w("tag:x")));
    assert_eq!(parsed("path:\"a b\""), op(Op::Path, ph("a b")));
    assert_eq!(parsed("path:/a/"), op(Op::Path, re("a")));
    assert_eq!(parsed("-tag:#a"), not(op(Op::Tag, w("#a"))));
    for (text, o) in [
        ("file:x", Op::File),
        ("path:x", Op::Path),
        ("content:x", Op::Content),
        ("tag:x", Op::Tag),
        ("line:x", Op::Line),
        ("block:x", Op::Block),
        ("section:x", Op::Section),
        ("task:x", Op::Task),
        ("task-todo:x", Op::TaskTodo),
        ("task-done:x", Op::TaskDone),
        ("match-case:x", Op::MatchCase),
        ("ignore-case:x", Op::IgnoreCase),
    ] {
        assert_eq!(parsed(text), op(o, w("x")), "{text}");
        assert!(text.starts_with(o.name()));
    }
}

#[test]
fn minus_negates_only_at_the_start_of_a_term() {
    assert_eq!(parsed("e-mail"), w("e-mail"));
    assert_eq!(parsed("a-"), w("a-"));
    assert_eq!(parsed("-"), w("-"));
    assert_eq!(parsed("a - b"), and([w("a"), w("-"), w("b")]));
    assert_eq!(parsed("(a -)"), and([w("a"), w("-")]));
    assert_eq!(parsed("-\"a b\""), not(ph("a b")));
    assert_eq!(parsed("-/a/"), not(re("a")));
    assert_eq!(parsed(" - & \"\" "), and([w("-"), w("&"), ph("")]));
}

#[test]
fn phrases_and_regexes_resolve_their_escapes() {
    assert_eq!(parsed(r#""a\\b""#), ph("a\\b"));
    assert_eq!(parsed(r#""a\nb""#), ph("a\\nb"));
    assert_eq!(parsed(r#""\"""#), ph("\""));
    assert_eq!(parsed(r"/a\/b/"), re("a/b"));
    assert_eq!(parsed(r"/a\.b\\/"), re("a\\.b\\\\"));
    assert_eq!(parsed("/a b/"), re("a b"));
    assert_eq!(parsed("a/b"), w("a/b"));
    assert_eq!(parsed("a/b/"), w("a/b/"));
    assert_eq!(parsed("\"a\"\"b\""), and([ph("a"), ph("b")]));
    assert_eq!(parsed("a\"b\"c"), and([w("a"), ph("b"), w("c")]));
}

#[test]
fn a_wikilink_is_a_word_and_a_lone_bracket_starts_a_property() {
    assert_eq!(parsed("[[Welcome]]"), w("[[Welcome]]"));
    assert_eq!(parsed("a]b"), w("a]b"));
    assert_eq!(parsed("x [[a b]]"), and([w("x"), w("[[a"), w("b]]")]));
}

#[test]
fn properties_parse_in_each_of_their_forms() {
    use PropValue::{Greater, Less, Match, Null};
    assert_eq!(parsed("[status]"), prop("status", None));
    assert_eq!(parsed("[ status ]"), prop("status", None));
    assert_eq!(parsed("[\"two words\"]"), prop("two words", None));
    assert_eq!(
        parsed("[status:draft]"),
        prop("status", Some(Match(Box::new(w("draft")))))
    );
    assert_eq!(parsed("[p:null]"), prop("p", Some(Null)));
    assert_eq!(parsed("[p:<5]"), prop("p", Some(Less("5".into()))));
    assert_eq!(parsed("[p:>5]"), prop("p", Some(Greater("5".into()))));
    assert_eq!(parsed("[p: > 5 ]"), prop("p", Some(Greater("5".into()))));
    assert_eq!(
        parsed("[p:\"null\"]"),
        prop("p", Some(Match(Box::new(ph("null")))))
    );
    assert_eq!(
        parsed("[p:null x]"),
        prop("p", Some(Match(Box::new(and([w("null"), w("x")])))))
    );
    assert_eq!(
        parsed("[p:a OR \"b c\"]"),
        prop("p", Some(Match(Box::new(or([w("a"), ph("b c")])))))
    );
    assert_eq!(
        parsed("[p:(a -b)]"),
        prop("p", Some(Match(Box::new(and([w("a"), not(w("b"))])))))
    );
    assert_eq!(
        parsed("[p:a:b]"),
        prop("p", Some(Match(Box::new(w("a:b")))))
    );
    assert_eq!(parsed("[p:/x/]"), prop("p", Some(Match(Box::new(re("x"))))));
    // A property is a term of the query: it ands, ors and negates.
    assert_eq!(parsed("-[a] b"), and([not(prop("a", None)), w("b")]));
    assert_eq!(parsed("[a] OR [b]"), or([prop("a", None), prop("b", None)]));
    // `[` does not end a word, so this is one word.
    assert_eq!(parsed("[a]OR[b]"), and([prop("a", None), w("OR[b]")]));
    let q = parse("x [status:draft]").unwrap().root.unwrap();
    let Expr::And(v) = &q.expr else { panic!() };
    assert_eq!(v[1].span, 2..16);
}

// ---------------------------------------------------------------------------------------
// One test per error kind, with its span, in UTF-16 code units.
// ---------------------------------------------------------------------------------------

#[test]
fn unclosed_quote() {
    at("\"star wars", QueryErrorKind::UnclosedQuote, 0, 10);
    at("a \"b", QueryErrorKind::UnclosedQuote, 2, 4);
    at("\"a\\\"", QueryErrorKind::UnclosedQuote, 0, 4);
    at("\"a\\", QueryErrorKind::UnclosedQuote, 0, 3);
    let e = one("\"star wars");
    assert!(
        e.message.contains("`\"star wars`") && e.message.contains("closing"),
        "{}",
        e.message
    );
}

#[test]
fn unclosed_regex() {
    at("path:/Daily", QueryErrorKind::UnclosedRegex, 5, 11);
    at("/", QueryErrorKind::UnclosedRegex, 0, 1);
    at("a /b\\/", QueryErrorKind::UnclosedRegex, 2, 6);
    let e = one("path:/Daily");
    assert!(e.message.contains("\\/"), "{}", e.message);
}

#[test]
fn unclosed_group() {
    at("meeting (work", QueryErrorKind::UnclosedGroup, 8, 9);
    at("(", QueryErrorKind::UnclosedGroup, 0, 1);
    at("file:(a OR b", QueryErrorKind::UnclosedGroup, 5, 6);
    assert_eq!(
        errors("(a (b"),
        [
            (QueryErrorKind::UnclosedGroup, 0, 1),
            (QueryErrorKind::UnclosedGroup, 3, 4)
        ]
    );
}

#[test]
fn unexpected_close() {
    at("meeting)", QueryErrorKind::UnexpectedClose, 7, 8);
    at(")", QueryErrorKind::UnexpectedClose, 0, 1);
    at("(a))", QueryErrorKind::UnexpectedClose, 3, 4);
    assert_eq!(
        errors(") a )"),
        [
            (QueryErrorKind::UnexpectedClose, 0, 1),
            (QueryErrorKind::UnexpectedClose, 4, 5)
        ]
    );
}

#[test]
fn empty_group() {
    at("()", QueryErrorKind::EmptyGroup, 0, 2);
    at("a ( ) b", QueryErrorKind::EmptyGroup, 2, 5);
    at("line:()", QueryErrorKind::EmptyGroup, 5, 7);
    at("-()", QueryErrorKind::EmptyGroup, 1, 3);
}

#[test]
fn dangling_or() {
    at("meeting OR", QueryErrorKind::DanglingOr, 8, 10);
    at("OR meeting", QueryErrorKind::DanglingOr, 0, 2);
    at("OR", QueryErrorKind::DanglingOr, 0, 2);
    at("a OR OR b", QueryErrorKind::DanglingOr, 2, 4);
    at("(a OR)", QueryErrorKind::DanglingOr, 3, 5);
    at("(OR a)", QueryErrorKind::DanglingOr, 1, 3);
}

#[test]
fn double_negation() {
    at("--work", QueryErrorKind::DoubleNegation, 0, 2);
    at("a ---b", QueryErrorKind::DoubleNegation, 2, 4);
    at("--(a)", QueryErrorKind::DoubleNegation, 0, 2);
    assert!(parse("-(-work)").is_ok());
    assert!(parse("- -work").is_ok());
}

#[test]
fn missing_value() {
    at("tag: work", QueryErrorKind::MissingValue, 0, 4);
    at("a file:", QueryErrorKind::MissingValue, 2, 7);
    at("(path:)", QueryErrorKind::MissingValue, 1, 6);
    at("tag:-x", QueryErrorKind::MissingValue, 0, 4);
    at("file:[a]", QueryErrorKind::MissingValue, 0, 5);
    let e = one("tag: work");
    assert!(
        e.message.contains("`tag:`") && e.message.contains("tag:word"),
        "{}",
        e.message
    );
}

#[test]
fn not_allowed_here() {
    at("line:(file:x)", QueryErrorKind::NotAllowedHere, 6, 10);
    at("content:(tag:#a)", QueryErrorKind::NotAllowedHere, 9, 12);
    at("task:(line:x)", QueryErrorKind::NotAllowedHere, 6, 10);
    at("tag:(match-case:x)", QueryErrorKind::NotAllowedHere, 5, 15);
    at(
        "match-case:(file:x)",
        QueryErrorKind::NotAllowedHere,
        12,
        16,
    );
    at("file:(file:x)", QueryErrorKind::NotAllowedHere, 6, 10);
    at("line:([a])", QueryErrorKind::NotAllowedHere, 6, 9);
    at("[a:file:x]", QueryErrorKind::NotAllowedHere, 3, 7);
    at("[a:[b]]", QueryErrorKind::NotAllowedHere, 3, 6);
    let e = one("line:(file:x)");
    assert!(
        e.message.contains("`file`") && e.message.contains("`line:`"),
        "{}",
        e.message
    );
    // What the note lists as allowed.
    for ok in [
        "file:(a OR b)",
        "tag:(#a OR #b)",
        "line:(match-case:Ada -draft)",
        "file:(ignore-case:x)",
        "section:(match-case:x y)",
        "content:(-(a b))",
        "task-done:(match-case:\"a b\")",
    ] {
        assert!(parse(ok).is_ok(), "{ok}");
    }
}

#[test]
fn bad_tag() {
    at("tag:\"two words\"", QueryErrorKind::BadTag, 4, 15);
    at("tag:/a/", QueryErrorKind::BadTag, 4, 7);
    at("tag:(#a OR \"b\")", QueryErrorKind::BadTag, 11, 14);
    assert!(parse("tag:(#a OR #b)").is_ok());
}

#[test]
fn bad_regex() {
    at("/(ab/", QueryErrorKind::BadRegex, 0, 5);
    at("a path:/[/", QueryErrorKind::BadRegex, 7, 10);
    let e = one("/(ab/");
    assert!(
        e.message.contains("unclosed group") && e.message.contains("`(`"),
        "{}",
        e.message
    );
    // Look-around and back-references are not in Rust's `regex`.
    at(r"/(?=a)/", QueryErrorKind::BadRegex, 0, 7);
    at(r"/(a)\1/", QueryErrorKind::BadRegex, 0, 7);
    assert!(parse(r"/\d+/").is_ok());
    assert!(parse(r"/(?m)^a$/").is_ok());
}

#[test]
fn regex_too_big() {
    at("/(a{1000}){1000}/", QueryErrorKind::RegexTooBig, 0, 17);
    assert!(parse("/a{1000}/").is_ok());
}

#[test]
fn unclosed_property() {
    at("[status:draft", QueryErrorKind::UnclosedProperty, 0, 1);
    at("a [b", QueryErrorKind::UnclosedProperty, 2, 3);
    at("[", QueryErrorKind::UnclosedProperty, 0, 1);
    // Closed, but not a property.
    at("[]", QueryErrorKind::UnclosedProperty, 0, 1);
    at("[a b]", QueryErrorKind::UnclosedProperty, 0, 1);
    at("[a:]", QueryErrorKind::UnclosedProperty, 0, 1);
    at("[:a]", QueryErrorKind::UnclosedProperty, 0, 1);
    at("[a:b)]", QueryErrorKind::UnclosedProperty, 0, 1);
    at("([a [b c]]) d", QueryErrorKind::UnclosedProperty, 1, 2);
    let e = one("[status:draft");
    assert!(e.message.contains("not closed"), "{}", e.message);
    let e = one("[a b]");
    assert!(e.message.contains("[["), "{}", e.message);
}

#[test]
fn unsupported_is_found_after_the_parse() {
    let text = "block:(dog cat)";
    let q = parse(text).unwrap();
    let errs = q.unsupported(text);
    assert_eq!(errs.len(), 1);
    assert_eq!(
        (errs[0].kind, errs[0].span.start, errs[0].span.end),
        (QueryErrorKind::Unsupported, 0, 5)
    );
    assert!(errs[0].message.contains("block:"));

    let text = "[status:draft]";
    let errs = parse(text).unwrap().unsupported(text);
    assert_eq!(errs.len(), 1);
    assert_eq!(
        (errs[0].kind, errs[0].span.start, errs[0].span.end),
        (QueryErrorKind::Unsupported, 0, 14)
    );
    assert!(errs[0].message.contains("P5-05"));

    // Each one, in order, wherever it is.
    let text = "a -[p] OR (b block:x)";
    let errs = parse(text).unwrap().unsupported(text);
    assert_eq!(
        errs.iter().map(|e| e.span.start).collect::<Vec<_>>(),
        [3, 13]
    );

    let none: Vec<QueryError> = Vec::new();
    assert_eq!(
        parse("meeting -work").unwrap().unsupported("meeting -work"),
        none
    );
    assert_eq!(parse("").unwrap().unsupported(""), none);
}

// ---------------------------------------------------------------------------------------
// Limits.
// ---------------------------------------------------------------------------------------

#[test]
fn too_long() {
    let ok = "a".repeat(1024);
    assert!(parse(&ok).is_ok());
    let long = "a".repeat(1025);
    at(&long, QueryErrorKind::TooLong, 1024, 1025);
    // Characters, not bytes: 1,024 two-byte characters are within the limit.
    assert!(parse(&"é".repeat(1024)).is_ok());
    at(&"é".repeat(1025), QueryErrorKind::TooLong, 1024, 1025);
    // An astral character is two UTF-16 code units.
    at(
        &format!("{}😀", "a".repeat(1024)),
        QueryErrorKind::TooLong,
        1024,
        1026,
    );
    // Nothing else is read: no error from a text that is also too long and unclosed.
    at(
        &format!("({}", "a".repeat(1100)),
        QueryErrorKind::TooLong,
        1024,
        1025,
    );
    // A very long text costs no more than a long one.
    at(&"(".repeat(1_000_000), QueryErrorKind::TooLong, 1024, 1025);
}

#[test]
fn too_deep() {
    let nest = |n: usize| format!("{}a{}", "(".repeat(n), ")".repeat(n));
    assert!(parse(&nest(32)).is_ok());
    at(&nest(33), QueryErrorKind::TooDeep, 32, 33);
    // Operators and negations nest through groups too.
    let ops = |n: usize| format!("{}a{}", "-(".repeat(n), ")".repeat(n));
    assert!(parse(&ops(32)).is_ok());
    at(&ops(33), QueryErrorKind::TooDeep, 65, 66);
    // Not counted: parentheses in a phrase or regex, and groups that closed.
    assert!(parse(&format!("\"{}\"", "(".repeat(40))).is_ok());
    // Deepest input the length limit allows: it must fail, and must not overflow the stack.
    at(&"(".repeat(1024), QueryErrorKind::TooDeep, 32, 33);
    at(&"-(".repeat(512), QueryErrorKind::TooDeep, 65, 66);
}

#[test]
fn groups_that_close_do_not_add_up() {
    let many = "(a) ".repeat(60);
    assert!(parse(&many).is_ok());
}

#[test]
fn too_many_terms() {
    let terms = |n: usize| {
        (0..n)
            .map(|i| format!("t{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert!(parse(&terms(64)).is_ok());
    // The 65th term starts after 64 words and spaces.
    let text = terms(65);
    let start = text.rfind("t64").unwrap();
    at(&text, QueryErrorKind::TooManyTerms, start, start + 3);
    // Terms of every kind and under every operator count, `OR` and `-` do not.
    let mixed = "a -b OR \"c\" /d/ file:e [f] line:(g h) ".repeat(8);
    assert!(parse(&mixed).is_ok(), "{mixed}: 8 x 8 terms");
    let too_many = format!("{mixed}x");
    assert_eq!(errors(&too_many)[0].0, QueryErrorKind::TooManyTerms);
    // Regexes are not compiled once the term limit is passed.
    let regexes = "/(a{999}){99}/ ".repeat(66);
    assert_eq!(errors(&regexes)[0].0, QueryErrorKind::TooManyTerms);
}

#[test]
fn at_most_eight_errors_in_order_of_position() {
    let text = ") ".repeat(20);
    let errs = parse(&text).unwrap_err();
    assert_eq!(errs.len(), MAX_ERRORS);
    assert!(errs.windows(2).all(|w| w[0].span.start < w[1].span.start));
    assert_eq!(errs[0].span.start, 0);
    // Errors of different stages are merged by position.
    let got = errors("(a \"b");
    assert_eq!(
        got,
        [
            (QueryErrorKind::UnclosedGroup, 0, 1),
            (QueryErrorKind::UnclosedQuote, 3, 5)
        ]
    );
    let got = errors("OR \"b");
    assert_eq!(
        got,
        [
            (QueryErrorKind::DanglingOr, 0, 2),
            (QueryErrorKind::UnclosedQuote, 3, 5)
        ]
    );
}

// ---------------------------------------------------------------------------------------
// Positions are UTF-16 code units, and `line` is 1-based.
// ---------------------------------------------------------------------------------------

#[test]
fn positions_count_utf16_code_units() {
    // `😀` is 4 bytes and 2 UTF-16 code units; `é` is 2 bytes and 1.
    at("😀 (work", QueryErrorKind::UnclosedGroup, 3, 4);
    at("é (work", QueryErrorKind::UnclosedGroup, 2, 3);
    at("😀 \"ab", QueryErrorKind::UnclosedQuote, 3, 6);
    at("日本語 )", QueryErrorKind::UnexpectedClose, 4, 5);
    at("é /(a😀/", QueryErrorKind::BadRegex, 2, 8);
}

#[test]
fn lines_are_one_based() {
    let e = one("a\n(b");
    assert_eq!((e.span.line, e.span.start, e.span.end), (2, 2, 3));
    let e = one("a\r\nb\n\n)");
    assert_eq!(e.span.line, 4);
    assert_eq!(one(")").span.line, 1);
}

#[test]
fn errors_serialize_with_camel_case_kinds() {
    let e = one("meeting (work");
    let json = serde_json::to_value(&e).unwrap();
    assert_eq!(json["kind"], "unclosedGroup");
    assert_eq!(json["span"]["start"], 8);
    let back: QueryError = serde_json::from_value(json).unwrap();
    assert_eq!(back, e);
    // The AST serializes too, for P5-08's log.
    let q = parse("a -b").unwrap();
    assert!(serde_json::to_string(&q).unwrap().contains("Not"));
}

// ---------------------------------------------------------------------------------------
// Properties: the parser never panics, and what it says is consistent.
// ---------------------------------------------------------------------------------------

#[cfg(not(target_family = "wasm"))]
mod prop {
    use proptest::prelude::*;

    use super::*;

    /// Every span is in the text, on character boundaries, and children lie inside parents.
    fn spans_hold(text: &str, node: &Node) -> Result<(), TestCaseError> {
        let s = &node.span;
        prop_assert!(s.start <= s.end && s.end <= text.len(), "{s:?} in {text:?}");
        prop_assert!(text.is_char_boundary(s.start) && text.is_char_boundary(s.end));
        let inside = |c: &Node| c.span.start >= s.start && c.span.end <= s.end;
        match &node.expr {
            Expr::And(v) | Expr::Or(v) => {
                prop_assert!(v.len() >= 2, "{node:?}");
                for c in v {
                    prop_assert!(inside(c), "{c:?} in {node:?}");
                    spans_hold(text, c)?;
                }
            }
            Expr::Not(c) => {
                prop_assert!(inside(c));
                spans_hold(text, c)?;
            }
            Expr::Op { op_span, arg, .. } => {
                prop_assert!(op_span.end <= s.end && op_span.start == s.start);
                prop_assert!(text.is_char_boundary(op_span.end));
                prop_assert!(inside(arg));
                spans_hold(text, arg)?;
            }
            Expr::Property { value, .. } => {
                if let Some(PropValue::Match(c)) = value {
                    prop_assert!(inside(c));
                    spans_hold(text, c)?;
                }
            }
            Expr::Term(_) => prop_assert!(s.start < s.end, "an empty term"),
        }
        Ok(())
    }

    fn check(text: &str) -> Result<(), TestCaseError> {
        match parse(text) {
            Ok(q) => {
                if let Some(root) = &q.root {
                    spans_hold(text, root)?;
                }
            }
            Err(errs) => {
                let units = text.encode_utf16().count();
                prop_assert!(!errs.is_empty() && errs.len() <= MAX_ERRORS);
                prop_assert!(errs.windows(2).all(|w| w[0].span.start <= w[1].span.start));
                for e in &errs {
                    prop_assert!(e.span.start <= e.span.end && e.span.end <= units, "{e:?}");
                    prop_assert!(e.span.line >= 1);
                    prop_assert!(!e.message.is_empty());
                    // The grammar is total: `chumsky` never fails on its own.
                    prop_assert!(
                        !e.message.contains("bug in the query parser"),
                        "{text:?}: {e:?}"
                    );
                }
            }
        }
        Ok(())
    }

    /// Characters that mean something to the grammar, so that random text reaches its corners.
    fn syntax() -> impl Strategy<Value = String> {
        let piece = prop_oneof![
            Just("(".to_owned()),
            Just(")".to_owned()),
            Just("\"".to_owned()),
            Just("/".to_owned()),
            Just("\\".to_owned()),
            Just("-".to_owned()),
            Just("[".to_owned()),
            Just("]".to_owned()),
            Just("[[".to_owned()),
            Just(":".to_owned()),
            Just(" ".to_owned()),
            Just("\n".to_owned()),
            Just("OR".to_owned()),
            Just("or".to_owned()),
            Just("null".to_owned()),
            Just("<".to_owned()),
            Just(">5".to_owned()),
            Just("file:".to_owned()),
            Just("tag:".to_owned()),
            Just("line:".to_owned()),
            Just("block:".to_owned()),
            Just("match-case:".to_owned()),
            Just("task-todo:".to_owned()),
            Just("é😀日".to_owned()),
            "[a-z#.]{1,4}",
        ];
        proptest::collection::vec(piece, 0..40).prop_map(|v| v.concat())
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 4000, ..ProptestConfig::default() })]

        #[test]
        fn never_panics_on_pieces_of_the_syntax(text in syntax()) {
            check(&text)?;
        }

        #[test]
        fn never_panics_on_any_text(text in "\\PC{0,300}") {
            check(&text)?;
        }

        #[test]
        fn never_panics_on_any_text_past_the_limit(text in "\\PC{1000,1100}") {
            check(&text)?;
        }

        /// A query of plain words and the operators parses back into the words it has.
        #[test]
        fn words_and_ors_parse_to_what_was_written(
            groups in proptest::collection::vec(proptest::collection::vec("[a-z]{1,6}", 1..4), 1..5)
        ) {
            let text = groups.iter().map(|g| g.join(" ")).collect::<Vec<_>>().join(" OR ");
            let root = parse(&text).unwrap().root.unwrap();
            let words = |n: &Node| -> Vec<String> {
                match &n.expr {
                    Expr::And(v) => v.iter().flat_map(|c| match &c.expr {
                        Expr::Term(Term::Word(w)) => vec![w.clone()],
                        _ => vec![],
                    }).collect(),
                    Expr::Term(Term::Word(w)) => vec![w.clone()],
                    _ => vec![],
                }
            };
            let got: Vec<Vec<String>> = match &root.expr {
                Expr::Or(v) => v.iter().map(words).collect(),
                _ => vec![words(&root)],
            };
            prop_assert_eq!(got, groups);
        }
    }
}
