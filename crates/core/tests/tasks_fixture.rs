//! The Tasks fixture (`tests/fixtures/tasks.md`) parses to the list in
//! `tests/fixtures/tasks.expected.json`. Both files were written by hand from the
//! documented Obsidian Tasks formats (docs/design/tasks-format.md), not generated.

use robsidian_core::markdown::{ParsedTask, parse_note, parse_tasks};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

fn read(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    fs::read_to_string(path).expect("read fixture")
}

/// A task as the expected list writes it: only what is not the default, with the parent as
/// the line it starts on.
fn compact(tasks: &[ParsedTask], task: &ParsedTask) -> Value {
    let full = serde_json::to_value(task).expect("serialize");
    let mut out = serde_json::Map::new();
    out.insert("line".into(), json!(task.span.line));
    out.insert("status".into(), json!(task.status.to_string()));
    for key in [
        "statusType",
        "description",
        "tags",
        "priority",
        "created",
        "start",
        "scheduled",
        "due",
        "done",
        "cancelled",
        "recurrence",
        "onCompletion",
        "id",
        "dependsOn",
        "depth",
    ] {
        let value = &full[key];
        let default = value.is_null()
            || value == &json!([])
            || value == &json!(0)
            || value == "normal"
            || (key == "statusType" && value == "todo");
        if !default {
            out.insert(key.into(), value.clone());
        }
    }
    if let Some(parent) = task.parent {
        out.insert("parentLine".into(), json!(tasks[parent].span.line));
    }
    Value::Object(out)
}

#[test]
fn the_tasks_fixture_parses_to_the_expected_list() {
    let source = read("tasks.md");
    let expected: Value = serde_json::from_str(&read("tasks.expected.json")).expect("expected");
    let tasks = parse_tasks(&source);
    let got: Vec<Value> = tasks.iter().map(|t| compact(&tasks, t)).collect();
    // Compare one task at a time so a failure names the line.
    let want = expected.as_array().expect("array");
    for (got, want) in got.iter().zip(want) {
        assert_eq!(got, want, "line {}", want["line"]);
    }
    assert_eq!(got.len(), want.len(), "number of tasks");
}

#[test]
fn the_fixture_lines_are_read_and_never_changed() {
    let source = read("tasks.md");
    let before = source.clone();
    let tasks = parse_tasks(&source);
    assert_eq!(source, before);
    let lines: Vec<&str> = source.lines().collect();
    for task in &tasks {
        let line = lines[task.span.line - 1];
        // The task keeps the line as written, signifiers included.
        assert!(line.ends_with(&task.text), "line {}", task.span.line);
        assert_eq!(
            &source[task.span.start..task.span.end],
            line.trim_start_matches(['>', ' ', '\t'])
        );
    }
    // The list is the one `parse_note` finds.
    let meta = parse_note(&source);
    assert_eq!(meta.tasks.len(), tasks.len());
    assert!(meta.tasks.iter().zip(&tasks).all(|(m, t)| m.text == t.text));
}
