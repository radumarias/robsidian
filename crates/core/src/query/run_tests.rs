//! Tests of the planner and executor (row P5-01c): the SQL and FTS5 text of the design
//! note's twenty examples, the checks on a small index, the budgets, and a property test
//! that no query makes SQLite or FTS5 fail.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

use std::sync::Arc;

use rusqlite::types::Value;

use super::exec::{Budgets, run_with};
use super::plan::{Compiled, plan};
use super::{QueryErrorKind, QueryOrder, QueryReply, QueryRequest, parse};
use crate::api::{FileId, VaultPath};
use crate::env::ManualEnv;
use crate::index::{Change, Index, ObsidianResolver};

fn compiled(text: &str) -> Compiled {
    let query = parse(text).unwrap();
    plan(query.root.as_ref().unwrap(), false)
        .unwrap()
        .unwrap()
        .compile(QueryOrder::Best)
}

fn texts(params: &[Value]) -> Vec<String> {
    params
        .iter()
        .map(|v| match v {
            Value::Text(t) => t.clone(),
            v => format!("{v:?}"),
        })
        .collect()
}

/// The examples of the design note, with the FTS5 and SQL parameters the note gives.
#[test]
#[allow(clippy::too_many_lines, reason = "one row per example")]
fn the_twenty_examples_plan_as_the_note_says() {
    // (query, parameters, exact, driven from fts)
    let rows: [(&str, &[&str], bool, bool); 20] = [
        (
            "meeting work",
            &[r#"("meeting" *) AND ("work" *)"#],
            true,
            true,
        ),
        (
            "meeting work OR meetup personal",
            &[r#"(("meeting" *) AND ("work" *)) OR (("meetup" *) AND ("personal" *))"#],
            true,
            true,
        ),
        (
            "meeting -work",
            &[r#"("meeting" *) NOT ("work" *)"#],
            true,
            true,
        ),
        (
            "meeting -(work meetup)",
            &[r#"("meeting" *) NOT (("work" *) AND ("meetup" *))"#],
            true,
            true,
        ),
        (r#""release plan""#, &[r#""release plan""#], true, true),
        (
            r#""they said \"hello\" to each other""#,
            &[r#""they said ""hello"" to each other""#],
            true,
            true,
        ),
        (
            "ノート welcome",
            &[r#""welcome" *"#, r#""ノート""#],
            true,
            true,
        ),
        (
            r#"content:"deep work""#,
            &[r#"body : ("deep work")"#],
            true,
            true,
        ),
        ("file:2026-12", &[], false, false),
        (
            "file:.png OR tag:#reference",
            &["reference", "reference/", "reference0"],
            false,
            false,
        ),
        ("path:Projects -path:Archive", &[], false, false),
        (r"path:/\d{4}-\d{2}-\d{2}/", &[], false, false),
        (
            "tag:#meeting -tag:#meeting/weekly",
            &[
                "meeting",
                "meeting/",
                "meeting0",
                "meeting/weekly",
                "meeting/weekly/",
                "meeting/weekly0",
            ],
            true,
            false,
        ),
        (
            "task-todo:(priority OR recurring)",
            &[r#"body : (("priority" *) OR ("recurring" *))"#],
            false,
            false,
        ),
        (r"/\d{4}-\d{2}-\d{2}/", &[], false, false),
        (
            "line:(mix flour)",
            &[r#"body : (("mix" *) AND ("flour" *))"#],
            false,
            false,
        ),
        (
            "-line:(grace compiler)",
            &[r#"body : (("grace" *) AND ("compiler" *))"#],
            false,
            false,
        ),
        (
            "section:(agenda release)",
            &[r#"body : (("agenda" *) AND ("release" *))"#],
            false,
            false,
        ),
        (
            "match-case:Deep ignore-case:WORK",
            &[r#"("Deep" *) AND ("WORK" *)"#],
            false,
            true,
        ),
        (r"meeting /v\d+/", &[r#""meeting" *"#], false, true),
    ];
    for (query, params, exact, driven) in rows {
        let c = compiled(query);
        assert_eq!(texts(&c.params), params, "{query}");
        assert_eq!(c.exact, exact, "{query}: exact");
        assert_eq!(
            c.sql.contains("FROM fts JOIN file f"),
            driven,
            "{query}: {}",
            c.sql
        );
        assert_eq!(c.sql.contains("bm25"), driven, "{query}: order");
    }
    // Which files can be results: every file for a positive `file:`/`path:`, else notes.
    assert!(compiled("file:2026-12").sql.contains("WHERE 1 "));
    assert!(
        compiled(r"/\d{4}/")
            .sql
            .contains("WHERE f.hash IS NOT NULL")
    );
    assert!(compiled("-file:x").sql.contains("WHERE f.hash IS NOT NULL"));
    // Example 17: the unit's candidates are a column, every note a candidate.
    let c = compiled("-line:(grace compiler)");
    assert!(
        c.sql
            .contains(") FROM file f WHERE f.hash IS NOT NULL ORDER BY f.path")
    );
    // Example 14: the candidates are required by the statement itself.
    let c = compiled("task-todo:(priority OR recurring)");
    assert!(
        c.sql.contains("SELECT note FROM task WHERE checked = 0"),
        "{}",
        c.sql
    );
    assert!(c.unit_table);
    // Short runs without spaces go through LIKE, escaped.
    let c = compiled("用事");
    assert_eq!(texts(&c.params), ["%用事%"]);
    assert!(c.sql.contains("LIKE ? ESCAPE '\\'"));
}

/// An index of a few notes, and the ids it gave them.
fn index(notes: &[(&str, Option<&str>)]) -> Index {
    let env = ManualEnv::new(3);
    let index = Index::memory(Arc::new(ObsidianResolver)).unwrap();
    let changes = notes
        .iter()
        .map(|(path, text)| Change::Put {
            id: FileId::generate(&env),
            path: VaultPath::new(*path).unwrap(),
            text: text.map(str::to_owned),
        })
        .collect();
    index.apply(changes).unwrap();
    index
}

fn ask(index: &Index, query: &str, match_case: bool, budgets: Budgets) -> QueryReply {
    let request = QueryRequest {
        query: query.to_owned(),
        match_case,
        order: QueryOrder::Path,
        limit: 500,
    };
    index.read(|c| run_with(c, &request, budgets)).unwrap()
}

const PLENTY: Budgets = Budgets {
    text: 1 << 30,
    units: 1 << 30,
};

fn paths(reply: &QueryReply) -> Vec<String> {
    match reply {
        QueryReply::Hits { hits, .. } => hits.iter().map(|h| h.path.as_str().to_owned()).collect(),
        QueryReply::Invalid { errors } => panic!("{errors:?}"),
    }
}

fn small() -> Index {
    index(&[
        (
            "a.md",
            Some("# A\n\nCafé au lait.\n- [ ] Buy MILK today\n- [x] Pay rent"),
        ),
        (
            "b.md",
            Some("# B\n\nmilk and honey\n\n## Shop\n\nbuy bread\n"),
        ),
        ("c.md", Some("Visit 東京の会議 soon. e-mail me.")),
        ("img/Cafe.PNG", None),
        ("Notes/Big Plan.md", Some("plan\n")),
    ])
}

#[test]
fn checks_on_units_case_names_and_regexes() {
    let ix = small();
    let q = |text: &str| paths(&ask(&ix, text, false, PLENTY));
    assert_eq!(q("line:(buy milk)"), ["a.md"]);
    assert_eq!(q("section:(milk bread)"), Vec::<String>::new());
    assert_eq!(q("section:(shop bread)"), ["b.md"]);
    assert_eq!(q("task:milk"), ["a.md"]);
    assert_eq!(q("task-done:milk"), Vec::<String>::new());
    assert_eq!(q("task-done:rent"), ["a.md"]);
    assert_eq!(q("task-todo:(-rent)"), ["a.md"]);
    // Exact case: MILK only in a.md.
    assert_eq!(q("match-case:MILK"), ["a.md"]);
    assert_eq!(q("match-case:milk"), ["b.md"]);
    assert_eq!(q("line:(match-case:MILK buy)"), ["a.md"]);
    // Diacritics are folded for words, not under match-case.
    assert_eq!(q("cafe"), ["a.md"]);
    assert_eq!(q("match-case:Cafe"), Vec::<String>::new());
    // Names: with the extension, case and diacritics ignored; attachments included.
    assert_eq!(q("file:café"), ["img/Cafe.PNG"]);
    assert_eq!(q("file:md"), ["Notes/Big Plan.md", "a.md", "b.md", "c.md"]);
    assert_eq!(q("file:.png"), ["img/Cafe.PNG"]);
    assert_eq!(q("file:(match-case:.png)"), Vec::<String>::new());
    assert_eq!(q("path:notes/"), ["Notes/Big Plan.md"]);
    assert_eq!(q("file:/^big/"), ["Notes/Big Plan.md"]);
    // Regexes: on the name, then the text; case ignored unless match-case.
    assert_eq!(q("/ork/"), Vec::<String>::new());
    assert_eq!(q("/big pl/"), ["Notes/Big Plan.md"]);
    assert_eq!(q("/milk/"), ["a.md", "b.md"]);
    assert_eq!(q("match-case:/milk/"), ["b.md"]);
    assert_eq!(q("content:/^plan/"), ["Notes/Big Plan.md"]);
    assert_eq!(q("content:/big/"), Vec::<String>::new());
    // Runs without spaces are substrings, in a line too.
    assert_eq!(q("会議"), ["c.md"]);
    assert_eq!(q("line:(東京 visit)"), ["c.md"]);
    // A query of negations only: every note, never an attachment.
    assert_eq!(q("-milk"), ["Notes/Big Plan.md", "c.md"]);
    assert_eq!(q("-/zzz/"), ["Notes/Big Plan.md", "a.md", "b.md", "c.md"]);
    // Wordless terms are dropped; a query left with nothing finds nothing.
    assert_eq!(q(" - & \"\" "), Vec::<String>::new());
    assert_eq!(q("milk &"), ["a.md", "b.md"]);
    // The panel's Match case is a match-case: around the query; ignore-case: undoes it.
    let mc = |text: &str| paths(&ask(&ix, text, true, PLENTY));
    assert_eq!(mc("milk"), ["b.md"]);
    assert_eq!(mc("ignore-case:milk"), ["a.md", "b.md"]);
}

#[test]
fn snippets_come_from_what_matched() {
    let ix = small();
    let hits = |text: &str| match ask(&ix, text, false, PLENTY) {
        QueryReply::Hits { hits, .. } => hits,
        QueryReply::Invalid { errors } => panic!("{errors:?}"),
    };
    let marked = |s: &crate::api::Snippet| -> Vec<String> {
        let units: Vec<u16> = s.text.encode_utf16().collect();
        s.marks
            .iter()
            .map(|m| String::from_utf16(&units[m.start as usize..m.end as usize]).unwrap())
            .collect()
    };
    let h = &hits("task:milk")[0];
    assert_eq!(h.snippet.text, "Buy MILK today");
    assert_eq!(marked(&h.snippet), ["MILK"]);
    let h = &hits("/hon+ey/")[0];
    assert_eq!(h.snippet.text, "milk and honey");
    assert_eq!(marked(&h.snippet), ["honey"]);
    let h = &hits("section:(shop bread)")[0];
    assert_eq!(h.snippet.text, "## Shop");
    assert_eq!(marked(&h.snippet), ["Shop"]);
    // A hit by name only has no snippet.
    assert_eq!(hits("file:.png")[0].snippet.text, "");
    // An exact hit through full text gets FTS5's snippet.
    let h = &hits("honey OR file:zzz")[0];
    assert_eq!(marked(&h.snippet), ["honey"]);
}

#[test]
fn unsupported_and_bad_queries_answer_with_errors() {
    let ix = small();
    for (text, kind) in [
        ("block:(dog cat)", QueryErrorKind::Unsupported),
        ("[status:draft]", QueryErrorKind::Unsupported),
        ("milk [aliases]", QueryErrorKind::Unsupported),
        ("\"star wars", QueryErrorKind::UnclosedQuote),
        ("/(ab/", QueryErrorKind::BadRegex),
    ] {
        match ask(&ix, text, false, PLENTY) {
            QueryReply::Invalid { errors } => assert_eq!(errors[0].kind, kind, "{text}"),
            QueryReply::Hits { .. } => panic!("{text}: hits"),
        }
    }
    // An empty query finds nothing, and so does a limit of 0.
    assert_eq!(paths(&ask(&ix, "   ", false, PLENTY)), Vec::<String>::new());
    let request = QueryRequest {
        query: "milk".to_owned(),
        match_case: false,
        order: QueryOrder::Best,
        limit: 0,
    };
    assert_eq!(
        paths(&ix.read(|c| super::exec::run(c, &request)).unwrap()),
        Vec::<String>::new()
    );
}

#[test]
fn budgets_cut_the_scan_the_same_way_every_time() {
    let notes: Vec<(String, String)> = (0..20)
        .map(|i| {
            (
                format!("n{i:02}.md"),
                format!("line {i}\n{}\n", "x".repeat(100)),
            )
        })
        .collect();
    let refs: Vec<(&str, Option<&str>)> = notes
        .iter()
        .map(|(p, t)| (p.as_str(), Some(t.as_str())))
        .collect();
    let ix = index(&refs);
    // Each note is a little over 100 bytes: 1,000 bytes of text reach 9 notes.
    let small_text = Budgets {
        text: 1000,
        units: 1 << 30,
    };
    let first = ask(&ix, "/x+/", false, small_text);
    let QueryReply::Hits { hits, truncated } = &first else {
        panic!()
    };
    assert!(*truncated);
    assert_eq!(hits.len(), 9);
    assert_eq!(hits[0].path.as_str(), "n00.md");
    assert_eq!(first, ask(&ix, "/x+/", false, small_text));
    // The unit budget counts the text inserted into `q_unit`.
    let small_units = Budgets {
        text: 1 << 30,
        units: 500,
    };
    let QueryReply::Hits { hits, truncated } = ask(&ix, "line:x", false, small_units) else {
        panic!()
    };
    assert!(truncated);
    assert_eq!(hits.len(), 4);
    // Under the budgets, everything.
    let QueryReply::Hits { hits, truncated } = ask(&ix, "line:x", false, PLENTY) else {
        panic!()
    };
    assert!(!truncated);
    assert_eq!(hits.len(), 20);
}

#[cfg(not(target_family = "wasm"))]
mod prop {
    use proptest::prelude::*;

    use super::*;

    /// Pieces of the syntax and of FTS5's, so that random queries reach every leaf kind.
    fn query() -> impl Strategy<Value = String> {
        let piece = prop_oneof![
            Just("(".to_owned()),
            Just(")".to_owned()),
            Just("\"".to_owned()),
            Just("/".to_owned()),
            Just("\\".to_owned()),
            Just("-".to_owned()),
            Just(" ".to_owned()),
            Just(" OR ".to_owned()),
            Just("*".to_owned()),
            Just("^".to_owned()),
            Just("NEAR(".to_owned()),
            Just("AND".to_owned()),
            Just("NOT".to_owned()),
            Just("title:".to_owned()),
            Just("body:".to_owned()),
            Just("{".to_owned()),
            Just("%_".to_owned()),
            Just("'".to_owned()),
            Just("file:".to_owned()),
            Just("path:".to_owned()),
            Just("content:".to_owned()),
            Just("tag:#".to_owned()),
            Just("line:".to_owned()),
            Just("section:".to_owned()),
            Just("task:".to_owned()),
            Just("task-todo:".to_owned()),
            Just("task-done:".to_owned()),
            Just("match-case:".to_owned()),
            Just("ignore-case:".to_owned()),
            Just("é😀日本".to_owned()),
            Just("用".to_owned()),
            "[a-zA-Z0-9.]{1,5}",
        ];
        proptest::collection::vec(piece, 0..24).prop_map(|v| v.concat())
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 1500, ..ProptestConfig::default() })]

        /// Every MATCH text the planner makes is accepted by FTS5, and every statement
        /// prepares and runs: a query either has hits or errors, never a SQLite failure.
        #[test]
        fn no_query_makes_sqlite_or_fts5_fail(text in query()) {
            let ix = small();
            for match_case in [false, true] {
                let request = QueryRequest {
                    query: text.clone(),
                    match_case,
                    order: QueryOrder::Best,
                    limit: 50,
                };
                let reply = ix.read(|c| super::super::exec::run(c, &request));
                prop_assert!(reply.is_ok(), "{text:?}: {reply:?}");
            }
        }
    }
}
