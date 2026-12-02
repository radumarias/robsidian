//! Link rewriting (row P1-08a): one test per syntax and form, on small path tables.
#![allow(clippy::unwrap_used, reason = "tests")]

use crate::api::VaultPath;
use crate::links::{NoteRewrite, Relinker};

fn p(s: &str) -> VaultPath {
    VaultPath::new(s).unwrap()
}

/// The rewrite of `text`, written in the note `from`, when `moves` move files of `paths`.
fn rewrite(
    paths: &[&str],
    moves: &[(&str, &str)],
    from: &str,
    text: &str,
) -> (String, NoteRewrite) {
    let paths: Vec<VaultPath> = paths.iter().map(|s| p(s)).collect();
    let relinker = Relinker::new(&paths, moves.iter().map(|(a, b)| (p(a), p(b))));
    let out = relinker.rewrite(&p(from), text);
    (out.apply(text), out)
}

fn rewritten(paths: &[&str], moves: &[(&str, &str)], from: &str, text: &str) -> String {
    let (text, out) = rewrite(paths, moves, from, text);
    assert_eq!(out.stranded, 0, "{text}");
    text
}

#[test]
fn a_renamed_note_keeps_heading_block_alias_and_embed() {
    let paths = ["Index.md", "Foo.md"];
    let moves = [("Foo.md", "Bar.md")];
    let text = "[[Foo]] [[Foo#Goals]] [[foo#^b1|see]] ![[Foo]] [[Foo.md|x]] [[ Foo ]]\n";
    assert_eq!(
        rewritten(&paths, &moves, "Index.md", text),
        "[[Bar]] [[Bar#Goals]] [[Bar#^b1|see]] ![[Bar]] [[Bar.md|x]] [[ Bar ]]\n"
    );
}

#[test]
fn only_the_changed_segment_is_replaced() {
    let paths = ["Index.md", "Foo.md"];
    let (_, out) = rewrite(
        &paths,
        &[("Foo.md", "Bar.md")],
        "Index.md",
        "See [[Foo]].\n",
    );
    assert_eq!(out.edits.len(), 1);
    assert_eq!((out.edits[0].start, out.edits[0].end), (6, 9));
    assert_eq!(out.edits[0].text, "Bar");
}

#[test]
fn a_bare_name_that_still_resolves_is_left_alone() {
    let paths = ["Index.md", "Work/Foo.md", "Work/Sub/Pic.png"];
    let moves = [
        ("Work/Foo.md", "Job/Foo.md"),
        ("Work/Sub/Pic.png", "Job/Sub/Pic.png"),
    ];
    let text = "[[Foo]] ![[Pic.png]] [x](Foo.md)\n";
    let (out_text, out) = rewrite(&paths, &moves, "Index.md", text);
    assert_eq!(out_text, text);
    assert_eq!(out, NoteRewrite::default());
}

#[test]
fn folder_paths_keep_their_length_and_the_users_case() {
    let paths = ["Index.md", "Work/Foo.md", "Work/Deep/Note.md"];
    let moves = [
        ("Work/Foo.md", "Job/Foo.md"),
        ("Work/Deep/Note.md", "Job/Deep/Note.md"),
    ];
    let text = "[[Work/Foo]] [[work/Deep/Note|n]] [[Deep/Note]]\n";
    assert_eq!(
        rewritten(&paths, &moves, "Index.md", text),
        "[[Job/Foo]] [[Job/Deep/Note|n]] [[Deep/Note]]\n"
    );
    // A file renamed inside a folder written in another case keeps that case.
    let paths = ["Index.md", "Work/Foo.md"];
    assert_eq!(
        rewritten(
            &paths,
            &[("Work/Foo.md", "Work/Bar.md")],
            "Index.md",
            "[[work/Foo]]\n"
        ),
        "[[work/Bar]]\n"
    );
    // Moved deeper: the same number of segments, from the end.
    assert_eq!(
        rewritten(
            &paths,
            &[("Work/Foo.md", "A/B/Foo.md")],
            "Index.md",
            "[[Work/Foo]]\n"
        ),
        "[[B/Foo]]\n"
    );
}

#[test]
fn an_ambiguous_name_gains_the_whole_path() {
    // `Twin` from the root names the root's Twin.md, so the renamed file gets its path.
    let paths = ["Index.md", "A/Foo.md", "Twin.md"];
    assert_eq!(
        rewritten(
            &paths,
            &[("A/Foo.md", "A/Twin.md")],
            "Index.md",
            "[[Foo|f]]\n"
        ),
        "[[A/Twin|f]]\n"
    );
}

#[test]
fn a_link_the_move_would_capture_is_kept_on_its_file() {
    // `[[Foo]]` named A/Foo.md; B/Foo.md moving to the root would take it over.
    let paths = ["Index.md", "A/Foo.md", "B/Foo.md"];
    assert_eq!(
        rewritten(
            &paths,
            &[("B/Foo.md", "Foo.md")],
            "Index.md",
            "[[Foo]] [x](Foo.md)\n"
        ),
        "[[A/Foo]] [x](A/Foo.md)\n"
    );
}

#[test]
fn a_path_taken_in_the_notes_own_folder_goes_from_the_root() {
    // From X/, `Foo` is the root's Foo.md and `A/Foo` is X/A/Foo.md.
    let paths = ["X/n.md", "A/Old.md", "Foo.md", "X/A/Foo.md"];
    assert_eq!(
        rewritten(&paths, &[("A/Old.md", "A/Foo.md")], "X/n.md", "[[Old]]\n"),
        "[[/A/Foo]]\n"
    );
}

#[test]
fn markdown_links_are_encoded_and_keep_their_form() {
    let paths = ["Index.md", "Work/My Note.md"];
    let moves = [("Work/My Note.md", "Work/New (draft) 100%.md")];
    let text = "[a](Work/My%20Note.md#Part) [b](<Work/My Note.md>) ![c](My%20Note.md \"t\")\n";
    assert_eq!(
        rewritten(&paths, &moves, "Index.md", text),
        "[a](Work/New%20%28draft%29%20100%25.md#Part) [b](<Work/New (draft) 100%25.md>) \
         ![c](New%20%28draft%29%20100%25.md \"t\")\n"
    );
}

#[test]
fn relative_links_follow_the_notes_own_move() {
    let paths = ["A/x.md", "B/Foo.md", "A/Near.md"];
    let moves = [("A/x.md", "A/C/x.md")];
    let text = "[[../B/Foo]] [y](./Near.md) [[Near]]\n";
    assert_eq!(
        rewritten(&paths, &moves, "A/x.md", text),
        "[[../../B/Foo]] [y](../Near.md) [[Near]]\n"
    );
    // Back to the root: no folder to climb, and `./` keeps it relative.
    let moves = [("A/x.md", "x.md")];
    assert_eq!(
        rewritten(&paths, &moves, "A/x.md", "[[../B/Foo]] [y](./Near.md)\n"),
        "[[./B/Foo]] [y](./A/Near.md)\n"
    );
}

#[test]
fn a_rooted_link_stays_rooted() {
    let paths = ["Index.md", "A/Foo.md"];
    assert_eq!(
        rewritten(
            &paths,
            &[("A/Foo.md", "B/C/Foo.md")],
            "Index.md",
            "[[/A/Foo]]\n"
        ),
        "[[/B/C/Foo]]\n"
    );
}

#[test]
fn property_links_are_rewritten_in_the_yaml() {
    let paths = ["Index.md", "Foo.md"];
    let text =
        "---\nrelated: \"[[Foo|f]]\"\nlist:\n  - '[[Foo#H]]'\nother: \"[[Nope]]\"\n---\n[[Foo]]\n";
    assert_eq!(
        rewritten(&paths, &[("Foo.md", "Bar.md")], "Index.md", text),
        "---\nrelated: \"[[Bar|f]]\"\nlist:\n  - '[[Bar#H]]'\nother: \"[[Nope]]\"\n---\n[[Bar]]\n"
    );
}

#[test]
fn unresolved_links_code_and_other_text_are_left_alone() {
    let paths = ["Index.md", "Foo.md"];
    let text =
        "Foo [[Gone]] `[[Foo]]`\n\n```\n[[Foo]]\n```\n%%[[Foo]]%% [ok](https://x.y/Foo.md)\n";
    let (out_text, out) = rewrite(&paths, &[("Foo.md", "Bar.md")], "Index.md", text);
    assert_eq!(out_text, text);
    assert_eq!(out, NoteRewrite::default());
}

#[test]
fn a_moved_notes_links_to_itself_need_nothing() {
    let paths = ["A/x.md"];
    let text = "[[#Top]] [[x#^b]] [s](#Top)\n";
    let (out_text, _) = rewrite(&paths, &[("A/x.md", "B/y.md")], "A/x.md", text);
    assert_eq!(out_text, "[[#Top]] [[y#^b]] [s](#Top)\n");
}

#[test]
fn a_case_only_rename_changes_nothing() {
    let paths = ["Index.md", "Foo.md"];
    let text = "[[Foo]] [x](Foo.md)\n";
    let (out_text, _) = rewrite(&paths, &[("Foo.md", "foo.md")], "Index.md", text);
    assert_eq!(out_text, text);
}

#[test]
fn a_name_a_wikilink_cannot_hold_strands_only_the_wikilink() {
    let paths = ["Index.md", "Foo.md"];
    let text = "[[Foo]] [x](Foo.md) [r][ref]\n\n[ref]: Foo.md\n";
    let (out_text, out) = rewrite(&paths, &[("Foo.md", "C# notes.md")], "Index.md", text);
    assert_eq!(
        out_text,
        "[[Foo]] [x](C%23%20notes.md) [r][ref]\n\n[ref]: Foo.md\n"
    );
    // The wikilink and the reference-style link.
    assert_eq!(out.stranded, 2);
}

#[test]
fn attachments_keep_their_extension() {
    let paths = ["Index.md", "img/pixel.png"];
    let moves = [("img/pixel.png", "img/dot.png")];
    assert_eq!(
        rewritten(
            &paths,
            &moves,
            "Index.md",
            "![[pixel.png|20]] ![a](img/pixel.png)\n"
        ),
        "![[dot.png|20]] ![a](img/dot.png)\n"
    );
}

#[test]
fn a_dot_in_the_name_is_not_taken_for_an_extension() {
    let paths = ["Index.md", "v1.2 notes.md"];
    assert_eq!(
        rewritten(
            &paths,
            &[("v1.2 notes.md", "v1.3 notes.md")],
            "Index.md",
            "[[v1.2 notes]]\n"
        ),
        "[[v1.3 notes]]\n"
    );
}
