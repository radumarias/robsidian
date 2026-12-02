//! The resolver rules, one test per rule, on a small table of paths.
#![allow(clippy::unwrap_used, reason = "tests")]

use crate::api::VaultPath;
use crate::links::LinkIndex;

fn p(s: &str) -> VaultPath {
    VaultPath::new(s).unwrap()
}

fn index(paths: &[&str]) -> LinkIndex {
    let paths: Vec<VaultPath> = paths.iter().map(|s| p(s)).collect();
    LinkIndex::new(&paths)
}

fn resolve<'a>(index: &'a LinkIndex, from: &str, target: &str) -> Option<&'a str> {
    index.resolve(&p(from), target).map(VaultPath::as_str)
}

#[test]
fn name_matches_without_case_and_with_or_without_extension() {
    let i = index(&["Notes/Plan.md", "Plan.pdf"]);
    assert_eq!(resolve(&i, "a.md", "plan"), Some("Notes/Plan.md"));
    assert_eq!(resolve(&i, "a.md", "PLAN.MD"), Some("Notes/Plan.md"));
    assert_eq!(resolve(&i, "a.md", "Plan.pdf"), Some("Plan.pdf"));
    assert_eq!(resolve(&i, "a.md", "plan.PDF"), Some("Plan.pdf"));
}

#[test]
fn a_dot_in_the_name_is_not_an_extension() {
    let i = index(&["v1.2 notes.md", "Report.final.md"]);
    assert_eq!(resolve(&i, "a.md", "v1.2 notes"), Some("v1.2 notes.md"));
    assert_eq!(resolve(&i, "a.md", "Report.final"), Some("Report.final.md"));
}

#[test]
fn an_attachment_needs_its_extension() {
    let i = index(&["Attachments/pixel.png"]);
    assert_eq!(
        resolve(&i, "a.md", "pixel.png"),
        Some("Attachments/pixel.png")
    );
    assert_eq!(resolve(&i, "a.md", "pixel"), None);
}

#[test]
fn unicode_forms_match() {
    let nfd = "Cafe\u{301}.md";
    let i = index(&[nfd]);
    assert_eq!(resolve(&i, "a.md", "Caf\u{e9}"), Some(nfd));
    assert_eq!(resolve(&i, "a.md", "CAFE\u{301}"), Some(nfd));
}

#[test]
fn folders_match_the_end_of_the_path() {
    let i = index(&["Projects/Archive/Old.md", "Archive/Old.md"]);
    // The shorter path wins, whatever the source folder.
    assert_eq!(resolve(&i, "a.md", "Archive/Old"), Some("Archive/Old.md"));
    assert_eq!(
        resolve(&i, "a.md", "Projects/Archive/Old"),
        Some("Projects/Archive/Old.md")
    );
    assert_eq!(resolve(&i, "a.md", "chive/Old"), None);
    let j = index(&["Projects/Archive/Old.md"]);
    assert_eq!(
        resolve(&j, "a.md", "Archive/Old"),
        Some("Projects/Archive/Old.md")
    );
    assert_eq!(resolve(&j, "a.md", "Old"), Some("Projects/Archive/Old.md"));
}

#[test]
fn ambiguous_names_prefer_the_own_folder_then_the_root_then_the_shortest() {
    let i = index(&["x/y/Twin.md", "z/Twin.md", "z/w/q/Twin.md", "x/Other.md"]);
    // Neither is near: the fewest folders.
    assert_eq!(resolve(&i, "a.md", "Twin"), Some("z/Twin.md"));
    assert_eq!(resolve(&i, "x/Other.md", "Twin"), Some("z/Twin.md"));
    // Own folder first.
    assert_eq!(resolve(&i, "x/y/Here.md", "Twin"), Some("x/y/Twin.md"));
    let j = index(&["Twin.md", "x/Twin.md"]);
    // From the root path, then own folder.
    assert_eq!(resolve(&j, "a.md", "Twin"), Some("Twin.md"));
    assert_eq!(resolve(&j, "x/n.md", "Twin"), Some("x/Twin.md"));
    assert_eq!(resolve(&j, "x/n.md", "x/Twin"), Some("x/Twin.md"));
}

#[test]
fn equal_paths_are_broken_by_length_then_order() {
    let i = index(&["b/Sibling.md", "aa/Sibling.md"]);
    assert_eq!(resolve(&i, "a.md", "Sibling"), Some("b/Sibling.md"));
    let j = index(&["a/Sibling.md", "b/Sibling.md"]);
    assert_eq!(resolve(&j, "a.md", "Sibling"), Some("a/Sibling.md"));
}

#[test]
fn case_collisions_prefer_the_exact_spelling() {
    let i = index(&["Note.md", "note.md"]);
    assert_eq!(resolve(&i, "a.md", "note"), Some("note.md"));
    assert_eq!(resolve(&i, "a.md", "Note"), Some("Note.md"));
    // Neither spelling: the first by path.
    assert_eq!(resolve(&i, "a.md", "NOTE"), Some("Note.md"));
}

#[test]
fn relative_paths_climb_from_the_notes_folder() {
    let i = index(&[
        "Welcome.md",
        "R/Index.md",
        "R/A/Twin.md",
        "R/B/Twin.md",
        "R/B/D/Twin.md",
    ]);
    assert_eq!(resolve(&i, "R/A/S.md", "../Index"), Some("R/Index.md"));
    assert_eq!(
        resolve(&i, "R/A/S.md", "../../Welcome.md"),
        Some("Welcome.md")
    );
    assert_eq!(resolve(&i, "R/A/S.md", "./Twin"), Some("R/A/Twin.md"));
    assert_eq!(
        resolve(&i, "R/A/S.md", "../B/D/Twin.md"),
        Some("R/B/D/Twin.md")
    );
    // Exact only: no search for the end of a path.
    assert_eq!(resolve(&i, "R/A/S.md", "../D/Twin"), None);
    // Out of the vault.
    assert_eq!(resolve(&i, "R/A/S.md", "../../../Welcome"), None);
    assert_eq!(resolve(&i, "Top.md", "../Welcome"), None);
    assert_eq!(resolve(&i, "Top.md", "./Welcome"), Some("Welcome.md"));
}

#[test]
fn a_leading_slash_is_the_vault_root() {
    let i = index(&["Welcome.md", "R/Welcome.md"]);
    assert_eq!(resolve(&i, "R/n.md", "/Welcome"), Some("Welcome.md"));
    assert_eq!(resolve(&i, "n.md", "/R/Welcome"), Some("R/Welcome.md"));
    assert_eq!(resolve(&i, "n.md", "/Elsewhere/Welcome"), None);
}

#[test]
fn an_empty_path_is_the_note_itself() {
    let i = index(&["a.md"]);
    assert_eq!(resolve(&i, "a.md", ""), Some("a.md"));
    assert_eq!(resolve(&i, "a.md", "  "), Some("a.md"));
}

#[test]
fn hidden_files_and_folders_are_not_targets() {
    let i = index(&[".obsidian/app.json", ".trash/Gone.md", "A/.git/x.md"]);
    assert!(i.is_empty());
    assert_eq!(resolve(&i, "a.md", "Gone"), None);
}

#[test]
fn a_folder_is_not_a_target() {
    let i = index(&["Projects/Plan.md"]);
    assert_eq!(resolve(&i, "a.md", "Projects"), None);
}

#[test]
fn spaces_around_the_target_are_ignored() {
    let i = index(&["Welcome.md"]);
    assert_eq!(resolve(&i, "a.md", "  Welcome "), Some("Welcome.md"));
}
