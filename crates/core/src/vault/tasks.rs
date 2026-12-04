//! The task views' requests (row P5-03b; `docs/design/tasks-format.md`, "Task views").
//!
//! `task_rows` is the index's tasks with the fields of each line. `task_set_status` changes
//! the one character between a task's brackets, as a local edit on the note's Yjs document
//! made the way a Kanban edit is, so the note stays plain Markdown.

use std::sync::Arc;

use super::VaultInner;
use super::ops::resolve_for_doc;
use super::outside::not_editable;
use super::relink;
use super::{Vault, ops, persist::Source};
use crate::api::{ErrorCode, FileId, TaskRow};
use crate::error::{Error, Result, Target};
use crate::links::TextEdit;
use crate::markdown::{StatusType, parse_task_text, parse_tasks};
use crate::model::client::text_of;

fn row_of(r: crate::api::TaskRef) -> TaskRow {
    TaskRow {
        id: r.id,
        status_type: StatusType::of(r.task.status),
        fields: parse_task_text(&r.task.text),
        path: r.path,
        task: r.task,
    }
}

fn changed(id: FileId) -> Error {
    Error::Conflict {
        code: ErrorCode::TaskChanged,
        target: Target::File(id),
    }
}

/// The byte range of the status character of the task `parsed` in `text`.
fn status_range(text: &str, start: usize) -> Option<std::ops::Range<usize>> {
    let open = start + text.get(start..)?.find('[')?;
    let ch = text.get(open + 1..)?.chars().next()?;
    Some(open + 1..open + 1 + ch.len_utf8())
}

async fn set_status(
    cx: &Arc<VaultInner>,
    id: FileId,
    line: u32,
    expect: &str,
    status: char,
) -> Result<()> {
    let mut m = cx.lock_model().await;
    cx.check_writable(&m)?;
    let id = resolve_for_doc(&m, id);
    ops::readable(&m, id)?;
    if m.files.get(&id).is_some_and(|r| r.suspended) {
        return Err(not_editable(id));
    }
    let text = text_of(&m.note(id).await?.doc);
    let task = parse_tasks(&text)
        .into_iter()
        .find(|t| t.span.line == line as usize && t.text == expect)
        .ok_or_else(|| changed(id))?;
    let range = status_range(&text, task.span.start).ok_or_else(|| changed(id))?;
    if text[range.clone()] == *status.to_string() {
        return Ok(());
    }
    let edit = TextEdit {
        start: range.start,
        end: range.end,
        text: status.to_string(),
    };
    let made = relink::apply_edits(&mut m, id, &text, &[edit], Source::Local).await?;
    if let Some(commit) = made.commit {
        ops::commit_local(cx, &mut m, id, commit).await?;
    }
    Ok(())
}

impl Vault {
    /// Every task of the vault with its parsed fields, in path and document order.
    ///
    /// # Errors
    ///
    /// As [`Vault::tasks`].
    pub async fn task_rows(&self) -> Result<Vec<TaskRow>> {
        Ok(self.tasks(None).await?.into_iter().map(row_of).collect())
    }

    /// Sets the status character of the task on `line` whose text after the checkbox is
    /// `text`, as one local edit of the note. Returns the note's tasks after the edit
    /// (from the index, which may take a moment to catch up: the edit itself is in the
    /// note at once).
    ///
    /// # Errors
    ///
    /// [`Error::Conflict`] (`taskChanged`) when no such task is on that line;
    /// [`Error::Denied`] for a read-only vault or a note held as bytes; and the errors of
    /// [`Vault::read_text`].
    pub async fn task_set_status(
        &self,
        id: FileId,
        line: u32,
        text: String,
        status: char,
    ) -> Result<Vec<TaskRow>> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { set_status(&cx, id, line, &text, status).await })
            .await?;
        Ok(self
            .tasks(Some(id))
            .await?
            .into_iter()
            .map(row_of)
            .collect())
    }
}
