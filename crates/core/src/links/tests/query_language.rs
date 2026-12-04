//! The query language's executor (row P5-01c) on the fixture vaults.
//!
//! Done when: "The example queries return the fixture's expected results." The twenty
//! examples of `docs/design/query-language.md` run on the sample vault with
//! `fixtures/vaults/query-extra` added, against `fixtures/vaults/expected-query-language.json`,
//! which was written by reading the notes. P1-04b's 23 search queries
//! (`expected-queries.json`) give the same notes through the new executor.

use std::collections::BTreeSet;
use std::path::Path;

use serde::Deserialize;

use super::*;
use crate::query::{QueryOrder, QueryReply, QueryRequest};

#[derive(Deserialize)]
struct Row {
    query: String,
    notes: Vec<String>,
}

#[derive(Deserialize)]
struct Expected {
    queries: Vec<Row>,
}

#[derive(Deserialize)]
struct PropertyQueries {
    property_queries: Expected,
}

#[derive(Deserialize)]
struct Search {
    search: Vec<Row>,
}

fn read_json<T: serde::de::DeserializeOwned>(name: &str) -> T {
    let path = fixture_root().join("..").join(name);
    serde_json::from_slice(&std::fs::read(path).expect(name)).expect(name)
}

/// The sample vault with the files of `query-extra` added at their own paths.
fn vault_files() -> Vec<SourceFile> {
    vault_files_with("query-extra")
}

fn vault_files_with(extra: &str) -> Vec<SourceFile> {
    let mut found = Vec::new();
    for root in [fixture_root(), fixture_root().join("..").join(extra)] {
        walk_into(&root, &root, &mut found);
    }
    found.sort();
    stamp(found)
}

fn walk_into(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            walk_into(root, &path, out);
        } else {
            let relative = path
                .strip_prefix(root)
                .expect("under root")
                .to_str()
                .expect("utf-8 name")
                .replace('\\', "/");
            out.push((relative, std::fs::read(&path).expect("read file")));
        }
    }
}

fn request(query: &str, order: QueryOrder) -> QueryRequest {
    QueryRequest {
        query: query.to_owned(),
        match_case: false,
        order,
        limit: 500,
    }
}

impl Opened {
    /// The paths of a query's hits, in order, checking each hit's id and title.
    fn query_paths(&self, request: QueryRequest) -> Vec<String> {
        let what = request.query.clone();
        let QueryReply::Hits { hits, truncated } = self.run(self.vault.query(request)).unwrap()
        else {
            panic!("{what:?}: not a valid query");
        };
        assert!(!truncated, "{what:?}");
        for hit in &hits {
            assert_eq!(hit.id, self.id(hit.path.as_str()), "{what:?}");
            let name = hit.path.file_name();
            assert_eq!(hit.title, name.strip_suffix(".md").unwrap_or(name));
            let units = hit.snippet.text.encode_utf16().count();
            let mut last = 0;
            for m in &hit.snippet.marks {
                assert!(last <= m.start && m.start < m.end && m.end as usize <= units);
                last = m.end;
            }
        }
        hits.iter().map(|h| h.path.as_str().to_owned()).collect()
    }
}

#[test]
fn the_twenty_examples_return_the_fixtures_results_on_every_backend() {
    let expected: Expected = read_json("expected-query-language.json");
    assert_eq!(expected.queries.len(), 20);
    let files = vault_files();
    for backend in BACKENDS {
        let opened = open_with(backend, &files);
        for row in &expected.queries {
            // Best first: the same notes, each once.
            let got = opened.query_paths(request(&row.query, QueryOrder::Best));
            let unique: BTreeSet<&String> = got.iter().collect();
            assert_eq!(
                unique.len(),
                got.len(),
                "{backend:?} {:?}: twice",
                row.query
            );
            let mut sorted = got.clone();
            sorted.sort();
            assert_eq!(sorted, row.notes, "{backend:?} {:?}", row.query);
            // By path: exactly the file's order. And the same answer every time.
            let by_path = opened.query_paths(request(&row.query, QueryOrder::Path));
            assert_eq!(by_path, row.notes, "{backend:?} {:?} by path", row.query);
            assert_eq!(
                opened.query_paths(request(&row.query, QueryOrder::Best)),
                got,
                "{backend:?} {:?}: not deterministic",
                row.query
            );
        }
    }
}

#[test]
fn property_queries_return_the_fixtures_results_on_every_backend() {
    let expected: PropertyQueries = read_json("expected-query-language.json");
    let expected = expected.property_queries;
    assert!(expected.queries.len() >= 25);
    let files = vault_files_with("query-props");
    for backend in BACKENDS {
        let opened = open_with(backend, &files);
        for row in &expected.queries {
            let by_path = opened.query_paths(request(&row.query, QueryOrder::Path));
            assert_eq!(by_path, row.notes, "{backend:?} {:?}", row.query);
            let mut best = opened.query_paths(request(&row.query, QueryOrder::Best));
            best.sort();
            assert_eq!(best, row.notes, "{backend:?} {:?} best", row.query);
        }
    }
}

#[test]
fn p1_04b_search_queries_give_the_same_notes_through_the_executor() {
    let expected: Search = read_json("expected-queries.json");
    assert_eq!(expected.search.len(), 23);
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        for row in &expected.search {
            let mut got = opened.query_paths(request(&row.query, QueryOrder::Best));
            got.sort();
            assert_eq!(got, row.notes, "{backend:?} {:?}", row.query);
        }
    }
}

#[test]
fn queries_rank_names_first_cap_the_limit_and_honour_match_case() {
    let opened = open_with(Backend::Memory, &vault_files());
    let ask = |query: &str, match_case: bool, limit: u32| {
        let QueryReply::Hits { hits, .. } = opened
            .run(opened.vault.query(QueryRequest {
                query: query.to_owned(),
                match_case,
                order: QueryOrder::Best,
                limit,
            }))
            .unwrap()
        else {
            panic!("{query}")
        };
        hits.into_iter()
            .map(|h| h.path.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    // A match in the name outranks matches in the text.
    assert_eq!(ask("grace", false, 10)[0], "People/Grace Hopper.md");
    assert_eq!(ask("grace", false, 2).len(), 2);
    assert_eq!(ask("grace", false, 1000).len(), 6);
    // Example 19 gives the same with the panel's Match case on: `ignore-case:` keeps WORK.
    let mut with = ask("match-case:Deep ignore-case:WORK", true, 50);
    let mut without = ask("match-case:Deep ignore-case:WORK", false, 50);
    with.sort();
    without.sort();
    assert_eq!(with, without);
    // With Match case on, lower-case `deep work` is Focus.md alone (Query/Focus.md).
    assert_eq!(ask("\"deep work\"", true, 50), ["Query/Focus.md"]);
    // `file:` matches the extension too: `file:md` is every note.
    let notes = ask("file:md", false, 500).len();
    assert_eq!(notes, 47);
}

#[test]
fn bad_and_unsupported_queries_come_back_as_errors() {
    let opened = open_with(Backend::Memory, &fixture_files());
    for (query, kind, start, end) in [
        (
            "block:(dog cat)",
            crate::query::QueryErrorKind::Unsupported,
            0,
            5,
        ),
        (
            "meeting (work",
            crate::query::QueryErrorKind::UnclosedGroup,
            8,
            9,
        ),
    ] {
        let reply = opened
            .run(opened.vault.query(request(query, QueryOrder::Best)))
            .unwrap();
        let QueryReply::Invalid { errors } = reply else {
            panic!("{query}: hits")
        };
        assert_eq!(errors[0].kind, kind, "{query}");
        assert_eq!((errors[0].span.start, errors[0].span.end), (start, end));
        assert_ne!(errors[0].message, "");
    }
    // `search` keeps P1-04b's shape: a query that does not parse finds nothing.
    assert_eq!(
        opened
            .run(opened.vault.search("meeting (work".to_owned(), 10))
            .unwrap(),
        []
    );
}
