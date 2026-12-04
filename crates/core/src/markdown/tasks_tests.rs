//! Compatibility tests for the Tasks format. The expected values come from the plugin's
//! documented formats (docs/design/tasks-format.md).

use super::tasks::{OnCompletion, Priority, StatusType, parse_task_text, parse_tasks};

fn due(text: &str) -> Option<String> {
    parse_task_text(text).due
}

#[test]
fn every_date_signifier_has_its_emoji() {
    let f = parse_task_text(
        "t ➕ 2026-01-01 🛫 2026-01-02 ⏳ 2026-01-03 📅 2026-01-04 ✅ 2026-01-05 ❌ 2026-01-06",
    );
    assert_eq!(f.description, "t");
    assert_eq!(f.created.as_deref(), Some("2026-01-01"));
    assert_eq!(f.start.as_deref(), Some("2026-01-02"));
    assert_eq!(f.scheduled.as_deref(), Some("2026-01-03"));
    assert_eq!(f.due.as_deref(), Some("2026-01-04"));
    assert_eq!(f.done.as_deref(), Some("2026-01-05"));
    assert_eq!(f.cancelled.as_deref(), Some("2026-01-06"));
}

#[test]
fn the_plugin_accepts_alternate_emoji_for_due_and_scheduled() {
    assert_eq!(due("t 📆 2026-01-04").as_deref(), Some("2026-01-04"));
    assert_eq!(due("t 🗓 2026-01-04").as_deref(), Some("2026-01-04"));
    let f = parse_task_text("t ⌛ 2026-01-03");
    assert_eq!(f.scheduled.as_deref(), Some("2026-01-03"));
}

#[test]
fn a_variation_selector_and_missing_space_are_accepted() {
    assert_eq!(
        due("t 📅\u{fe0f} 2026-01-04").as_deref(),
        Some("2026-01-04")
    );
    assert_eq!(due("t 📅2026-01-04").as_deref(), Some("2026-01-04"));
    assert_eq!(parse_task_text("t ⏫\u{fe0f}").priority, Priority::High);
}

#[test]
fn dataview_fields_in_brackets_and_parentheses() {
    let f = parse_task_text(
        "t [created:: 2026-01-01] [start:: 2026-01-02] [scheduled:: 2026-01-03] \
         (due:: 2026-01-04) (completion:: 2026-01-05) [cancelled:: 2026-01-06]",
    );
    assert_eq!(f.description, "t");
    assert_eq!(f.created.as_deref(), Some("2026-01-01"));
    assert_eq!(f.start.as_deref(), Some("2026-01-02"));
    assert_eq!(f.scheduled.as_deref(), Some("2026-01-03"));
    assert_eq!(f.due.as_deref(), Some("2026-01-04"));
    assert_eq!(f.done.as_deref(), Some("2026-01-05"));
    assert_eq!(f.cancelled.as_deref(), Some("2026-01-06"));
    assert_eq!(due("t [due::2026-01-04]").as_deref(), Some("2026-01-04"));
}

#[test]
fn the_dataview_done_field_is_named_completion() {
    assert_eq!(parse_task_text("t [done:: 2026-01-05]").done, None);
    assert_eq!(
        parse_task_text("t [done:: 2026-01-05]").description,
        "t [done:: 2026-01-05]"
    );
}

#[test]
fn both_forms_can_share_a_line_in_any_order() {
    let f = parse_task_text("t [due:: 2026-01-04] ⏳ 2026-01-03 [priority:: low]");
    assert_eq!(f.description, "t");
    assert_eq!(f.due.as_deref(), Some("2026-01-04"));
    assert_eq!(f.scheduled.as_deref(), Some("2026-01-03"));
    assert_eq!(f.priority, Priority::Low);
}

#[test]
fn priority_emoji_and_names() {
    let p = |s: &str| parse_task_text(s).priority;
    assert_eq!(p("t 🔺"), Priority::Highest);
    assert_eq!(p("t ⏫"), Priority::High);
    assert_eq!(p("t 🔼"), Priority::Medium);
    assert_eq!(p("t"), Priority::Normal);
    assert_eq!(p("t 🔽"), Priority::Low);
    assert_eq!(p("t ⏬"), Priority::Lowest);
    assert_eq!(p("t [priority:: highest]"), Priority::Highest);
    assert_eq!(p("t [priority:: medium]"), Priority::Medium);
    assert_eq!(p("t [priority:: urgent]"), Priority::Normal);
    assert!(Priority::Highest > Priority::High && Priority::Low > Priority::Lowest);
}

#[test]
fn a_priority_emoji_inside_the_text_is_not_a_priority() {
    let f = parse_task_text("⏫ is the high emoji");
    assert_eq!(f.priority, Priority::Normal);
    assert_eq!(f.description, "⏫ is the high emoji");
}

#[test]
fn the_recurrence_rule_is_kept_as_written() {
    for rule in [
        "every day",
        "every 3 days",
        "every week on Tuesday, Friday",
        "every month on the last Friday",
        "every April and December on the 1st and 24th",
        "every 10 days when done",
        "Every Weekday",
        "not a rule at all!",
    ] {
        let f = parse_task_text(&format!("t 🔁 {rule} 📅 2026-01-04"));
        assert_eq!(f.recurrence.as_deref(), Some(rule));
        assert_eq!(f.description, "t");
        let f = parse_task_text(&format!("t [repeat:: {rule}]"));
        assert_eq!(f.recurrence.as_deref(), Some(rule));
    }
}

#[test]
fn a_rule_with_characters_outside_the_format_is_not_a_recurrence() {
    let f = parse_task_text("t 🔁 every day (really)");
    assert_eq!(f.recurrence, None);
    assert_eq!(f.description, "t 🔁 every day (really)");
}

#[test]
fn on_completion_id_and_depends_on() {
    let f = parse_task_text("t 🏁 delete 🆔 a-1 ⛔ b_2, c3 ,d4");
    assert_eq!(f.on_completion, Some(OnCompletion::Delete));
    assert_eq!(f.id.as_deref(), Some("a-1"));
    assert_eq!(f.depends_on, ["b_2", "c3", "d4"]);
    assert_eq!(f.description, "t");
    let f = parse_task_text("t [onCompletion:: keep] [id:: x] [dependsOn:: y,z]");
    assert_eq!(f.on_completion, Some(OnCompletion::Keep));
    assert_eq!(f.id.as_deref(), Some("x"));
    assert_eq!(f.depends_on, ["y", "z"]);
    let f = parse_task_text("t 🏁 later");
    assert_eq!(f.on_completion, None);
    assert_eq!(f.description, "t");
}

#[test]
fn trailing_hashtags_do_not_hide_signifiers_and_stay_in_the_description() {
    let f = parse_task_text("Call #a 📅 2026-01-04 #b #c/d");
    assert_eq!(f.description, "Call #a #b #c/d");
    assert_eq!(f.tags, ["a", "b", "c/d"]);
    assert_eq!(f.due.as_deref(), Some("2026-01-04"));
}

#[test]
fn only_a_date_that_exists_is_a_date() {
    assert_eq!(due("t 📅 2026-02-29"), None);
    assert_eq!(due("t 📅 2026-13-01"), None);
    assert_eq!(due("t 📅 2026-00-10"), None);
    assert_eq!(due("t 📅 2026-1-5"), None);
    assert_eq!(due("t 📅 2026/01/05"), None);
    assert_eq!(due("t 📅 2028-02-29").as_deref(), Some("2028-02-29"));
    assert_eq!(due("t 📅 2100-02-29"), None);
    assert_eq!(due("t 📅 2000-02-29").as_deref(), Some("2000-02-29"));
    assert_eq!(
        parse_task_text("t 📅 2026-02-30").description,
        "t 📅 2026-02-30"
    );
}

#[test]
fn signifiers_are_read_only_at_the_end_of_the_text() {
    let f = parse_task_text("t 📅 2026-01-04 and more");
    assert_eq!(f.due, None);
    assert_eq!(f.description, "t 📅 2026-01-04 and more");
}

#[test]
fn a_repeated_signifier_takes_the_one_nearest_the_description() {
    assert_eq!(
        due("t 📅 2026-01-01 📅 2026-01-02").as_deref(),
        Some("2026-01-01")
    );
}

#[test]
fn a_line_of_only_signifiers_has_an_empty_description() {
    let f = parse_task_text("📅 2026-01-04");
    assert_eq!(f.description, "");
    assert_eq!(f.due.as_deref(), Some("2026-01-04"));
}

#[test]
fn status_types_follow_the_default_statuses() {
    let tasks = parse_tasks("- [ ] a\n- [x] b\n- [X] c\n- [/] d\n- [-] e\n- [?] f\n");
    let types: Vec<_> = tasks.iter().map(|t| t.status_type).collect();
    assert_eq!(
        types,
        [
            StatusType::Todo,
            StatusType::Done,
            StatusType::Done,
            StatusType::InProgress,
            StatusType::Cancelled,
            StatusType::Todo
        ]
    );
}

#[test]
fn the_task_line_is_kept_untouched() {
    let src = "- [ ] Pay ⏫ 🔁 every week  📅 2026-01-04 #money [[Bank]]\n";
    let tasks = parse_tasks(src);
    assert_eq!(
        tasks[0].text,
        "Pay ⏫ 🔁 every week  📅 2026-01-04 #money [[Bank]]"
    );
    assert_eq!(
        &src[tasks[0].span.start..tasks[0].span.end],
        &src[..src.len() - 1]
    );
}

#[test]
fn subtasks_point_to_the_nearest_enclosing_task() {
    let src = "- [ ] a\n  - [ ] b\n    - [ ] c\n  - [ ] d\n- [ ] e\n  - [ ] f\n";
    let parents: Vec<_> = parse_tasks(src).iter().map(|t| t.parent).collect();
    assert_eq!(parents, [None, Some(0), Some(1), Some(0), None, Some(4)]);
}

#[test]
fn a_task_inside_a_plain_item_belongs_to_the_task_above_that_item() {
    let src = "- [ ] a\n  - plain\n    - [ ] b\n- plain top\n  - [ ] c\n";
    let tasks = parse_tasks(src);
    assert_eq!(tasks[1].parent, Some(0));
    assert_eq!(tasks[1].depth, 2);
    assert_eq!(tasks[2].parent, None);
}

#[test]
fn a_new_list_after_text_is_not_a_subtask() {
    let src = "- [ ] a\n\ntext\n\n- [ ] b\n";
    let parents: Vec<_> = parse_tasks(src).iter().map(|t| t.parent).collect();
    assert_eq!(parents, [None, None]);
}

#[test]
fn a_note_with_no_tasks_gives_an_empty_list() {
    assert_eq!(parse_tasks("").len(), 0);
    assert_eq!(parse_tasks("# Title\n\n- plain\n").len(), 0);
}

#[test]
fn the_result_serializes_with_flat_field_names() {
    let tasks = parse_tasks("- [ ] t ⏫ 📅 2026-01-04\n");
    let value = serde_json::to_value(&tasks[0]).expect("serialize");
    assert_eq!(value["due"], "2026-01-04");
    assert_eq!(value["priority"], "high");
    assert_eq!(value["statusType"], "todo");
    assert_eq!(value["parent"], serde_json::Value::Null);
}
