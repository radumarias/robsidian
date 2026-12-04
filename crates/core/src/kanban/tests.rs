use super::*;

const BOARD: &str =
    "---\n\nkanban-plugin: board\n\n---\n\n## A\n\n- [ ] one\n- [ ] two\n\n\n\n## B\n\n\n\n";

fn run(text: &str, edits: &[TextEdit]) -> String {
    apply_edits(text, edits)
}

#[test]
fn a_move_into_an_empty_lane() {
    let b = parse_board(BOARD).unwrap();
    let out = run(BOARD, &b.move_card(0, 0, 1, 0).unwrap());
    assert_eq!(
        out,
        "---\n\nkanban-plugin: board\n\n---\n\n## A\n\n- [ ] two\n\n\n\n## B\n\n- [ ] one\n\n\n"
    );
}

#[test]
fn errors_name_what_is_missing() {
    let b = parse_board(BOARD).unwrap();
    assert_eq!(b.move_card(5, 0, 0, 0), Err(KanbanError::NoLane(5)));
    assert_eq!(b.add_card(9, None, "x"), Err(KanbanError::NoLane(9)));
    assert_eq!(b.add_card(0, None, "  "), Err(KanbanError::EmptyText));
    assert_eq!(
        b.edit_card(0, 7, "x"),
        Err(KanbanError::NoCard { lane: 0, card: 7 })
    );
    assert_eq!(b.move_lane(0, 4), Err(KanbanError::NoLane(4)));
}

#[test]
fn a_plain_list_item_is_a_card_with_no_checkbox() {
    let text = "---\nkanban-plugin: board\n---\n\n## A\n\n- plain\n- [ ] boxed\n";
    let b = parse_board(text).unwrap();
    assert_eq!(b.lanes[0].cards[0].check, None);
    assert_eq!(b.lanes[0].cards[0].text, "plain");
    assert_eq!(
        b.set_checked(0, 0, true),
        Err(KanbanError::NoCheckbox { lane: 0, card: 0 })
    );
    let out = run(text, &b.move_card(0, 0, 0, 1).unwrap());
    assert_eq!(
        out,
        "---\nkanban-plugin: board\n---\n\n## A\n\n- [ ] boxed\n- plain\n"
    );
}

#[test]
fn a_file_without_a_final_line_break() {
    let text = "---\nkanban-plugin: board\n---\n\n## A\n\n- [ ] one\n- [ ] two";
    let b = parse_board(text).unwrap();
    assert_eq!(b.render(), text);
    // The last card goes first: the break before it goes, and a break is added after the
    // card that is now last.
    let out = run(text, &b.move_card(0, 1, 0, 0).unwrap());
    assert_eq!(
        out,
        "---\nkanban-plugin: board\n---\n\n## A\n\n- [ ] two\n- [ ] one"
    );
    // Adding at the end adds the missing break first.
    let out = run(text, &b.add_card(0, None, "three").unwrap());
    assert_eq!(out, format!("{text}\n- [ ] three\n"));
}

#[test]
fn crlf_files_keep_their_line_breaks() {
    let text = "---\r\nkanban-plugin: board\r\n---\r\n\r\n## A\r\n\r\n- [ ] one\r\n- [ ] two\r\n";
    let b = parse_board(text).unwrap();
    assert_eq!(b.lanes[0].cards.len(), 2);
    let out = run(text, &b.add_card(0, Some(1), "a\nb").unwrap());
    assert_eq!(
        out,
        "---\r\nkanban-plugin: board\r\n---\r\n\r\n## A\r\n\r\n- [ ] one\r\n- [ ] a\r\n    b\r\n- [ ] two\r\n"
    );
    let out = run(text, &b.move_card(0, 0, 0, 1).unwrap());
    assert_eq!(
        out,
        "---\r\nkanban-plugin: board\r\n---\r\n\r\n## A\r\n\r\n- [ ] two\r\n- [ ] one\r\n"
    );
}

#[test]
fn the_settings_block_sets_the_date_and_time_triggers() {
    let text = "---\n\nkanban-plugin: board\n\n---\n\n## A\n\n- [ ] x !{2026-01-02} !!{09:00} @{no}\n\n\n\n%% kanban:settings\n```\n{\"kanban-plugin\":\"board\",\"date-trigger\":\"!\",\"time-trigger\":\"!!\"}\n```\n%%";
    let b = parse_board(text).unwrap();
    let c = &b.lanes[0].cards[0];
    assert_eq!(
        (c.date.as_deref(), c.time.as_deref()),
        (Some("2026-01-02"), Some("09:00"))
    );
    assert_eq!(b.render(), text);
}

#[test]
fn a_heading_in_the_archive_is_not_a_lane_and_text_in_a_lane_stays() {
    let text = "---\nkanban-plugin: board\n---\n\n## A\n\nnote to self\n\n- [ ] one\n\n---\n\n## Archive\n\n- [x] gone\n";
    let b = parse_board(text).unwrap();
    assert_eq!(b.lanes.len(), 1);
    assert_eq!(b.archive.len(), 1);
    let out = run(text, &b.set_checked(0, 0, true).unwrap());
    assert_eq!(out, text.replace("- [ ] one", "- [x] one"));
}

#[test]
fn an_archive_label_without_a_break_is_a_lane() {
    let text = "---\nkanban-plugin: board\n---\n\n## Archive\n\n- [ ] one\n";
    let b = parse_board(text).unwrap();
    assert_eq!((b.lanes.len(), b.archive.len()), (1, 0));
}

#[test]
fn a_lane_title_that_looks_like_a_limit_but_is_not() {
    assert_eq!(lane_title("Todo (3)"), ("Todo".to_owned(), Some(3)));
    assert_eq!(lane_title("Todo (x)"), ("Todo (x)".to_owned(), None));
    assert_eq!(lane_title("(2)"), (String::new(), Some(2)));
    assert_eq!(lane_title("Todo ()"), ("Todo ()".to_owned(), None));
}

#[test]
fn editing_to_the_same_text_is_no_edit() {
    let b = parse_board(BOARD).unwrap();
    assert_eq!(b.edit_card(0, 0, "one").unwrap(), []);
}
