//! Every link of the fixture vault against `fixtures/vaults/expected-links.json`, which was
//! written by hand from Obsidian's rules before the resolver was run on it.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::*;
use crate::links::{Fragment, LinkOrigin, Resolution};

#[derive(Deserialize)]
struct Expected {
    link: String,
    to: Option<String>,
    #[serde(default)]
    fragment: Option<String>,
}

#[derive(Deserialize)]
struct File {
    notes: BTreeMap<String, Vec<Expected>>,
}

fn expected() -> File {
    let path = fixture_root().join("../expected-links.json");
    serde_json::from_slice(&std::fs::read(path).expect("expected-links.json")).expect("parse")
}

fn fragment_name(fragment: Fragment) -> Option<&'static str> {
    match fragment {
        Fragment::None => None,
        Fragment::Heading => Some("heading"),
        Fragment::Block => Some("block"),
        Fragment::MissingHeading => Some("missingHeading"),
        Fragment::MissingBlock => Some("missingBlock"),
        Fragment::Ignored => Some("ignored"),
    }
}

/// What the table says for each note: `link => target [fragment]`, in the file's order.
fn actual(opened: &Opened) -> BTreeMap<String, Vec<String>> {
    let mut by_note: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in opened.run(opened.vault.resolve_all_links()).unwrap() {
        by_note
            .entry(row.from.as_str().to_owned())
            .or_default()
            .push(render(
                &row.raw,
                row.resolution.path().map(VaultPath::as_str),
                match &row.resolution {
                    Resolution::Resolved { fragment, .. } => fragment_name(*fragment),
                    _ => None,
                },
            ));
    }
    by_note
}

fn render(link: &str, to: Option<&str>, fragment: Option<&str>) -> String {
    format!(
        "{link} => {}{}",
        to.unwrap_or("(unresolved)"),
        fragment.map_or_else(String::new, |f| format!(" [{f}]"))
    )
}

#[test]
fn every_link_of_the_fixture_resolves_as_obsidian_does() {
    let expected = expected();
    let want: BTreeMap<String, Vec<String>> = expected
        .notes
        .iter()
        .map(|(note, links)| {
            let lines = links
                .iter()
                .map(|e| render(&e.link, e.to.as_deref(), e.fragment.as_deref()))
                .collect();
            (note.clone(), lines)
        })
        .collect();
    assert!(
        want.values().map(Vec::len).sum::<usize>() >= 100,
        "the fixture should hold 100 or more links"
    );
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        let got = actual(&opened);
        let mut problems = Vec::new();
        for note in want
            .keys()
            .chain(got.keys())
            .collect::<std::collections::BTreeSet<_>>()
        {
            let (w, g) = (want.get(note), got.get(note));
            if w != g {
                problems.push(format!(
                    "{note}\n  expected: {:#?}\n  got:      {:#?}",
                    w.cloned().unwrap_or_default(),
                    g.cloned().unwrap_or_default()
                ));
            }
        }
        assert!(problems.is_empty(), "{backend:?}:\n{}", problems.join("\n"));
    }
}

#[test]
fn the_table_tells_embeds_links_and_properties_apart() {
    let opened = open_with(Backend::Memory, &fixture_files());
    let rows = opened.run(opened.vault.resolve_all_links()).unwrap();
    let origin = |from: &str, raw: &str| {
        rows.iter()
            .find(|r| r.from.as_str() == from && r.raw == raw)
            .unwrap_or_else(|| panic!("no row {raw}"))
            .origin
    };
    assert_eq!(origin("Welcome.md", "![[pixel.png|40]]"), LinkOrigin::Embed);
    assert_eq!(origin("Welcome.md", "[[Tags Showcase]]"), LinkOrigin::Link);
    assert_eq!(
        origin("Books/Deep Work.md", "related: [[Inbox]]"),
        LinkOrigin::Property
    );
}

#[test]
fn resolve_link_by_file_id_agrees_with_the_table() {
    let opened = open_with(Backend::Sqlite, &fixture_files());
    let id = opened.id("Resolution/Index.md");
    let text = opened.run(opened.vault.read_text(id)).unwrap();
    let meta = crate::markdown::parse_note(&text);
    let link = |raw: &str| {
        meta.links
            .iter()
            .chain(&meta.embeds)
            .find(|l| &text[l.span.start..l.span.end] == raw)
            .unwrap_or_else(|| panic!("no link {raw}"))
    };
    let resolve = |raw: &str| {
        opened
            .run(opened.vault.resolve_link(id, link(raw)))
            .unwrap()
    };

    let twin = resolve("[[Twin#Second]]");
    assert_eq!(
        twin.path().map(VaultPath::as_str),
        Some("Resolution/Alpha/Twin.md")
    );
    let Resolution::Resolved {
        id: twin_id,
        fragment,
        ..
    } = twin
    else {
        panic!("unresolved")
    };
    assert_eq!(fragment, Fragment::Heading);
    assert_eq!(twin_id, opened.id("Resolution/Alpha/Twin.md"));
    assert_eq!(resolve("[[Resolver]]"), Resolution::Unresolved);
    assert_eq!(
        resolve("[[Twin#^nope]]").path().map(VaultPath::as_str),
        Some("Resolution/Alpha/Twin.md")
    );

    // The same link written in another note can mean another file.
    let sibling = opened.id("Resolution/Alpha/Sibling.md");
    let twin_link = meta.links.iter().find(|l| l.target.path == "Twin").unwrap();
    let there = opened
        .run(opened.vault.resolve_link(sibling, twin_link))
        .unwrap();
    assert_eq!(
        there.path().map(VaultPath::as_str),
        Some("Resolution/Alpha/Twin.md")
    );
    let deep = opened.id("Resolution/Beta/Deep/Twin.md");
    let from_deep = opened
        .run(opened.vault.resolve_link(deep, twin_link))
        .unwrap();
    // From the longer Twin's own folder the same name finds the note beside it.
    assert_eq!(
        from_deep.path().map(VaultPath::as_str),
        Some("Resolution/Beta/Deep/Twin.md")
    );
}

#[test]
fn a_renamed_file_changes_what_links_resolve_to() {
    let opened = open_with(Backend::Memory, &fixture_files());
    let id = opened.id("Resolution/Alpha/Twin.md");
    let index = opened.id("Resolution/Index.md");
    let target = crate::markdown::LinkTarget {
        path: "Twin".to_owned(),
        heading: None,
        block: None,
    };
    let before = opened
        .run(opened.vault.resolve_target(index, &target))
        .unwrap();
    assert_eq!(
        before.path().map(VaultPath::as_str),
        Some("Resolution/Alpha/Twin.md")
    );
    opened
        .run(opened.vault.rename(
            id,
            VaultPath::new("Resolution/Alpha/Gone.md").unwrap(),
            crate::api::RenameOptions::default(),
        ))
        .unwrap();
    // Now the other Twin is the only one.
    let after = opened
        .run(opened.vault.resolve_target(index, &target))
        .unwrap();
    assert_eq!(
        after.path().map(VaultPath::as_str),
        Some("Resolution/Beta/Deep/Twin.md")
    );
}

#[test]
fn links_through_a_closed_vault_fail_with_closed() {
    let opened = open_with(Backend::Memory, &fixture_files());
    let id = opened.id("Welcome.md");
    opened.run(opened.vault.close()).unwrap();
    let target = crate::markdown::LinkTarget {
        path: "Inbox".to_owned(),
        heading: None,
        block: None,
    };
    assert!(matches!(
        opened.run(opened.vault.resolve_target(id, &target)),
        Err(crate::Error::Closed)
    ));
    assert!(matches!(
        opened.run(opened.vault.resolve_all_links()),
        Err(crate::Error::Closed)
    ));
}

/// A link row of the index: note, span start and end (UTF-16), property key, file.
type LinkRow = (
    String,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
);

/// The index (P1-04a) resolves every link of the fixture the way the table does: its link
/// rows, body links in document order and then property links, point to the files
/// `expected-links.json` names. Fragments are not indexed, so they are not compared.
#[test]
fn the_index_resolves_the_fixture_as_obsidian_does() {
    let expected = expected();
    let want: BTreeMap<String, Vec<String>> = expected
        .notes
        .iter()
        .map(|(note, links)| {
            let lines = links
                .iter()
                .map(|e| {
                    // A property link is written `key: [[...]]`; the index keeps the key.
                    let link = if e.link.starts_with('[') || e.link.starts_with('!') {
                        e.link.clone()
                    } else {
                        format!("{}:", e.link.split(": ").next().unwrap_or_default())
                    };
                    render(&link, e.to.as_deref(), None)
                })
                .collect();
            (note.clone(), lines)
        })
        .collect();
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        let rows: Vec<LinkRow> = opened
            .run(opened.vault.query_index(|c| {
                c.prepare(
                    "SELECT s.path, link.start, link.end, link.prop, d.path FROM link
                     JOIN file s ON s.id = link.note LEFT JOIN file d ON d.id = link.dst
                     ORDER BY s.path, link.start IS NULL, link.start, link.rowid",
                )?
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })?
                .collect()
            }))
            .unwrap();
        let mut got: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut texts: BTreeMap<String, Vec<u16>> = BTreeMap::new();
        for (note, start, end, prop, to) in rows {
            let link = match (start, end, prop) {
                (Some(start), Some(end), _) => {
                    let text = texts.entry(note.clone()).or_insert_with(|| {
                        let id = opened.id(&note);
                        let text = opened.run(opened.vault.read_text(id)).unwrap();
                        text.encode_utf16().collect()
                    });
                    let (start, end) = (
                        usize::try_from(start).unwrap(),
                        usize::try_from(end).unwrap(),
                    );
                    String::from_utf16(&text[start..end]).unwrap()
                }
                (_, _, Some(prop)) => format!("{prop}:"),
                _ => panic!("a link row with neither a span nor a property in {note}"),
            };
            got.entry(note)
                .or_default()
                .push(render(&link, to.as_deref(), None));
        }
        let problems: Vec<String> = want
            .keys()
            .chain(got.keys())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .filter(|note| want.get(*note) != got.get(*note))
            .map(|note| {
                format!(
                    "{note}\n  expected: {:#?}\n  got:      {:#?}",
                    want.get(note).cloned().unwrap_or_default(),
                    got.get(note).cloned().unwrap_or_default()
                )
            })
            .collect();
        assert!(problems.is_empty(), "{backend:?}:\n{}", problems.join("\n"));
    }
}
