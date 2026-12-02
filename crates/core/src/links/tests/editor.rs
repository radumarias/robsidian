//! The editor's link queries: `resolve_targets` and `suggest_links` (row P1-06c).

use super::*;
use crate::api::{Fragment, LinkSuggestion, Resolution, SuggestionKind};
use crate::markdown::LinkTarget;

const TWIN_A: &str = "---\naliases: [Alpha twin]\n---\n# Twin A\n";
const PLAN: &str = "---\naliases: [Roadmap, \"The Plan\"]\n---\n# Plan\n\nIntro text.\n\n## Goals\n\nGoal one. ^goal-1\n\n## Goals\n\nSecond.\n\n### Café 日本 [x]: notes\n\n- item with id ^item-1\n- other\n\n> quoted\n> text\n^quote-1\n\n## Next\n";

fn vault() -> Opened {
    let files = stamp(vec![
        ("Plan.md".into(), PLAN.as_bytes().to_vec()),
        ("Alpha/Twin.md".into(), TWIN_A.as_bytes().to_vec()),
        ("Beta/Deep/Twin.md".into(), b"# Twin B\n".to_vec()),
        ("Beta/Plan notes.md".into(), b"x".to_vec()),
        ("Home.md".into(), b"[[Plan]]\n".to_vec()),
        ("Media/pic.png".into(), vec![1, 2, 3]),
        (".obsidian/app.json".into(), b"{}".to_vec()),
        ("Zeta Note.md".into(), b"# Z\n".to_vec()),
    ]);
    open_with(Backend::Memory, &files)
}

fn target(path: &str, heading: Option<&str>, block: Option<&str>) -> LinkTarget {
    LinkTarget {
        path: path.to_owned(),
        heading: heading.map(str::to_owned),
        block: block.map(str::to_owned),
    }
}

fn suggest(o: &Opened, from: &str, query: &str) -> Vec<LinkSuggestion> {
    o.run(o.vault.suggest_links(o.id(from), query, 50)).unwrap()
}

fn inserts(list: &[LinkSuggestion]) -> Vec<String> {
    list.iter().map(|s| s.insert.clone()).collect()
}

#[test]
fn targets_resolve_in_a_batch_and_name_the_part_they_point_at() {
    let o = vault();
    let got = o
        .run(o.vault.resolve_targets(
            o.id("Home.md"),
            &[
                target("Plan", None, None),
                target("plan", Some("Intro"), None),
                target("Plan", Some("Next"), None),
                target("Plan", Some("Nope"), None),
                target("Plan", None, Some("goal-1")),
                target("Plan", None, Some("item-1")),
                target("Plan", None, Some("quote-1")),
                target("Nowhere", None, None),
                target("pic.png", None, None),
                target("Twin", None, None),
            ],
        ))
        .unwrap();
    let plan = o.id("Plan.md");
    let fragments: Vec<_> = got
        .iter()
        .map(|t| match &t.resolution {
            Resolution::Resolved { id, fragment, .. } => Some((*id == plan, *fragment)),
            _ => None,
        })
        .collect();
    assert_eq!(
        fragments,
        [
            Some((true, Fragment::None)),
            Some((true, Fragment::MissingHeading)),
            Some((true, Fragment::Heading)),
            Some((true, Fragment::MissingHeading)),
            Some((true, Fragment::Block)),
            Some((true, Fragment::Block)),
            Some((true, Fragment::Block)),
            None,
            Some((false, Fragment::None)),
            Some((false, Fragment::None)),
        ]
    );
    // "Intro" is not a heading (it is a paragraph), so there is no range for it either.
    assert!(got[0].range.is_none() && got[1].range.is_none() && got[3].range.is_none());
    let text = PLAN;
    let units: Vec<u16> = text.encode_utf16().collect();
    let slice = |i: usize| {
        let r = got[i].range.expect("range");
        String::from_utf16(&units[r.start..r.end]).unwrap()
    };
    assert_eq!(slice(2), "## Next");
    assert_eq!(slice(4), "Goal one.");
    assert_eq!(slice(5), "- item with id");
    assert_eq!(slice(6), "> quoted\n> text");
    assert_eq!(got[4].range.unwrap().line, 10);
    assert_eq!(got[7].range, None);
}

#[test]
fn a_heading_section_runs_to_the_next_heading_of_its_level_and_counts_utf16() {
    let o = vault();
    let text = "# Top\n\nA 日本 line.\n\n## Sub 😀\n\nunder sub\n\n### Deeper\n\ndeep\n\n## After\n\nlast\n";
    let note = o
        .run(o.vault.create_note(super::path("Sec.md"), text.to_owned()))
        .unwrap();
    o.settle();
    let got = o
        .run(o.vault.resolve_targets(
            note.id,
            &[
                target("", Some("Sub 😀"), None),
                target("", Some("Top"), None),
            ],
        ))
        .unwrap();
    let units: Vec<u16> = text.encode_utf16().collect();
    let cut = |i: usize| {
        let r = got[i].range.expect("range");
        String::from_utf16(&units[r.start..r.end]).unwrap()
    };
    assert_eq!(cut(0), "## Sub 😀\n\nunder sub\n\n### Deeper\n\ndeep");
    assert!(cut(1).starts_with("# Top") && cut(1).ends_with("last"));
}

#[test]
fn notes_and_aliases_are_offered_with_the_shortest_link_that_resolves() {
    let o = vault();
    let list = suggest(&o, "Home.md", "plan");
    // Exact name first, then names that start with it, then aliases.
    let shown: Vec<_> = list.iter().map(|s| (s.kind, s.label.as_str())).collect();
    assert_eq!(
        shown,
        [
            (SuggestionKind::Note, "Plan"),
            (SuggestionKind::Note, "Plan notes"),
            (SuggestionKind::Alias, "The Plan"),
        ]
    );
    assert_eq!(inserts(&list), ["Plan", "Plan notes", "Plan|The Plan"]);
}

#[test]
fn a_name_shared_by_two_files_gets_the_folders_it_needs() {
    let o = vault();
    let from_home = suggest(&o, "Home.md", "twin");
    let by_path: Vec<_> = from_home
        .iter()
        .map(|s| (s.path.as_str().to_owned(), s.insert.clone()))
        .collect();
    // From the root, `Twin` resolves to the shorter path, so the deeper one needs a folder.
    assert!(by_path.contains(&("Alpha/Twin.md".to_owned(), "Twin".to_owned())));
    assert!(by_path.contains(&("Beta/Deep/Twin.md".to_owned(), "Deep/Twin".to_owned())));
    // Written next to the second one, the name alone finds it.
    let deep = suggest(&o, "Beta/Deep/Twin.md", "twin");
    assert!(
        deep.iter()
            .any(|s| s.path.as_str() == "Beta/Deep/Twin.md" && s.insert == "Twin")
    );
    // Whatever is inserted resolves back to the file it was made for.
    let h = o.id("Home.md");
    for s in &from_home {
        let name = s.insert.split('|').next().unwrap();
        let r = o
            .run(o.vault.resolve_targets(h, &[target(name, None, None)]))
            .unwrap();
        assert_eq!(r[0].resolution.path(), Some(&s.path), "{}", s.insert);
    }
}

#[test]
fn other_files_keep_their_extension_and_hidden_files_are_never_offered() {
    let o = vault();
    let pic = suggest(&o, "Home.md", "pic");
    assert_eq!(inserts(&pic), ["pic.png"]);
    assert_eq!(pic[0].kind, SuggestionKind::Note);
    assert_eq!(suggest(&o, "Home.md", "obsidian").len(), 0);
    let all = suggest(&o, "Home.md", "");
    assert!(all.iter().all(|s| !s.path.is_hidden()));
    assert!(all.iter().any(|s| s.label == "Zeta Note"));
}

#[test]
fn letters_in_order_and_words_anywhere_in_the_path_match() {
    let o = vault();
    assert_eq!(inserts(&suggest(&o, "Home.md", "znt"))[0], "Zeta Note");
    assert_eq!(
        inserts(&suggest(&o, "Home.md", "deep twin"))[0],
        "Deep/Twin"
    );
    assert_eq!(suggest(&o, "Home.md", "qqq").len(), 0);
    // The limit is honoured and 0 gives nothing.
    let id = o.id("Home.md");
    assert_eq!(o.run(o.vault.suggest_links(id, "", 2)).unwrap().len(), 2);
    assert_eq!(o.run(o.vault.suggest_links(id, "", 0)).unwrap().len(), 0);
}

#[test]
fn a_pipe_means_the_alias_is_being_typed_and_nothing_is_offered() {
    let o = vault();
    assert_eq!(suggest(&o, "Home.md", "Plan|Ro").len(), 0);
}

#[test]
fn headings_follow_the_hash_and_repeat_names_come_with_their_parents() {
    let o = vault();
    let list = suggest(&o, "Home.md", "Plan#");
    let shown: Vec<_> = list.iter().map(|s| (s.label.as_str(), s.level)).collect();
    assert_eq!(
        shown,
        [
            ("Plan", Some(1)),
            ("Goals", Some(2)),
            ("Goals", Some(2)),
            ("Café 日本 x notes", Some(3)),
            ("Next", Some(2)),
        ]
    );
    assert_eq!(
        inserts(&list),
        [
            "Plan#Plan",
            "Plan#Plan#Goals",
            "Plan#Plan#Goals",
            "Plan#Café 日本 x notes",
            "Plan#Next"
        ]
    );
    assert!(list.iter().all(|s| s.kind == SuggestionKind::Heading));
    // Filtered, with the target as typed (folder and case kept).
    let typed = suggest(&o, "Home.md", "plan#nex");
    assert_eq!(inserts(&typed), ["plan#Next"]);
    // Every inserted heading resolves to an existing heading.
    let h = o.id("Home.md");
    for s in &list {
        let (name, heading) = s.insert.split_once('#').unwrap();
        let r = o
            .run(
                o.vault
                    .resolve_targets(h, &[target(name, Some(heading), None)]),
            )
            .unwrap();
        assert!(
            matches!(
                r[0].resolution,
                Resolution::Resolved {
                    fragment: Fragment::Heading,
                    ..
                }
            ),
            "{}",
            s.insert
        );
    }
}

#[test]
fn a_hash_with_no_name_is_this_note_and_a_caret_lists_the_block_ids() {
    let o = vault();
    let own = suggest(&o, "Plan.md", "#Go");
    assert_eq!(inserts(&own), ["#Plan#Goals", "#Plan#Goals"]);
    let blocks = suggest(&o, "Home.md", "Plan#^");
    let shown: Vec<_> = blocks
        .iter()
        .map(|s| (s.label.as_str(), s.detail.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(
        shown,
        [
            ("goal-1", "Goal one."),
            ("item-1", "- item with id"),
            ("quote-1", "> quoted > text"),
        ]
    );
    assert_eq!(inserts(&blocks)[0], "Plan#^goal-1");
    assert_eq!(
        inserts(&suggest(&o, "Home.md", "Plan#^qu")),
        ["Plan#^quote-1"]
    );
}

#[test]
fn a_target_that_is_missing_or_not_a_note_has_no_fragments() {
    let o = vault();
    assert_eq!(suggest(&o, "Home.md", "Nowhere#").len(), 0);
    assert_eq!(suggest(&o, "Home.md", "pic.png#").len(), 0);
}

#[test]
fn a_note_created_since_the_vault_opened_is_offered() {
    let o = vault();
    o.run(
        o.vault
            .create_note(super::path("Fresh idea.md"), "# Fresh\n".to_owned()),
    )
    .unwrap();
    o.settle();
    assert_eq!(inserts(&suggest(&o, "Home.md", "fresh")), ["Fresh idea"]);
}
