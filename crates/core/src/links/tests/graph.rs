//! The vault graph (row P5-06) against `fixtures/vaults/expected-links.json`: every edge of
//! the table is in the graph, and nothing else is.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::*;
use crate::api::{GraphNodeKind, GraphOptions, VaultGraph};
use crate::index::link_key;

#[derive(Deserialize)]
struct Row {
    link: String,
    to: Option<String>,
}

#[derive(Deserialize)]
struct Table {
    notes: BTreeMap<String, Vec<Row>>,
}

fn table() -> Table {
    let path = fixture_root().join("../expected-links.json");
    serde_json::from_slice(&std::fs::read(path).expect("expected-links.json")).expect("parse")
}

/// The target a link is written with, and whether the row is an embed or a property link:
/// the fixture writes a property link as `key: [[Target]]`.
fn written(raw: &str) -> (String, bool) {
    let (raw, property) = match raw.split_once(": ") {
        Some((_, rest)) if !raw.starts_with(['[', '!']) => (rest, true),
        _ => (raw, false),
    };
    let embed = !property && raw.starts_with('!');
    let raw = raw.trim_start_matches('!');
    let target = if let Some(inner) = raw.strip_prefix("[[") {
        inner.split(['|', ']']).next().unwrap_or_default()
    } else {
        // `[text](destination)`
        raw.rsplit_once("](")
            .map_or("", |(_, rest)| rest.trim_end_matches(')'))
    };
    let target = target
        .split('#')
        .next()
        .unwrap_or_default()
        .replace("%20", " ");
    (target, embed)
}

type Edges = BTreeMap<(String, String), (u32, u32)>;

/// The graph as `(from path, to)` with the counts, naming an unresolved node `?key`, and
/// the labels of those nodes.
fn edges_of(graph: &VaultGraph) -> (Edges, BTreeMap<String, String>) {
    let name = |i: u32| {
        let node = &graph.nodes[i as usize];
        node.path.as_ref().map_or_else(
            || format!("?{}", link_key(&node.label)),
            |p| p.as_str().to_owned(),
        )
    };
    let edges = graph
        .edges
        .iter()
        .map(|e| ((name(e.source), name(e.target)), (e.links, e.embeds)))
        .collect();
    let labels = graph
        .nodes
        .iter()
        .filter(|n| n.kind == GraphNodeKind::Unresolved)
        .map(|n| (format!("?{}", link_key(&n.label)), n.label.clone()))
        .collect();
    (edges, labels)
}

/// What the table says: its edges, and the label of each unresolved name (the smallest
/// spelling).
fn expected_edges(table: &Table) -> (Edges, BTreeMap<String, String>) {
    let mut edges = Edges::new();
    let mut labels: BTreeMap<String, String> = BTreeMap::new();
    for (note, rows) in &table.notes {
        for row in rows {
            let (target, embed) = written(&row.link);
            let to = match &row.to {
                Some(to) if to == note => continue,
                Some(to) => to.clone(),
                None => {
                    let key = format!("?{}", link_key(&target));
                    let label = labels.entry(key.clone()).or_insert_with(|| target.clone());
                    if target < *label {
                        label.clone_from(&target);
                    }
                    key
                }
            };
            let count = edges.entry((note.clone(), to)).or_default();
            if embed {
                count.1 += 1;
            } else {
                count.0 += 1;
            }
        }
    }
    (edges, labels)
}

fn everything() -> GraphOptions {
    GraphOptions {
        show_attachments: true,
        ..GraphOptions::default()
    }
}

#[test]
fn the_graph_of_the_fixture_vault_matches_its_link_table() {
    let table = table();
    let (want, want_labels) = expected_edges(&table);
    assert!(
        want.values().map(|c| c.0 + c.1).sum::<u32>() >= 100,
        "the fixture should hold 100 or more links outside the notes themselves"
    );
    assert!(want.keys().any(|(_, to)| to.starts_with('?')));
    assert!(want.values().any(|c| c.1 > 0), "an embed");
    for backend in BACKENDS {
        let opened = open_with(backend, &fixture_files());
        let graph = opened.run(opened.vault.graph(everything())).unwrap();
        let (got, got_labels) = edges_of(&graph);
        assert_eq!(got, want, "{backend:?}: edges");
        assert_eq!(got_labels, want_labels, "{backend:?}: unresolved nodes");

        // The nodes are the vault's files outside dot folders, then the unresolved names.
        let files: Vec<String> = file_paths(&opened.listing())
            .into_iter()
            .filter(|p| !p.starts_with('.'))
            .collect();
        let nodes: Vec<String> = graph
            .nodes
            .iter()
            .filter_map(|n| n.path.as_ref().map(|p| p.as_str().to_owned()))
            .collect();
        assert_eq!(nodes, files, "{backend:?}: files, in path order");
        let kinds: Vec<GraphNodeKind> = graph.nodes.iter().map(|n| n.kind).collect();
        let unresolved_at = kinds.partition_point(|k| *k != GraphNodeKind::Unresolved);
        assert_eq!(unresolved_at, files.len(), "unresolved nodes come last");
        assert!(
            kinds[unresolved_at..]
                .iter()
                .all(|k| *k == GraphNodeKind::Unresolved)
        );
        for node in &graph.nodes {
            assert_eq!(node.id.is_some(), node.kind != GraphNodeKind::Unresolved);
        }

        // Same vault, same options, same graph; edges are sorted.
        assert_eq!(opened.run(opened.vault.graph(everything())).unwrap(), graph);
        assert!(
            graph
                .edges
                .windows(2)
                .all(|w| { (w[0].source, w[0].target) < (w[1].source, w[1].target) })
        );
    }
}

#[test]
fn the_filters_cut_the_fixture_graph_as_expected() {
    let table = table();
    let (all, _) = expected_edges(&table);
    let opened = open_with(Backend::Memory, &fixture_files());
    let graph_with = |options: GraphOptions| {
        let graph = opened.run(opened.vault.graph(options)).unwrap();
        let (edges, _) = edges_of(&graph);
        (graph, edges)
    };
    let is_note = |p: &str| {
        std::path::Path::new(p)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
    };

    // Attachments hidden: no attachment node and no edge to one.
    let (graph, edges) = graph_with(GraphOptions::default());
    assert!(
        graph
            .nodes
            .iter()
            .all(|n| n.kind != GraphNodeKind::Attachment)
    );
    let want: Edges = all
        .iter()
        .filter(|((_, to), _)| to.starts_with('?') || is_note(to))
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    assert_eq!(edges, want);

    // Unresolved hidden: no node of that kind and no edge to one.
    let (graph, edges) = graph_with(GraphOptions {
        show_unresolved: false,
        ..everything()
    });
    assert!(
        graph
            .nodes
            .iter()
            .all(|n| n.kind != GraphNodeKind::Unresolved)
    );
    let want: Edges = all
        .iter()
        .filter(|((_, to), _)| !to.starts_with('?'))
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    assert_eq!(edges, want);

    // Orphans hidden: exactly the nodes without an edge go, the edges stay.
    let (with, with_edges) = graph_with(everything());
    let linked: BTreeSet<u32> = with
        .edges
        .iter()
        .flat_map(|e| [e.source, e.target])
        .collect();
    let orphans: Vec<&str> = with
        .nodes
        .iter()
        .enumerate()
        .filter(|(i, _)| !linked.contains(&u32::try_from(*i).unwrap()))
        .map(|(_, n)| n.path.as_ref().expect("a file").as_str())
        .collect();
    assert!(!orphans.is_empty(), "the fixture has orphans");
    let (without, without_edges) = graph_with(GraphOptions {
        show_orphans: false,
        ..everything()
    });
    assert_eq!(without_edges, with_edges);
    assert_eq!(without.nodes.len(), with.nodes.len() - orphans.len());
    for orphan in &orphans {
        assert!(
            without
                .nodes
                .iter()
                .all(|n| n.path.as_ref().map(crate::api::VaultPath::as_str) != Some(*orphan)),
            "{orphan} is an orphan"
        );
    }
}

/// Puts `(path, text)` files in a vault.
fn small(files: &[(&str, &str)]) -> Opened {
    let files = files
        .iter()
        .map(|(p, t)| ((*p).to_owned(), t.as_bytes().to_vec()))
        .collect();
    open_with(Backend::Memory, &stamp(files))
}

fn names(graph: &VaultGraph) -> Vec<String> {
    graph.nodes.iter().map(|n| n.label.clone()).collect()
}

#[test]
fn counts_embeds_orphans_unresolved_and_tags_in_a_small_vault() {
    let opened = small(&[
        (
            "a.md",
            "---\ntags: [keep]\n---\nSee [[b]] and [[b|again]], ![[b]], [[Ghost]], [[ghost]], \
             ![[pic.png]], [[a]].\n",
        ),
        ("b.md", "#keep/inner links back to [[a]] and [[c]]\n"),
        ("c.md", "Only a note, with [[Ghost]]\n"),
        ("lonely.md", "Nobody links here.\n"),
        ("pic.png", "not really a picture"),
    ]);
    let graph = |options| opened.run(opened.vault.graph(options)).unwrap();

    // Defaults: attachments hidden. Nodes in path order, then the unresolved name; the
    // spellings of Ghost are one node labelled with the smaller, and the note's link to
    // itself is no edge.
    let g = graph(GraphOptions::default());
    assert_eq!(names(&g), ["a", "b", "c", "lonely", "Ghost"]);
    let edge = |g: &VaultGraph| -> Vec<(u32, u32, u32, u32)> {
        g.edges
            .iter()
            .map(|e| (e.source, e.target, e.links, e.embeds))
            .collect()
    };
    assert_eq!(
        edge(&g),
        [
            (0, 1, 2, 1),
            (0, 4, 2, 0),
            (1, 0, 1, 0),
            (1, 2, 1, 0),
            (2, 4, 1, 0)
        ]
    );

    // With attachments: the picture is a node and an embed edge from `a`.
    let g = graph(GraphOptions {
        show_attachments: true,
        ..GraphOptions::default()
    });
    assert_eq!(names(&g), ["a", "b", "c", "lonely", "pic.png", "Ghost"]);
    assert_eq!(g.nodes[4].kind, GraphNodeKind::Attachment);
    assert!(edge(&g).contains(&(0, 4, 0, 1)));

    // Orphans hidden: `lonely` goes.
    let g = graph(GraphOptions {
        show_orphans: false,
        ..GraphOptions::default()
    });
    assert_eq!(names(&g), ["a", "b", "c", "Ghost"]);

    // Unresolved hidden: Ghost and its edges go; `c` keeps its link from `b`.
    let g = graph(GraphOptions {
        show_unresolved: false,
        ..GraphOptions::default()
    });
    assert_eq!(names(&g), ["a", "b", "c", "lonely"]);
    assert_eq!(edge(&g), [(0, 1, 2, 1), (1, 0, 1, 0), (1, 2, 1, 0)]);

    // A note that links only to an attachment or an unresolved name is an orphan once
    // those are hidden.
    let g = graph(GraphOptions {
        show_orphans: false,
        show_unresolved: false,
        ..GraphOptions::default()
    });
    assert_eq!(names(&g), ["a", "b", "c"]);

    // Tag filter: notes with `keep` or a tag under it (`a` by property, `b` nested), and
    // what they link to; `c` and `lonely` are left out, so is every edge to them.
    let g = graph(GraphOptions {
        tag: Some("#KEEP".to_owned()),
        ..GraphOptions::default()
    });
    assert_eq!(names(&g), ["a", "b", "Ghost"]);
    assert_eq!(edge(&g), [(0, 1, 2, 1), (0, 2, 2, 0), (1, 0, 1, 0)]);
    let g = graph(GraphOptions {
        tag: Some("keep/inner".to_owned()),
        ..GraphOptions::default()
    });
    assert_eq!(names(&g), ["b"]);
    assert_eq!(g.edges.len(), 0);
    let g = graph(GraphOptions {
        tag: Some("nothing".to_owned()),
        ..GraphOptions::default()
    });
    assert_eq!(g, VaultGraph::default());
}

#[test]
fn property_links_count_as_links_and_an_empty_vault_has_an_empty_graph() {
    let opened = small(&[
        ("a.md", "---\nrelated: \"[[b]]\"\n---\n[[b]]\n"),
        ("b.md", ""),
    ]);
    let g = opened
        .run(opened.vault.graph(GraphOptions::default()))
        .unwrap();
    assert_eq!(g.edges.len(), 1);
    assert_eq!((g.edges[0].links, g.edges[0].embeds), (2, 0));

    let empty = small(&[]);
    assert_eq!(
        empty
            .run(empty.vault.graph(GraphOptions::default()))
            .unwrap(),
        VaultGraph::default()
    );
}
