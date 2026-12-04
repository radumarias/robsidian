use indexmap::IndexMap;
use proptest::prelude::*;

use super::*;
use crate::kanban::apply_edits;
use crate::markdown::PropertyValue as V;

fn s(x: &str) -> V {
    V::String(x.to_owned())
}

fn set(name: &str, value: V) -> PropertyOp {
    PropertyOp::Set {
        name: name.to_owned(),
        value,
    }
}

fn run(text: &str, op: &PropertyOp) -> String {
    let edits = edit(text, op).unwrap_or_else(|e| panic!("{op:?} on {text:?}: {e}"));
    apply_edits(text, &edits)
}

fn names(text: &str) -> Vec<String> {
    read(text).properties.into_iter().map(|p| p.name).collect()
}

#[test]
fn a_scalar_is_replaced_and_every_other_line_stays() {
    let text = "---\n# who\ntitle: \"Quoted: with a colon\"\n\nstatus: draft   # keep me\nn: 1\n---\nBody\n";
    let out = run(text, &set("status", s("done")));
    assert_eq!(
        out,
        "---\n# who\ntitle: \"Quoted: with a colon\"\n\nstatus: done   # keep me\nn: 1\n---\nBody\n"
    );
    let out = run(text, &set("title", s("New: title")));
    assert!(out.contains("title: \"New: title\"\n\nstatus: draft   # keep me\n"));
    assert_eq!(read(&out).properties[0].value, s("New: title"));
}

#[test]
fn strings_that_would_read_as_something_else_are_quoted() {
    for (value, written) in [
        ("true", "\"true\""),
        ("12", "\"12\""),
        ("yes", "\"yes\""),
        ("[[Note]]", "\"[[Note]]\""),
        ("a: b", "\"a: b\""),
        ("#tag", "\"#tag\""),
        ("", "\"\""),
        (" pad", "\" pad\""),
        ("two\nlines", "\"two\\nlines\""),
        ("plain text", "plain text"),
        ("2026-12-01", "2026-12-01"),
    ] {
        let out = run("---\nk: x\n---\n", &set("k", s(value)));
        assert_eq!(out, format!("---\nk: {written}\n---\n"), "{value:?}");
        assert_eq!(read(&out).properties[0].value, s(value));
    }
}

#[test]
fn lists_keep_their_style() {
    let flow = "---\ntags: [a, b]\nx: 1\n---\n";
    assert_eq!(
        run(
            flow,
            &set("tags", V::List(vec![s("a"), s("b c"), s("d,e")]))
        ),
        "---\ntags: [a, b c, \"d,e\"]\nx: 1\n---\n"
    );
    let block = "---\ntags:\n  - a\n  - b\nx: 1\n---\n";
    assert_eq!(
        run(block, &set("tags", V::List(vec![s("a")]))),
        "---\ntags:\n  - a\nx: 1\n---\n"
    );
    let flush = "---\ntags:\n- a\n- b\nx: 1\n---\n";
    assert_eq!(
        run(flush, &set("tags", V::List(vec![s("z"), s("w")]))),
        "---\ntags:\n- z\n- w\nx: 1\n---\n"
    );
    let four = "---\ntags:\n    - a\n---\n";
    assert_eq!(
        run(four, &set("tags", V::List(vec![s("a"), s("b")]))),
        "---\ntags:\n    - a\n    - b\n---\n"
    );
    // A new list is a block list, as Obsidian writes it; an empty one is `[]`.
    assert_eq!(
        run("---\na: 1\n---\n", &set("tags", V::List(vec![s("x")]))),
        "---\na: 1\ntags:\n  - x\n---\n"
    );
    assert_eq!(
        run(block, &set("tags", V::List(vec![]))),
        "---\ntags: []\nx: 1\n---\n"
    );
}

#[test]
fn comments_and_blank_lines_are_not_part_of_a_property() {
    let text = "---\n# top\na: 1\n# about b\nb:\n  - x\n  # inside\n  - y\n\n# about c\nc: 3 # three\n# end\n---\n";
    let out = run(text, &PropertyOp::Delete { name: "b".into() });
    assert_eq!(
        out,
        "---\n# top\na: 1\n# about b\n\n# about c\nc: 3 # three\n# end\n---\n"
    );
    let out = run(text, &set("c", V::Integer(4)));
    assert_eq!(
        out,
        "---\n# top\na: 1\n# about b\nb:\n  - x\n  # inside\n  - y\n\n# about c\nc: 4 # three\n# end\n---\n"
    );
    let out = run(text, &set("b", s("flat")));
    assert_eq!(
        out,
        "---\n# top\na: 1\n# about b\nb: flat\n\n# about c\nc: 3 # three\n# end\n---\n"
    );
    // A new property goes at the end, after the trailing comment.
    let out = run(text, &set("d", V::Bool(true)));
    assert!(out.ends_with("# end\nd: true\n---\n"));
}

#[test]
fn block_scalars_are_replaced_whole() {
    let text =
        "---\nbefore: 1\nnote: |\n  First line\n  # not a comment\n  Second\nafter: 2\n---\n";
    let out = run(text, &set("note", s("short")));
    assert_eq!(out, "---\nbefore: 1\nnote: short\nafter: 2\n---\n");
    let out = run(
        text,
        &PropertyOp::Delete {
            name: "note".into(),
        },
    );
    assert_eq!(out, "---\nbefore: 1\nafter: 2\n---\n");
}

#[test]
fn rename_changes_only_the_key() {
    let text = "---\n'old key': \"v\" # c\nlist:\n  - 1\n---\n";
    let out = run(
        text,
        &PropertyOp::Rename {
            from: "old key".into(),
            to: "new".into(),
        },
    );
    assert_eq!(out, "---\nnew: \"v\" # c\nlist:\n  - 1\n---\n");
    let out = run(
        &out,
        &PropertyOp::Rename {
            from: "new".into(),
            to: "a: b".into(),
        },
    );
    assert!(out.starts_with("---\n\"a: b\": \"v\" # c\n"));
    assert_eq!(names(&out), ["a: b", "list"]);
    assert!(
        edit(
            &out,
            &PropertyOp::Rename {
                from: "list".into(),
                to: "a: b".into()
            }
        )
        .is_err()
    );
    assert!(
        edit(
            &out,
            &PropertyOp::Rename {
                from: "nope".into(),
                to: "x".into()
            }
        )
        .is_err()
    );
}

#[test]
fn crlf_notes_keep_their_line_endings() {
    let text = "---\r\na: 1\r\n# c\r\nb:\r\n  - x\r\n---\r\nBody\r\n";
    let out = run(text, &set("b", V::List(vec![s("x"), s("yy")])));
    assert_eq!(
        out,
        "---\r\na: 1\r\n# c\r\nb:\r\n  - x\r\n  - yy\r\n---\r\nBody\r\n"
    );
    let out = run(text, &set("new", s("v")));
    assert_eq!(
        out,
        "---\r\na: 1\r\n# c\r\nb:\r\n  - x\r\nnew: v\r\n---\r\nBody\r\n"
    );
    let out = run("plain\r\ntext\r\n", &set("a", V::Integer(1)));
    assert_eq!(out, "---\r\na: 1\r\n---\r\nplain\r\ntext\r\n");
}

#[test]
fn empty_and_missing_frontmatter() {
    assert_eq!(
        run("---\n---\nBody\n", &set("a", V::Integer(1))),
        "---\na: 1\n---\nBody\n"
    );
    assert_eq!(
        run("---\n\n---\nBody\n", &set("a", V::Integer(1))),
        "---\n\na: 1\n---\nBody\n"
    );
    assert_eq!(run("Body\n", &set("a", s("x"))), "---\na: x\n---\nBody\n");
    assert_eq!(run("", &set("a", s("x"))), "---\na: x\n---\n");
    assert_eq!(
        run("\u{feff}Body\n", &set("a", s("x"))),
        "\u{feff}---\na: x\n---\nBody\n"
    );
    // Deleting the last property leaves the empty block.
    assert_eq!(
        run(
            "---\na: 1\n---\nBody\n",
            &PropertyOp::Delete { name: "a".into() }
        ),
        "---\n---\nBody\n"
    );
    let none = read("Body\n");
    assert!(!none.has_frontmatter && none.properties.is_empty());
    assert!(edit("Body\n", &PropertyOp::Delete { name: "a".into() }).is_err());
    // No change, no edit.
    let same = edit(
        "---
a: 1
---
",
        &set("a", V::Integer(1)),
    )
    .unwrap();
    assert_eq!(same.len(), 0);
}

#[test]
fn a_frontmatter_that_is_not_valid_yaml_is_refused() {
    let broken = "---\ntags: [unclosed, list\nstatus: : bad\n---\nBody\n";
    assert!(read(broken).error.is_some());
    assert!(edit(broken, &set("a", s("x"))).is_err());
    // So is one with a key the scanner reads differently from the parser.
    assert!(edit("---\n? a\n: 1\nb: 2\n---\n", &set("b", V::Integer(3))).is_err());
}

#[test]
fn types_are_inferred_and_converted() {
    use PropertyKind as K;
    let text = "---\ns: hello\nn: 4\nc: true\nd: 2026-12-01\nt: 2026-12-01T09:30:00\nl: [a, 2]\nm:\n  x: 1\ne:\n---\n";
    let kinds: Vec<_> = read(text)
        .properties
        .iter()
        .map(|p| (p.name.clone(), p.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("s", K::Text),
            ("n", K::Number),
            ("c", K::Checkbox),
            ("d", K::Date),
            ("t", K::Datetime),
            ("l", K::List),
            ("m", K::Object),
            ("e", K::Text)
        ]
        .map(|(n, k)| (n.to_owned(), k))
    );
    let to = |name: &str, kind| PropertyOp::SetType {
        name: name.into(),
        kind,
    };
    let o = run(text, &to("n", K::Text));
    assert!(o.contains("\nn: \"4\"\n"), "{o}");
    assert!(run(text, &to("n", K::List)).contains("\nn:\n  - 4\n"));
    assert!(run(text, &to("l", K::Text)).contains("\nl: a, 2\n"));
    assert!(run(text, &to("c", K::Number)).contains("\nc: 1\n"));
    assert!(run(text, &to("t", K::Date)).contains("\nt: 2026-12-01\n"));
    assert!(run(text, &to("d", K::Datetime)).contains("\nd: 2026-12-01T00:00\n"));
    assert!(run(text, &to("e", K::List)).contains("\ne: []\n"));
    assert!(edit(text, &to("s", K::Number)).is_err());
    assert!(edit(text, &to("m", K::Text)).is_err());
    assert!(edit(text, &to("s", K::Object)).is_err());
    assert!(edit(text, &to("zz", K::Text)).is_err());
    let words = run("---\nn: 4.5\n---\n", &to("n", K::Text));
    assert_eq!(words, "---\nn: \"4.5\"\n---\n");
    assert_eq!(
        run("---\nn: \"7\"\n---\n", &to("n", K::Number)),
        "---\nn: 7\n---\n"
    );
    // Nested values are shown but not set.
    assert!(edit(text, &set("m", V::Map(IndexMap::new()))).is_err());
}

#[test]
fn the_properties_showcase_survives_every_edit() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/vaults/sample/Reference/Properties Showcase.md"),
    )
    .unwrap();
    let before = read(&text);
    assert!(before.error.is_none());
    for p in &before.properties {
        let key = p.name.clone();
        let out = run(&text, &PropertyOp::Delete { name: key.clone() });
        let mut want = before.properties.clone();
        want.retain(|q| q.name != key);
        let got = read(&out).properties;
        assert_eq!(
            got.iter().map(|q| (&q.name, &q.value)).collect::<Vec<_>>(),
            want.iter().map(|q| (&q.name, &q.value)).collect::<Vec<_>>(),
            "{key}"
        );
        if !matches!(p.kind, PropertyKind::Object) {
            let out = run(&text, &set(&key, s("changed")));
            assert_eq!(
                read(&out)
                    .properties
                    .iter()
                    .find(|q| q.name == key)
                    .unwrap()
                    .value,
                s("changed")
            );
            // Every other line is as it was.
            let old: Vec<&str> = text.lines().collect();
            let new: Vec<&str> = out.lines().collect();
            let common = old.iter().filter(|l| new.contains(l)).count();
            assert!(common + 6 >= old.len(), "{key}: {common} of {}", old.len());
        }
        let out = run(
            &text,
            &PropertyOp::Rename {
                from: key.clone(),
                to: "renamed".into(),
            },
        );
        assert_eq!(names(&out).iter().filter(|n| *n == "renamed").count(), 1);
    }
    assert!(run(&text, &set("added", s("x"))).contains("123: numeric key\nadded: x\n---\n"));
}

// The property test: random sequences of edits.

/// One run of lines at the top level of the frontmatter.
#[derive(Debug, Clone)]
enum Seg {
    Comment(String),
    Blank,
    Prop(String, String),
}

impl Seg {
    fn text(&self) -> String {
        match self {
            Seg::Comment(c) => format!("# {c}\n"),
            Seg::Blank => "\n".to_owned(),
            Seg::Prop(_, t) => t.clone(),
        }
    }
}

const POOL: &[&str] = &[
    "title",
    "tags",
    "status",
    "due",
    "n",
    "done",
    "Mixed Case",
    "日本語",
];

fn prop_seg() -> impl Strategy<Value = Seg> {
    (0..POOL.len(), 0..10usize, "[a-z]{1,6}", any::<bool>()).prop_map(
        |(k, style, word, comment)| {
            let key = POOL[k];
            let c = if comment { " # note" } else { "" };
            let text = match style {
                0 => format!("{key}: {word}{c}\n"),
                1 => format!("{key}: \"{word}: x\"{c}\n"),
                2 => format!("{key}: '{word}'{c}\n"),
                3 => format!("{key}: [{word}, b]{c}\n"),
                4 => format!("{key}:{c}\n  - {word}\n  - 2\n"),
                5 => format!("{key}:{c}\n- {word}\n"),
                6 => format!("{key}: |\n  {word}\n  # {word}\n"),
                7 => format!("{key}:{c}\n"),
                8 => format!("{key}: {}{c}\n", word.len()),
                _ => format!("{key}: true{c}\n"),
            };
            Seg::Prop(key.to_owned(), text)
        },
    )
}

fn doc() -> impl Strategy<Value = (Vec<Seg>, bool, String)> {
    let seg = prop_oneof![
        3 => prop_seg(),
        1 => "[a-z ]{0,8}".prop_map(Seg::Comment),
        1 => Just(Seg::Blank),
    ];
    (
        proptest::collection::vec(seg, 0..8),
        any::<bool>(),
        prop_oneof![Just(String::new()), Just("Body #t\n".to_owned())],
    )
        .prop_map(|(mut segs, crlf, body)| {
            // A key twice is not valid YAML: keep the first.
            let mut seen = std::collections::HashSet::new();
            segs.retain(|s| match s {
                Seg::Prop(k, _) => seen.insert(k.clone()),
                _ => true,
            });
            (segs, crlf, body)
        })
}

fn value() -> impl Strategy<Value = V> {
    let scalar = prop_oneof![
        Just(V::Null),
        any::<bool>().prop_map(V::Bool),
        (-1_000_000i64..1_000_000).prop_map(V::Integer),
        (-1.0e9f64..1.0e9).prop_map(V::Float),
        "[ -~日\n\t]{0,10}".prop_map(V::String),
        prop_oneof![
            Just("yes"),
            Just("null"),
            Just("~"),
            Just("0x1F"),
            Just("1e3"),
            Just("[[A]]"),
            Just("-"),
            Just("a #b"),
            Just("2026-12-01")
        ]
        .prop_map(|x| V::String(x.to_owned())),
    ];
    prop_oneof![
        3 => scalar.clone(),
        1 => proptest::collection::vec(scalar, 0..4).prop_map(V::List),
    ]
}

fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => (0..POOL.len()).prop_map(|i| POOL[i].to_owned()),
        1 => prop_oneof![Just("a b"), Just("x:y"), Just("yes"), Just("#h"), Just("q\"uote"), Just("0")].prop_map(str::to_owned),
    ]
}

#[derive(Debug, Clone)]
enum Step {
    Set(String, V),
    Rename(String, String),
    Delete(String),
    Type(String, usize),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (name(), value()).prop_map(|(n, v)| Step::Set(n, v)),
        1 => (name(), name()).prop_map(|(a, b)| Step::Rename(a, b)),
        1 => name().prop_map(Step::Delete),
        1 => (name(), 0..6usize).prop_map(|(n, k)| Step::Type(n, k)),
    ]
}

const KINDS: [PropertyKind; 6] = [
    PropertyKind::Text,
    PropertyKind::List,
    PropertyKind::Number,
    PropertyKind::Checkbox,
    PropertyKind::Date,
    PropertyKind::Datetime,
];

proptest! {
    #![proptest_config(ProptestConfig { cases: 200, ..ProptestConfig::default() })]

    /// Any sequence of edits leaves frontmatter that parses as YAML with the expected keys
    /// and values, and every line of the properties not edited byte-identical.
    #[test]
    fn edits_keep_the_frontmatter_valid_and_the_other_lines_as_they_were(
        (mut segs, crlf, body) in doc(),
        steps in proptest::collection::vec(step(), 1..12),
    ) {
        let eol = if crlf { "\r\n" } else { "\n" };
        let fix = |t: String| if crlf { t.replace('\n', "\r\n") } else { t };
        let build = |segs: &[Seg]| {
            let inner: String = segs.iter().map(Seg::text).collect();
            fix(format!("---\n{inner}---\n{body}"))
        };
        let mut text = build(&segs);
        let mut model: IndexMap<String, V> = parse_yaml(
            &text[find_frontmatter(&text, 0).unwrap().yaml.0..find_frontmatter(&text, 0).unwrap().yaml.1],
        ).unwrap();
        for step in steps {
            // The segments of the CRLF text are its own lines, so work on the text.
            let segs_text: Vec<String> = segs.iter().map(|s| fix(s.text())).collect();
            let at_of = |key: &str| segs.iter().position(|s| matches!(s, Seg::Prop(k, _) if k == key));
            let (op, edited, expect): (PropertyOp, Option<usize>, Option<IndexMap<String, V>>) = match &step {
                Step::Set(n, v) => {
                    let mut m = model.clone();
                    m.insert(n.clone(), v.clone());
                    (set(n, v.clone()), at_of(n), Some(m))
                }
                Step::Rename(a, b) => {
                    if !model.contains_key(a) || model.contains_key(b) || a == b { continue; }
                    let m: IndexMap<String, V> = model.iter().map(|(k, v)| (if k == a { b.clone() } else { k.clone() }, v.clone())).collect();
                    (PropertyOp::Rename { from: a.clone(), to: b.clone() }, at_of(a), Some(m))
                }
                Step::Delete(n) => {
                    if !model.contains_key(n) { continue; }
                    let mut m = model.clone();
                    m.shift_remove(n);
                    (PropertyOp::Delete { name: n.clone() }, at_of(n), Some(m))
                }
                Step::Type(n, k) => (PropertyOp::SetType { name: n.clone(), kind: KINDS[*k] }, at_of(n), None),
            };
            let result = edit(&text, &op);
            let edits = match (&expect, result) {
                (_, Ok(edits)) => edits,
                (Some(_), Err(e)) => panic!("{op:?} refused: {e}\n{text:?}"),
                (None, Err(_)) => continue,
            };
            let new_text = apply_edits(&text, &edits);
            let b = find_frontmatter(&new_text, 0).expect("frontmatter kept");
            let got = parse_yaml(&new_text[b.yaml.0..b.yaml.1]).expect("valid YAML");
            if let Some(m) = &expect {
                let a: Vec<_> = got.iter().collect();
                let w: Vec<_> = m.iter().collect();
                prop_assert_eq!(a, w, "{:?}\n{:?}\n{:?}", op, text, new_text);
            }
            // The text before and after the edited property is byte-identical.
            let head = format!("---{eol}");
            let (pre, post): (String, String) = match edited {
                Some(i) => (
                    format!("{head}{}", segs_text[..i].concat()),
                    format!("{}---{eol}{}", segs_text[i + 1..].concat(), fix(body.clone())),
                ),
                None => (format!("{head}{}", segs_text.concat()), format!("---{eol}{}", fix(body.clone()))),
            };
            // The scan trims trailing comments and blanks off a property: they are other
            // lines, so they stay too; only a deleted or renamed property's own lines go.
            prop_assert!(new_text.starts_with(&pre) || matches!(op, PropertyOp::Rename{..}) , "{:?} head changed\n{:?}\n{:?}\n{:?}", op, text, new_text, segs);
            prop_assert!(new_text.ends_with(&post), "{:?} tail changed\n{:?}\n{:?}", op, text, new_text);
            // Resegment: the edited segment becomes whatever is between.
            let mid = new_text[pre.len().min(new_text.len())..new_text.len() - post.len().min(new_text.len())].to_owned();
            let mid = if matches!(op, PropertyOp::Rename { .. }) { String::new() } else { mid };
            if matches!(op, PropertyOp::Rename { .. }) {
                // Rename: resegment the whole frontmatter by line.
                let inner = &new_text[b.yaml.0..b.yaml.1];
                segs = resegment(inner, eol);
            } else {
                let mut next: Vec<Seg> = segs[..edited.unwrap_or(segs.len())].to_vec();
                let key = match &op {
                    PropertyOp::Set { name, .. } | PropertyOp::SetType { name, .. } => Some(name.clone()),
                    _ => None,
                };
                if let Some(key) = key.filter(|_| !mid.is_empty()) {
                    next.push(Seg::Prop(key, mid.replace("\r\n", "\n")));
                }
                if let Some(i) = edited { next.extend(segs[i + 1..].iter().cloned()); }
                segs = next;
            }
            model = got;
            text = new_text;
        }
        // And the whole result is what the reader sees.
        let r = read(&text);
        prop_assert!(r.error.is_none());
    }
}

/// The segments of `inner`, one per line, with a property's continuation lines kept with it.
fn resegment(inner: &str, eol: &str) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::new();
    for line in inner.split_inclusive('\n') {
        let plain = line.trim_end_matches(['\r', '\n']);
        let seg_text = line.replace(eol, "\n");
        if plain.is_empty() {
            out.push(Seg::Blank);
        } else if let Some(c) = plain.strip_prefix("# ") {
            out.push(Seg::Comment(c.to_owned()));
        } else if plain.starts_with([' ', '-']) && matches!(out.last(), Some(Seg::Prop(..))) {
            if let Some(Seg::Prop(_, t)) = out.last_mut() {
                t.push_str(&seg_text);
            }
        } else {
            let key = scan_key(plain);
            out.push(Seg::Prop(key, seg_text));
        }
    }
    out
}

fn scan_key(line: &str) -> String {
    let k = line.split(": ").next().unwrap_or(line);
    k.trim_end_matches(':').trim_matches(['"', '\'']).to_owned()
}
