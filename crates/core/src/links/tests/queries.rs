//! The index queries (row P1-04b) against `fixtures/vaults/expected-queries.json`, which was
//! written by hand from Obsidian's behavior, and against `expected-links.json` for links.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::*;
use crate::api::{LinkOrigin, LinkRef, Snippet};

#[derive(Deserialize)]
struct Tag {
    name: String,
    count: u32,
    notes: u32,
}

#[derive(Deserialize)]
struct Ref {
    from: String,
    link: String,
}

#[derive(Deserialize)]
struct AliasRow {
    alias: String,
    note: String,
}

#[derive(Deserialize)]
struct HeadingRow {
    level: u8,
    text: String,
    line: usize,
}

#[derive(Deserialize)]
struct TaskRow {
    line: usize,
    status: String,
    depth: usize,
    text: String,
}

#[derive(Deserialize)]
struct MentionRow {
    #[serde(rename = "in")]
    note: String,
    line: usize,
    name: String,
    text: String,
}

#[derive(Deserialize)]
struct SearchRow {
    query: String,
    notes: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expected {
    tags: Vec<Tag>,
    files_with_tag: BTreeMap<String, Vec<String>>,
    backlinks: BTreeMap<String, Vec<Ref>>,
    unresolved: Vec<Ref>,
    aliases: Vec<AliasRow>,
    outlines: BTreeMap<String, Vec<HeadingRow>>,
    tasks: BTreeMap<String, Vec<TaskRow>>,
    mentions: BTreeMap<String, Vec<MentionRow>>,
    search: Vec<SearchRow>,
}

fn expected() -> Expected {
    let path = fixture_root().join("../expected-queries.json");
    serde_json::from_slice(&std::fs::read(path).expect("expected-queries.json")).expect("parse")
}

fn links_file() -> BTreeMap<String, Vec<(String, Option<String>)>> {
    #[derive(Deserialize)]
    struct Link {
        link: String,
        to: Option<String>,
    }
    #[derive(Deserialize)]
    struct File {
        notes: BTreeMap<String, Vec<Link>>,
    }
    let path = fixture_root().join("../expected-links.json");
    let file: File = serde_json::from_slice(&std::fs::read(path).expect("links")).expect("parse");
    file.notes
        .into_iter()
        .map(|(note, links)| (note, links.into_iter().map(|l| (l.link, l.to)).collect()))
        .collect()
}

/// The UTF-16 slice of `text`.
fn slice16(text: &str, start: usize, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16(&units[start..end]).expect("a slice on character boundaries")
}

impl Opened {
    fn text(&self, path: &str) -> String {
        self.run(self.vault.read_text(self.id(path))).expect("text")
    }

    /// A link as the fixture names it: the text as written, or `key:` for a property.
    fn named(&self, link: &LinkRef, texts: &mut BTreeMap<String, String>) -> String {
        match (&link.span, &link.property) {
            (Some(span), _) => {
                let text = texts
                    .entry(link.from_path.as_str().to_owned())
                    .or_insert_with(|| self.text(link.from_path.as_str()));
                slice16(text, span.start, span.end)
            }
            (None, Some(key)) => format!("{key}:"),
            (None, None) => panic!("a link without a span or a property"),
        }
    }

    fn refs(&self, links: &[LinkRef]) -> Vec<(String, String)> {
        let mut texts = BTreeMap::new();
        links
            .iter()
            .map(|l| (l.from_path.as_str().to_owned(), self.named(l, &mut texts)))
            .collect()
    }
}

/// How the expected file names a link: the property key and a colon for a property.
fn as_named(link: &str) -> String {
    if link.starts_with('[') || link.starts_with('!') {
        link.to_owned()
    } else {
        format!("{}:", link.split(": ").next().unwrap_or_default())
    }
}

fn pairs(rows: &[Ref]) -> Vec<(String, String)> {
    rows.iter()
        .map(|r| (r.from.clone(), r.link.clone()))
        .collect()
}

#[test]
fn backlinks_match_the_fixture_on_every_backend() {
    let expected = expected();
    let links = links_file();
    // The whole relation, from expected-links.json: target -> (from, link) in path order.
    let mut inverse: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (note, rows) in &links {
        for (link, to) in rows {
            if let Some(to) = to
                && to != note
            {
                inverse
                    .entry(to.clone())
                    .or_default()
                    .push((note.clone(), as_named(link)));
            }
        }
    }
    for rows in inverse.values_mut() {
        rows.sort_by(|a, b| a.0.cmp(&b.0)); // stable: document order inside a note
    }
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        for (target, want) in &expected.backlinks {
            let got = opened
                .run(opened.vault.backlinks(opened.id(target)))
                .unwrap();
            assert_eq!(opened.refs(&got), pairs(want), "{backend:?} {target}");
            for link in &got {
                assert_eq!(
                    link.to_path.as_ref().map(crate::api::VaultPath::as_str),
                    Some(target.as_str())
                );
                assert_eq!(link.to, Some(opened.id(target)));
            }
        }
        // Every file of the vault, against the inverse of the whole fixture.
        let files: Vec<String> = opened
            .listing()
            .iter()
            .filter(|e| e.stat.kind == EntryKind::File)
            .map(|e| e.path.as_str().to_owned())
            .filter(|p| !p.starts_with('.'))
            .collect();
        for file in files {
            let got = opened
                .run(opened.vault.backlinks(opened.id(&file)))
                .unwrap();
            assert_eq!(
                opened.refs(&got),
                inverse.get(&file).cloned().unwrap_or_default(),
                "{backend:?} {file}"
            );
        }
    }
}

#[test]
fn outgoing_and_unresolved_links_match_the_fixture() {
    let expected = expected();
    let links = links_file();
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        for (note, rows) in &links {
            let got = opened
                .run(opened.vault.outgoing_links(opened.id(note)))
                .unwrap();
            let want: Vec<(String, String)> = rows
                .iter()
                .map(|(link, _)| (note.clone(), as_named(link)))
                .collect();
            assert_eq!(opened.refs(&got), want, "{backend:?} {note}");
            let to: Vec<Option<String>> = got
                .iter()
                .map(|l| l.to_path.as_ref().map(|p| p.as_str().to_owned()))
                .collect();
            let want_to: Vec<Option<String>> = rows.iter().map(|(_, to)| to.clone()).collect();
            assert_eq!(to, want_to, "{backend:?} {note}");
            let unresolved = opened
                .run(opened.vault.unresolved_links(Some(opened.id(note))))
                .unwrap();
            let want: Vec<(String, String)> = rows
                .iter()
                .filter(|(_, to)| to.is_none())
                .map(|(link, _)| (note.clone(), as_named(link)))
                .collect();
            assert_eq!(opened.refs(&unresolved), want, "{backend:?} {note}");
        }
        let all = opened.run(opened.vault.unresolved_links(None)).unwrap();
        let mut want = pairs(&expected.unresolved);
        want.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(opened.refs(&all), want, "{backend:?}");
        assert_eq!(all.len(), 15);
        // The kinds are told apart.
        let welcome = opened
            .run(opened.vault.outgoing_links(opened.id("Welcome.md")))
            .unwrap();
        let embed = welcome
            .iter()
            .find(|l| l.target.path == "pixel.png")
            .unwrap();
        assert_eq!(embed.origin, LinkOrigin::Embed);
        assert_eq!(embed.alias.as_deref(), Some("40"));
        let md = welcome
            .iter()
            .find(|l| l.target.path == "Projects/Website Redesign.md")
            .unwrap();
        assert_eq!(md.syntax, crate::api::LinkKind::Markdown);
        let deep = opened
            .run(opened.vault.outgoing_links(opened.id("Books/Deep Work.md")))
            .unwrap();
        let prop = deep
            .iter()
            .find(|l| l.property.as_deref() == Some("cover"))
            .unwrap();
        assert_eq!(prop.origin, LinkOrigin::Property);
        assert!(prop.span.is_none());
    }
}

#[test]
fn tags_count_nested_tags_under_their_parents_without_case() {
    let expected = expected();
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        let got = opened.run(opened.vault.tags()).unwrap();
        let got: Vec<(String, u32, u32)> = got
            .into_iter()
            .map(|t| (t.name, t.count, t.notes))
            .collect();
        let want: Vec<(String, u32, u32)> = expected
            .tags
            .iter()
            .map(|t| (t.name.clone(), t.count, t.notes))
            .collect();
        let problems: Vec<String> = want
            .iter()
            .filter(|w| !got.contains(w))
            .map(|w| format!("missing {w:?}"))
            .chain(
                got.iter()
                    .filter(|g| !want.contains(g))
                    .map(|g| format!("unexpected {g:?}")),
            )
            .collect();
        assert!(problems.is_empty(), "{backend:?}:\n{}", problems.join("\n"));
        assert_eq!(got, want, "{backend:?}: the order");

        for (tag, notes) in &expected.files_with_tag {
            let got = opened
                .run(opened.vault.files_with_tag(tag.clone()))
                .unwrap();
            let got: Vec<String> = got.iter().map(|f| f.path.as_str().to_owned()).collect();
            assert_eq!(&got, notes, "{backend:?} {tag}");
        }
    }
}

#[test]
fn aliases_come_from_the_properties_of_each_note() {
    let expected = expected();
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        let all = opened.run(opened.vault.aliases(None)).unwrap();
        let got: Vec<(String, String)> = all
            .iter()
            .map(|a| (a.alias.clone(), a.path.as_str().to_owned()))
            .collect();
        let want: Vec<(String, String)> = expected
            .aliases
            .iter()
            .map(|a| (a.alias.clone(), a.note.clone()))
            .collect();
        assert_eq!(got, want, "{backend:?}");
        for a in &all {
            assert_eq!(a.id, opened.id(a.path.as_str()));
        }
        let welcome = opened
            .run(opened.vault.aliases(Some(opened.id("Welcome.md"))))
            .unwrap();
        let welcome: Vec<&str> = welcome.iter().map(|a| a.alias.as_str()).collect();
        assert_eq!(welcome, ["Home", "Start here"]);
    }
}

#[test]
fn outlines_list_headings_in_order_with_utf16_spans() {
    let expected = expected();
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        for (note, want) in &expected.outlines {
            let got = opened.run(opened.vault.outline(opened.id(note))).unwrap();
            let got_rows: Vec<(u8, String, usize)> = got
                .iter()
                .map(|h| (h.level, h.text.clone(), h.span.line))
                .collect();
            let want_rows: Vec<(u8, String, usize)> = want
                .iter()
                .map(|h| (h.level, h.text.clone(), h.line))
                .collect();
            assert_eq!(got_rows, want_rows, "{backend:?} {note}");
            // Each span starts where its line starts, counted in UTF-16 units.
            let text = opened.text(note);
            let mut starts = vec![0usize];
            let mut at = 0;
            for c in text.chars() {
                at += c.len_utf16();
                if c == '\n' {
                    starts.push(at);
                }
            }
            for h in &got {
                assert_eq!(h.span.start, starts[h.span.line - 1], "{note} {}", h.text);
                assert!(h.span.end > h.span.start);
            }
        }
    }
}

#[test]
fn tasks_keep_their_status_depth_and_place() {
    let expected = expected();
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        let mut total = 0;
        for (note, want) in &expected.tasks {
            let got = opened
                .run(opened.vault.tasks(Some(opened.id(note))))
                .unwrap();
            let got_rows: Vec<(usize, String, usize, String)> = got
                .iter()
                .map(|t| {
                    (
                        t.task.span.line,
                        t.task.status.to_string(),
                        t.task.depth,
                        t.task.text.clone(),
                    )
                })
                .collect();
            let want_rows: Vec<(usize, String, usize, String)> = want
                .iter()
                .map(|t| (t.line, t.status.clone(), t.depth, t.text.clone()))
                .collect();
            assert_eq!(got_rows, want_rows, "{backend:?} {note}");
            for (t, w) in got.iter().zip(want) {
                assert_eq!(t.task.checked, w.status != " ");
                assert_eq!(t.path.as_str(), note);
            }
            total += got.len();
        }
        let all = opened.run(opened.vault.tasks(None)).unwrap();
        assert!(all.len() >= total);
        let paths: Vec<&str> = all.iter().map(|t| t.path.as_str()).collect();
        let mut sorted = paths.clone();
        sorted.sort_unstable();
        assert_eq!(paths, sorted, "path order");
    }
}

#[test]
fn unlinked_mentions_are_names_and_aliases_outside_links() {
    let expected = expected();
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        for (note, want) in &expected.mentions {
            let got = opened
                .run(opened.vault.unlinked_mentions(opened.id(note)))
                .unwrap();
            let got_rows: Vec<(String, usize, String)> = got
                .iter()
                .map(|m| (m.path.as_str().to_owned(), m.span.line, m.name.clone()))
                .collect();
            let want_rows: Vec<(String, usize, String)> = want
                .iter()
                .map(|m| (m.note.clone(), m.line, m.name.clone()))
                .collect();
            assert_eq!(got_rows, want_rows, "{backend:?} {note}");
            for (m, w) in got.iter().zip(want) {
                let text = opened.text(m.path.as_str());
                assert_eq!(slice16(&text, m.span.start, m.span.end), w.text);
                // The context is the line, with the mention marked.
                let mark = m.context.marks[0];
                assert_eq!(
                    slice16(&m.context.text, mark.start as usize, mark.end as usize),
                    w.text
                );
                assert!(text.lines().nth(m.span.line - 1).unwrap().contains(&w.text));
            }
        }
    }
}

fn marked(snippet: &Snippet) -> Vec<String> {
    snippet
        .marks
        .iter()
        .map(|m| slice16(&snippet.text, m.start as usize, m.end as usize))
        .collect()
}

#[test]
fn search_finds_the_notes_that_hold_every_word() {
    let expected = expected();
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        for row in &expected.search {
            let hits = opened
                .run(opened.vault.search(row.query.clone(), 100))
                .unwrap();
            let mut got: Vec<String> = hits.iter().map(|h| h.path.as_str().to_owned()).collect();
            let unique: BTreeSet<_> = got.iter().cloned().collect();
            assert_eq!(
                unique.len(),
                got.len(),
                "{backend:?} {:?}: a note twice",
                row.query
            );
            got.sort();
            assert_eq!(got, row.notes, "{backend:?} {:?}", row.query);
            for hit in &hits {
                assert_eq!(hit.id, opened.id(hit.path.as_str()));
                let name = hit.path.file_name();
                assert_eq!(hit.title, name.strip_suffix(".md").unwrap_or(name));
                // Marks are inside the snippet text, in order.
                let units = hit.snippet.text.encode_utf16().count();
                let mut last = 0;
                for m in &hit.snippet.marks {
                    assert!(last <= m.start && m.start < m.end && m.end as usize <= units);
                    last = m.end;
                }
            }
        }
    }
}

#[test]
fn search_snippets_mark_what_matched() {
    let opened = open_with(Backend::Memory, &fixture_files());
    let search = |q: &str| opened.run(opened.vault.search(q.to_owned(), 50)).unwrap();

    let hits = search("kanban");
    let board = hits
        .iter()
        .find(|h| h.path.as_str() == "Projects/Kanban Board.md")
        .unwrap();
    assert!(board.snippet.text.to_lowercase().contains("kanban"));
    for hit in &hits {
        let words = marked(&hit.snippet);
        if !hit.snippet.marks.is_empty() {
            assert!(
                words.iter().all(|w| w.to_lowercase().starts_with("kanban")),
                "{words:?}"
            );
        }
    }

    // Diacritics are ignored, and the mark covers the word as written.
    let hit = &search("cafe")[0];
    assert!(
        marked(&hit.snippet)
            .iter()
            .all(|w| w.to_lowercase().starts_with("caf")),
        "{hit:?}"
    );

    // Text without spaces: the snippet is cut from the note's text and marks the run.
    let hits = search("用事");
    assert_eq!(hits.len(), 1);
    assert_eq!(marked(&hits[0].snippet), ["用事"]);
    assert!(hits[0].snippet.text.contains("買い物に行く"));
    assert_eq!(search("会議 grace"), []);
    assert_eq!(search("日本語 compiler"), []);
    let hits = search("ノート welcome");
    assert_eq!(hits.len(), 2, "{hits:?}");
    for hit in &hits {
        let words = marked(&hit.snippet);
        // The snippet is cut around the words FTS5 matched; those are marked.
        assert!(
            words.iter().any(|w| w.to_lowercase() == "welcome"),
            "{words:?}"
        );
    }
}

#[test]
fn search_honours_the_limit_and_ranks_names_first() {
    let opened = open_with(Backend::Memory, &fixture_files());
    let hits = opened
        .run(opened.vault.search("grace".to_owned(), 2))
        .unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(
        opened
            .run(opened.vault.search("grace".to_owned(), 0))
            .unwrap(),
        []
    );
    // A match in the name outranks matches in the text.
    let hits = opened
        .run(opened.vault.search("empty".to_owned(), 10))
        .unwrap();
    assert_eq!(hits[0].path.as_str(), "Notes/Empty.md");
    let hits = opened
        .run(opened.vault.search("grace".to_owned(), 10))
        .unwrap();
    assert_eq!(hits[0].path.as_str(), "People/Grace Hopper.md");
}

#[test]
fn queries_follow_edits_renames_and_deletes() {
    let mut opened = open_with(Backend::Sqlite, &fixture_files());
    let inbox = opened.id("Inbox.md");
    let count = |opened: &Opened| opened.run(opened.vault.backlinks(inbox)).unwrap().len();
    assert_eq!(count(&opened), 6);

    // A new note linking to the inbox, with a tag and a task.
    let note = opened
        .run(opened.vault.create_note(
            path("Extra.md"),
            "# Extra\n\nSee [[Inbox]] #Reading/Later and the inbox.\n\n- [ ] do it\n".to_owned(),
        ))
        .unwrap();
    opened.settle();
    assert_eq!(count(&opened), 7);
    let reading = opened
        .run(opened.vault.tags())
        .unwrap()
        .into_iter()
        .find(|t| t.name == "reading")
        .unwrap();
    assert_eq!((reading.count, reading.notes), (3, 3));
    let later = opened
        .run(opened.vault.files_with_tag("reading/later".to_owned()))
        .unwrap();
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].id, note.id);
    let mentions = opened.run(opened.vault.unlinked_mentions(inbox)).unwrap();
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].path.as_str(), "Extra.md");
    assert_eq!(mentions[0].span.line, 3);
    assert_eq!(
        opened.run(opened.vault.tasks(Some(note.id))).unwrap().len(),
        1
    );

    // Moving the target note: links follow the name, so nothing changes.
    opened
        .run(opened.vault.rename(
            inbox,
            path("Moved/Inbox.md"),
            crate::api::RenameOptions::default(),
        ))
        .unwrap();
    opened.settle();
    assert_eq!(count(&opened), 7);
    assert_eq!(opened.run(opened.vault.outline(inbox)).unwrap().len(), 1);

    // A reopen rebuilds the same answers.
    let before = opened.run(opened.vault.tags()).unwrap();
    opened.reopen();
    assert_eq!(opened.run(opened.vault.tags()).unwrap(), before);

    // Deleting the linking note takes its backlink and its tag away.
    opened
        .run(
            opened
                .vault
                .delete(note.id, crate::api::DeleteMode::Permanent),
        )
        .unwrap();
    opened.settle();
    let inbox = opened.id("Moved/Inbox.md");
    assert_eq!(opened.run(opened.vault.backlinks(inbox)).unwrap().len(), 6);
    assert_eq!(
        opened
            .run(opened.vault.files_with_tag("reading/later".to_owned()))
            .unwrap(),
        []
    );
}

#[test]
fn queries_about_a_file_that_is_not_there_fail_and_a_closed_vault_says_so() {
    let opened = open_with(Backend::Memory, &fixture_files());
    let gone = {
        let id = opened.id("Notes/Empty.md");
        opened
            .run(opened.vault.delete(id, crate::api::DeleteMode::Permanent))
            .unwrap();
        opened.settle();
        id
    };
    assert!(matches!(
        opened.run(opened.vault.backlinks(gone)),
        Err(crate::Error::NotFound { .. })
    ));
    assert!(matches!(
        opened.run(opened.vault.outline(gone)),
        Err(crate::Error::NotFound { .. })
    ));
    // An attachment has no rows of its own, and no headings.
    let pixel = opened.id("Attachments/pixel.png");
    assert_eq!(opened.run(opened.vault.outline(pixel)).unwrap(), []);
    assert_eq!(opened.run(opened.vault.outgoing_links(pixel)).unwrap(), []);
    opened.run(opened.vault.close()).unwrap();
    assert!(matches!(
        opened.run(opened.vault.tags()),
        Err(crate::Error::Closed)
    ));
    assert!(matches!(
        opened.run(opened.vault.search("a".to_owned(), 5)),
        Err(crate::Error::Closed)
    ));
}
