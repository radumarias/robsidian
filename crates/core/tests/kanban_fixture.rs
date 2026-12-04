//! Kanban boards (row P5-04): the fixture boards in `fixtures/kanban/` read, round-trip
//! byte for byte, and change only the lines an operation names.

use robsidian_core::kanban::{Board, Card, apply_edits, parse_board};
use std::fs;
use std::path::Path;

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/kanban")
        .join(name);
    fs::read_to_string(path).expect("read fixture")
}

fn board(name: &str) -> (String, Board) {
    let text = fixture(name);
    let board = parse_board(&text).expect("a board");
    (text, board)
}

/// The text as a vector of lines, each with its line break.
fn lines(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(str::to_owned).collect()
}

fn line_index(text: &str, needle: &str) -> usize {
    lines(text)
        .iter()
        .position(|l| l.contains(needle))
        .expect("line in fixture")
}

#[test]
fn every_fixture_round_trips_byte_for_byte() {
    for name in ["project.md", "simple.md", "handwritten.md"] {
        let (text, board) = board(name);
        assert_eq!(board.render(), text, "{name}: render");
        assert_eq!(board.apply(&[]), text, "{name}: no edits");
        assert_eq!(board.source(), text);
    }
}

#[test]
fn the_project_board_is_read() {
    let (text, board) = board("project.md");
    assert_eq!(board.format, "board");
    let lanes: Vec<_> = board
        .lanes
        .iter()
        .map(|l| (l.title.as_str(), l.max_items, l.complete))
        .collect();
    assert_eq!(
        lanes,
        [
            ("Backlog", None, false),
            ("In progress", Some(2), false),
            ("Done", None, true)
        ]
    );
    let backlog = &board.lanes[0].cards;
    assert_eq!(backlog.len(), 3);
    assert_eq!(backlog[0].links, ["Sync protocol"]);
    assert_eq!(backlog[0].date.as_deref(), Some("2026-12-10"));
    assert_eq!(backlog[0].tags, ["design"]);
    assert_eq!(backlog[1].block_id.as_deref(), Some("research1"));
    assert_eq!(
        backlog[1].text,
        "Research CRDT libraries\nCompare `yrs` and `automerge`.\n\n- [ ] read the Yjs internals paper\n- [x] list the candidates"
    );
    assert_eq!(backlog[2].links, ["People/Ana Pop"]);
    assert_eq!(backlog[2].date.as_deref(), Some("2026-12-12"));
    assert_eq!(backlog[2].time.as_deref(), Some("14:30"));
    assert!(board.lanes[2].cards.iter().all(Card::checked));
    let archive: Vec<_> = board.archive.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(archive, ["Old idea: use a database", "Rename the project"]);
    assert_eq!(board.archive[1].block_id.as_deref(), Some("ren"));
    let settings = board.settings.as_ref().expect("settings");
    assert!(text[settings.span.clone()].starts_with("%% kanban:settings\n```\n{"));
    assert!(text[settings.span.clone()].ends_with("```\n%%\n"));
    assert_eq!(settings.date_trigger, "@");
    assert!(settings.json.as_deref().unwrap().contains("list-collapse"));
}

#[test]
fn the_handwritten_board_is_read() {
    let (_, board) = board("handwritten.md");
    assert_eq!(board.format, "basic");
    assert!(board.settings.is_none() && board.archive.is_empty());
    let lanes: Vec<_> = board
        .lanes
        .iter()
        .map(|l| (l.title.as_str(), l.cards.len(), l.complete))
        .collect();
    assert_eq!(lanes, [("Ideas", 2, false), ("Shipped", 1, true)]);
}

#[test]
fn a_note_that_is_not_a_board_is_none() {
    assert!(parse_board("# Notes\n\n- [ ] a\n").is_none());
    assert!(parse_board("---\ntitle: x\n---\n## A\n").is_none());
    assert!(parse_board("---\nkanban-plugin: other\n---\n").is_none());
}

#[test]
fn moving_a_card_between_lanes_changes_two_places_only() {
    let (text, board) = board("project.md");
    // "Review PR 98" (lane 1, card 1) goes to the top of Done: checked, and in the lane
    // that has the Complete line, directly under it.
    let edits = board.move_card(1, 1, 2, 0).unwrap();
    assert_eq!(edits.len(), 2);
    let mut expect = lines(&text);
    let from = line_index(&text, "Review PR 98");
    let to = line_index(&text, "Set up the repo");
    let moved = expect.remove(from).replace("- [ ]", "- [x]");
    expect.insert(to - 1, moved);
    assert_eq!(apply_edits(&text, &edits), expect.concat());
    // The result is still a board of the same shape.
    let after = parse_board(&apply_edits(&text, &edits)).unwrap();
    assert_eq!(after.lanes[1].cards.len(), 1);
    assert_eq!(after.lanes[2].cards[0].text, "Review PR 98 #review");
    assert!(after.lanes[2].cards[0].checked());
}

#[test]
fn moving_a_card_out_of_a_complete_lane_unchecks_it() {
    let (text, board) = board("project.md");
    let edits = board.move_card(2, 1, 0, 0).unwrap();
    let mut expect = lines(&text);
    let from = line_index(&text, "Pick a license");
    let to = line_index(&text, "Draft the [[Sync");
    let moved = expect.remove(from).replace("- [x]", "- [ ]");
    expect.insert(to, moved);
    assert_eq!(apply_edits(&text, &edits), expect.concat());
}

#[test]
fn moving_a_card_with_nested_content_moves_all_its_lines() {
    let (text, board) = board("project.md");
    let edits = board.move_card(0, 1, 1, 2).unwrap();
    let mut expect = lines(&text);
    let from = line_index(&text, "Research CRDT");
    let block: Vec<String> = expect.drain(from..from + 5).collect();
    // After the removal the In progress cards follow; the card goes after both.
    let end = expect
        .iter()
        .position(|l| l.contains("Review PR 98"))
        .unwrap()
        + 1;
    for (i, l) in block.into_iter().enumerate() {
        expect.insert(end + i, l);
    }
    assert_eq!(apply_edits(&text, &edits), expect.concat());
    let after = parse_board(&apply_edits(&text, &edits)).unwrap();
    assert_eq!(
        after.lanes[1].cards[2].block_id.as_deref(),
        Some("research1")
    );
}

#[test]
fn moving_a_card_within_a_lane() {
    let (text, board) = board("project.md");
    let edits = board.move_card(0, 2, 0, 0).unwrap();
    let mut expect = lines(&text);
    let from = line_index(&text, "Call with");
    let moved = expect.remove(from);
    expect.insert(line_index(&text, "Draft the [[Sync"), moved);
    assert_eq!(apply_edits(&text, &edits), expect.concat());
    // To the same place: nothing changes.
    assert_eq!(board.move_card(0, 1, 0, 1).unwrap(), []);
}

#[test]
fn a_card_added_to_an_empty_lane_goes_under_the_heading() {
    let (text, board) = board("simple.md");
    let edits = board.add_card(1, None, "Fix the bike").unwrap();
    let mut expect = lines(&text);
    let heading = line_index(&text, "## Doing");
    expect.insert(heading + 2, "- [ ] Fix the bike\n".to_owned());
    assert_eq!(apply_edits(&text, &edits), expect.concat());
}

#[test]
fn a_card_added_is_checked_in_a_complete_lane_and_can_go_first() {
    let (text, board) = board("simple.md");
    let edits = board
        .add_card(2, Some(0), "Water plants\nthe ferns too")
        .unwrap();
    let mut expect = lines(&text);
    let at = line_index(&text, "Pay rent");
    expect.insert(at, "- [x] Water plants\n    the ferns too\n".to_owned());
    assert_eq!(apply_edits(&text, &edits), expect.concat());
    let edits = board.add_card(0, None, "Last").unwrap();
    let mut expect = lines(&text);
    expect.insert(
        line_index(&text, "Email Sam") + 1,
        "- [ ] Last\n".to_owned(),
    );
    assert_eq!(apply_edits(&text, &edits), expect.concat());
}

#[test]
fn editing_a_card_keeps_its_checkbox_and_block_id() {
    let (text, board) = board("project.md");
    let edits = board
        .edit_card(0, 1, "Research CRDT libraries again\nnow with notes")
        .unwrap();
    let mut expect = lines(&text);
    let from = line_index(&text, "Research CRDT");
    expect.splice(
        from..from + 5,
        [
            "- [ ] Research CRDT libraries again ^research1\n".to_owned(),
            "    now with notes\n".to_owned(),
        ],
    );
    assert_eq!(apply_edits(&text, &edits), expect.concat());
}

#[test]
fn checking_a_card_changes_one_character() {
    let (text, board) = board("project.md");
    let edits = board.set_checked(1, 0, true).unwrap();
    assert_eq!(edits.len(), 1);
    assert_eq!(
        (edits[0].end - edits[0].start, edits[0].text.as_str()),
        (1, "x")
    );
    let expect = text.replace(
        "- [ ] Write the Kanban parser",
        "- [x] Write the Kanban parser",
    );
    assert_eq!(apply_edits(&text, &edits), expect);
    assert_eq!(board.set_checked(2, 0, true).unwrap(), []);
    let undone = board.set_checked(2, 0, false).unwrap();
    assert_eq!(
        apply_edits(&text, &undone),
        text.replace("- [x] Set up the repo", "- [ ] Set up the repo")
    );
}

#[test]
fn moving_a_lane_moves_its_blank_lines_with_it() {
    let (text, board) = board("project.md");
    let edits = board.move_lane(2, 0).unwrap();
    let mut expect = lines(&text);
    let done = line_index(&text, "## Done");
    let archive = line_index(&text, "***");
    let block: Vec<String> = expect.drain(done..archive).collect();
    let backlog = line_index(&text, "## Backlog");
    for (i, l) in block.into_iter().enumerate() {
        expect.insert(backlog + i, l);
    }
    assert_eq!(apply_edits(&text, &edits), expect.concat());
    // Settings, archive and frontmatter are untouched.
    let after = parse_board(&apply_edits(&text, &edits)).unwrap();
    assert_eq!(after.lanes[0].title, "Done");
    assert_eq!(after.archive.len(), 2);
    assert_eq!(after.settings.unwrap().json, board.settings.unwrap().json);
}

#[test]
fn moving_a_lane_to_the_end_keeps_it_before_the_archive() {
    let (text, board) = board("project.md");
    let edits = board.move_lane(0, 2).unwrap();
    let after = apply_edits(&text, &edits);
    let b = parse_board(&after).unwrap();
    let titles: Vec<_> = b.lanes.iter().map(|l| l.title.as_str()).collect();
    assert_eq!(titles, ["In progress", "Done", "Backlog"]);
    assert_eq!(b.archive.len(), 2);
    assert_eq!(b.lanes[2].cards.len(), 3);
    assert_eq!(b.render(), after);
    // Moving back restores the file.
    let back = b.move_lane(2, 0).unwrap();
    assert_eq!(b.apply(&back), text);
}

#[test]
fn the_handwritten_board_takes_edits_without_adding_blank_lines() {
    let (text, board) = board("handwritten.md");
    let edits = board.move_card(0, 0, 1, 1).unwrap();
    let mut expect = lines(&text);
    let moved = expect
        .remove(line_index(&text, "one"))
        .replace("- [ ]", "- [x]");
    expect.push(moved);
    assert_eq!(apply_edits(&text, &edits), expect.concat());
    let edits = board.add_card(0, None, "three").unwrap();
    let mut expect = lines(&text);
    expect.insert(line_index(&text, "two") + 1, "- [ ] three\n".to_owned());
    assert_eq!(apply_edits(&text, &edits), expect.concat());
}
