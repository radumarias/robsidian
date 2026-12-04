//! Task rows and status edits through the vault (P5-03b).

use super::*;
use crate::api::{ErrorCode, ErrorKind, StatusType};
use crate::markdown::Priority;

const NOTE: &str = "# Plan\n\n- [ ] call Ana 📅 2026-12-10 ⏫ #work\n- [ ] call Ana 📅 2026-12-10 ⏫ #work\n- [x] done one ✅ 2026-12-01\n";

#[test]
fn rows_carry_the_fields_and_a_toggle_changes_one_character() {
    let env = env(910);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", NOTE);
    d.settle();
    let rows = d.run(d.vault.task_rows()).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].fields.due.as_deref(), Some("2026-12-10"));
    assert_eq!(rows[0].fields.priority, Priority::High);
    assert_eq!(rows[0].fields.tags, ["work"]);
    assert_eq!(rows[2].status_type, StatusType::Done);

    // Two identical lines: the line number tells them apart.
    let second = &rows[1];
    let after = d
        .run(d.vault.task_set_status(
            id,
            u32::try_from(second.task.span.line).unwrap(),
            second.task.text.clone(),
            'x',
        ))
        .unwrap();
    d.settle();
    let want = NOTE.replace(
        "#work\n- [ ] call Ana 📅 2026-12-10 ⏫ #work\n- [x]",
        "#work\n- [x] call Ana 📅 2026-12-10 ⏫ #work\n- [x]",
    );
    assert_eq!(d.text(id), want);
    assert_eq!(after.len(), 3);

    // A stale row is refused and changes nothing.
    let err = d
        .run(d.vault.task_set_status(id, 3, "not there".to_owned(), 'x'))
        .unwrap_err();
    assert_eq!(
        (err.kind(), err.code()),
        (ErrorKind::Conflict, ErrorCode::TaskChanged)
    );
}
