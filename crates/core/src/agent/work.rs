//! The tools for tasks, boards and queries (row P5-08, docs/design/agent-tools.md, "Tasks,
//! boards and queries"). Three read: `tasks_list`, `board_read` and `vault_query`. Two
//! propose: `task_set_status` and `board_move_card` build exact replacements from the
//! note's text, with the core's own parsers, and go through `propose_edit` underneath, as
//! `vault_tag` does. None changes a note.
//!
//! A proposing tool looks its key up before it reads the note, so a replay answers with the
//! first proposal although the note has changed since (the user accepted it).

use core::fmt::Write as _;

use serde::Deserialize;

use super::anchor::{Ranged, exact_edits};
use super::scope::{
    EditRequest, MAX_SUMMARY_CHARS, TextEdit, ToolCallKey, ToolError, ToolOutput, ToolScope,
};
use super::tools::{ArgsHash, EditArg, MAX_PATH_CHARS, ReplayClass, check_chars, describe};
use crate::api::{
    ErrorCode, FileId, KanbanOp, QueryOrder, QueryReply, QueryRequest, StatusType, TaskRow,
};
use crate::error::{Error, Target};
use crate::kanban::{Board, parse_board, rev_of};
use crate::markdown::{Priority, parse_tasks};

/// Most tasks one `tasks_list` call returns.
pub const MAX_TASKS: u32 = 100;
/// Most hits one `vault_query` call returns.
pub const MAX_QUERY_HITS: u32 = 50;
/// A query is at most this many characters.
pub const MAX_QUERY_TEXT_CHARS: usize = 1024;
/// A board listing shows at most this many lines.
pub const MAX_BOARD_LINES: usize = 300;
/// A card is shown to at most this many characters.
const MAX_CARD_CHARS: usize = 300;
/// A lane or card position is at most this.
pub const MAX_POSITION: u32 = 100_000;

fn check_summary(summary: Option<&String>) -> Result<(), ToolError> {
    if let Some(s) = summary {
        check_chars("summary", s, MAX_SUMMARY_CHARS)?;
    }
    Ok(())
}

/// The proposal a key made before, as the model sees it, when the key is known.
async fn replayed(
    scope: &ToolScope,
    key: &ToolCallKey,
    hash: [u8; 32],
) -> Result<Option<ToolOutput>, ToolError> {
    Ok(scope.replayed(key, hash).await?.as_ref().map(describe))
}

fn changed(code: ErrorCode) -> ToolError {
    ToolError::from_core(&Error::Conflict {
        code,
        target: Target::None,
    })
}

fn to_request(text: &str, edits: &[Ranged], summary: Option<String>) -> EditRequest {
    let built = exact_edits(text, edits);
    EditRequest {
        edits: built
            .edits
            .into_iter()
            .map(|e: EditArg| TextEdit {
                old: e.old,
                new: e.new,
            })
            .collect(),
        append: built.append,
        summary,
    }
}

// ---- tasks_list ----

/// Which tasks by status, as the Tasks panel's filter says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatusFilter {
    /// Every task.
    #[default]
    All,
    /// To do and in progress.
    Todo,
    /// Done.
    Done,
}

/// Which tasks by due date.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DueFilter {
    /// Any, with or without a due date.
    #[default]
    Any,
    /// Due before `due_date`.
    Before,
    /// Due after `due_date`.
    After,
    /// Due on `due_date`.
    On,
    /// With no due date.
    None,
}

/// The arguments of [`TasksList`], as [`TasksList::SCHEMA`] describes them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TasksListArgs {
    /// By status.
    #[serde(default)]
    pub status: StatusFilter,
    /// By due date.
    #[serde(default)]
    pub due: DueFilter,
    /// `YYYY-MM-DD`, for `before`, `after` and `on`.
    #[serde(default)]
    pub due_date: Option<String>,
    /// By priority.
    #[serde(default)]
    pub priority: Option<Priority>,
    /// By tag, with or without `#`; `a` also matches `a/b`.
    #[serde(default)]
    pub tag: Option<String>,
    /// A part of the note's path, any case.
    #[serde(default)]
    pub path: Option<String>,
    /// How many tasks at most.
    #[serde(default = "default_task_limit")]
    pub limit: u32,
}

fn default_task_limit() -> u32 {
    30
}

/// `YYYY-MM-DD` as the Tasks format writes dates.
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

impl TasksListArgs {
    /// Checks the bounds the schema states and which arguments go together.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<(), ToolError> {
        if !(1..=MAX_TASKS).contains(&self.limit) {
            return Err(ToolError::plain(&format!(
                "limit must be from 1 to {MAX_TASKS}"
            )));
        }
        if let Some(t) = &self.tag {
            check_chars("tag", t, 100)?;
        }
        if let Some(p) = &self.path {
            check_chars("path", p, MAX_PATH_CHARS)?;
        }
        let needs = matches!(
            self.due,
            DueFilter::Before | DueFilter::After | DueFilter::On
        );
        match (&self.due_date, needs) {
            (Some(d), true) if is_date(d) => {}
            (_, true) => {
                return Err(ToolError::plain(
                    "due before, after and on need due_date as YYYY-MM-DD",
                ));
            }
            (Some(_), false) => {
                return Err(ToolError::plain(
                    "due_date goes with due before, after or on",
                ));
            }
            (None, false) => {}
        }
        Ok(())
    }
}

/// Whether a row passes the filter: the same rules as the Tasks panel
/// (`apps/web/src/tasks/model.ts`). In progress counts as to do; cancelled passes `all` only.
fn passes(row: &TaskRow, a: &TasksListArgs) -> bool {
    let ok_status = match a.status {
        StatusFilter::All => true,
        StatusFilter::Done => row.status_type == StatusType::Done,
        StatusFilter::Todo => matches!(row.status_type, StatusType::Todo | StatusType::InProgress),
    };
    if !ok_status {
        return false;
    }
    let due = row.fields.due.as_deref();
    let want = a.due_date.as_deref().unwrap_or_default();
    let ok_due = match a.due {
        DueFilter::Any => true,
        DueFilter::None => due.is_none(),
        DueFilter::Before => due.is_some_and(|d| d < want),
        DueFilter::After => due.is_some_and(|d| d > want),
        DueFilter::On => due == Some(want),
    };
    if !ok_due {
        return false;
    }
    if a.priority.is_some_and(|p| row.fields.priority != p) {
        return false;
    }
    if let Some(tag) = &a.tag {
        let want = tag.trim().trim_start_matches('#').to_lowercase();
        if !want.is_empty()
            && !row.fields.tags.iter().any(|t| {
                let have = t.to_lowercase();
                have == want || have.starts_with(&format!("{want}/"))
            })
        {
            return false;
        }
    }
    if let Some(p) = &a.path {
        let p = p.trim().to_lowercase();
        if !p.is_empty() && !row.path.as_str().to_lowercase().contains(&p) {
            return false;
        }
    }
    true
}

/// `tasks_list`: the vault's tasks, filtered as the Tasks panel filters them.
pub struct TasksList;

impl TasksList {
    /// The name on the wire.
    pub const NAME: &'static str = "tasks_list";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "List the tasks of the vault, in path and document \
        order, filtered by status, due date, priority, tag and path. Each line gives the \
        note's path, the line number and the task as written; give the path, the line and the \
        text to task_set_status to change one. Notes under hidden folders are not read.";

    /// JSON Schema of [`TasksListArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "status": { "type": "string", "enum": ["all", "todo", "done"], "description": "todo is to do and in progress; done is done; all also has cancelled (default all)" },
    "due": { "type": "string", "enum": ["any", "before", "after", "on", "none"], "description": "By due date; before, after and on need due_date; none is tasks with no due date (default any)" },
    "due_date": { "type": "string", "minLength": 10, "maxLength": 10, "description": "YYYY-MM-DD, for due before, after and on" },
    "priority": { "type": "string", "enum": ["lowest", "low", "normal", "medium", "high", "highest"], "description": "Only tasks with this priority" },
    "tag": { "type": "string", "maxLength": 100, "description": "Only tasks with this tag, with or without #; a also matches a/b" },
    "path": { "type": "string", "maxLength": 1024, "description": "Only notes whose path holds this text, any case" },
    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "How many tasks at most (default 30)" }
  },
  "additionalProperties": false
}"#;

    /// Reads only: run again, it gives the vault's answer now.
    pub const REPLAY: ReplayClass = ReplayClass::Read;

    /// Safe to run again.
    pub const REPLAY_SAFE: bool = true;

    /// Runs the tool. The key is not used: a read has no effect to make once.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] for arguments out of bounds.
    pub async fn call(
        &self,
        scope: &ToolScope,
        _key: &ToolCallKey,
        args: TasksListArgs,
    ) -> Result<ToolOutput, ToolError> {
        args.validate()?;
        let rows: Vec<TaskRow> = scope
            .task_rows()
            .await?
            .into_iter()
            .filter(|r| passes(r, &args))
            .collect();
        if rows.is_empty() {
            return Ok(ToolOutput::plain("No tasks match.".to_owned()));
        }
        let shown = rows.len().min(args.limit as usize);
        let mut out = format!(
            "{} task{} match{}",
            rows.len(),
            if rows.len() == 1 { "" } else { "s" },
            if rows.len() == 1 { "es" } else { "" }
        );
        if shown < rows.len() {
            let _ = write!(out, ", the first {shown} are shown");
        }
        out.push_str(". Each line is path:line [status] the task's text.");
        let mut sources: Vec<FileId> = Vec::new();
        for r in rows.iter().take(shown) {
            let _ = write!(
                out,
                "\n{}:{} [{}] {}",
                r.path.as_str(),
                r.task.span.line,
                r.task.status,
                r.task.text
            );
            sources.push(r.id);
        }
        sources.dedup();
        Ok(ToolOutput::note_texts(sources, out))
    }
}

// ---- board_read ----

/// The arguments of [`BoardRead`], as [`BoardRead::SCHEMA`] describes them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardReadArgs {
    /// The board's path. `.md` may be left out.
    pub path: String,
}

impl BoardReadArgs {
    /// Checks the bounds the schema states.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<(), ToolError> {
        check_chars("path", &self.path, MAX_PATH_CHARS)?;
        if self.path.trim().is_empty() {
            return Err(ToolError::plain("path is needed to read a board"));
        }
        Ok(())
    }
}

/// `board_read`: the lanes and cards of a Kanban note.
pub struct BoardRead;

impl BoardRead {
    /// The name on the wire.
    pub const NAME: &'static str = "board_read";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Read a Kanban board note: its lanes and the cards \
        in each, numbered from 0, and a rev that names the text read. Give the numbers and \
        the rev to board_move_card to move a card.";

    /// JSON Schema of [`BoardReadArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "The board note's path, such as Projects/Board.md" }
  },
  "required": ["path"],
  "additionalProperties": false
}"#;

    /// Reads only: run again, it gives the vault's answer now.
    pub const REPLAY: ReplayClass = ReplayClass::Read;

    /// Safe to run again.
    pub const REPLAY_SAFE: bool = true;

    /// Runs the tool. The key is not used: a read has no effect to make once.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] the model can act on: a path out of reach or with no note, a note
    /// that is not a board.
    pub async fn call(
        &self,
        scope: &ToolScope,
        _key: &ToolCallKey,
        args: BoardReadArgs,
    ) -> Result<ToolOutput, ToolError> {
        args.validate()?;
        let file = scope.note_for_path(&args.path).await?;
        let (path, text) = scope.read_note(file).await?;
        let board = parse_board(&text).ok_or_else(|| changed(ErrorCode::NotABoard))?;
        let mut out = format!(
            "Board {}, rev {}, {} lane{}, {} archived card{}. Lanes and cards are numbered \
             from 0.",
            path.as_str(),
            rev_of(&text),
            board.lanes.len(),
            if board.lanes.len() == 1 { "" } else { "s" },
            board.archive.len(),
            if board.archive.len() == 1 { "" } else { "s" },
        );
        let mut lines = 0;
        'lanes: for (i, lane) in board.lanes.iter().enumerate() {
            let _ = write!(out, "\nLane {i}: {}", lane.title);
            if let Some(max) = lane.max_items {
                let _ = write!(out, " (limit {max})");
            }
            if lane.complete {
                out.push_str(" [complete: cards moved here are checked]");
            }
            if lane.cards.is_empty() {
                out.push_str(" - no cards");
            }
            for (j, card) in lane.cards.iter().enumerate() {
                if lines >= MAX_BOARD_LINES {
                    out.push_str("\n... the listing stops here");
                    break 'lanes;
                }
                lines += 1;
                let mark = match card.check {
                    Some(c) => format!("[{c}] "),
                    None => String::new(),
                };
                let flat = card.text.replace('\n', " / ");
                let shown: String = flat.chars().take(MAX_CARD_CHARS).collect();
                let cut = if flat.chars().count() > MAX_CARD_CHARS {
                    "..."
                } else {
                    ""
                };
                let _ = write!(out, "\n  {j}: {mark}{shown}{cut}");
            }
        }
        Ok(ToolOutput::note_text(file, out))
    }
}

// ---- vault_query ----

/// The arguments of [`VaultQuery`], as [`VaultQuery::SCHEMA`] describes them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultQueryArgs {
    /// The query, in Obsidian's search syntax.
    pub query: String,
    /// The order of the hits.
    #[serde(default)]
    pub order: QueryOrderArg,
    /// How many hits at most.
    #[serde(default = "default_query_limit")]
    pub limit: u32,
    /// Match case.
    #[serde(default)]
    pub match_case: bool,
}

/// The order a query's hits come in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueryOrderArg {
    /// Best match first.
    #[default]
    Best,
    /// By path.
    Path,
}

fn default_query_limit() -> u32 {
    20
}

impl VaultQueryArgs {
    /// Checks the bounds the schema states.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<(), ToolError> {
        if self.query.trim().is_empty() {
            return Err(ToolError::plain("the query is empty"));
        }
        check_chars("query", &self.query, MAX_QUERY_TEXT_CHARS)?;
        if !(1..=MAX_QUERY_HITS).contains(&self.limit) {
            return Err(ToolError::plain(&format!(
                "limit must be from 1 to {MAX_QUERY_HITS}"
            )));
        }
        Ok(())
    }
}

/// `vault_query`: runs a query of the search language and returns the matching notes.
pub struct VaultQuery;

impl VaultQuery {
    /// The name on the wire.
    pub const NAME: &'static str = "vault_query";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Run a query in Obsidian's search language: words, \
        \"phrases\", OR, ( ), -not, and the operators file:, path:, content:, tag:, line:, \
        section:, task:, task-todo:, task-done:, match-case: and ignore-case:. Returns the \
        matching notes' paths with the text around a match. A query that does not parse \
        is answered with what is wrong and where. Notes under hidden folders are not searched.";

    /// JSON Schema of [`VaultQueryArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "query": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "The query, such as tag:#project -path:Archive task-todo:call" },
    "order": { "type": "string", "enum": ["best", "path"], "description": "best match first, or by path (default best)" },
    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "How many notes at most (default 20)" },
    "match_case": { "type": "boolean", "description": "Match upper and lower case (default false)" }
  },
  "required": ["query"],
  "additionalProperties": false
}"#;

    /// Reads only: run again, it gives the vault's answer now.
    pub const REPLAY: ReplayClass = ReplayClass::Read;

    /// Safe to run again.
    pub const REPLAY_SAFE: bool = true;

    /// Runs the tool. The key is not used: a read has no effect to make once.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] for arguments out of bounds, or a query that does not parse (the
    /// message says what is wrong).
    pub async fn call(
        &self,
        scope: &ToolScope,
        _key: &ToolCallKey,
        args: VaultQueryArgs,
    ) -> Result<ToolOutput, ToolError> {
        args.validate()?;
        let reply = scope
            .query(QueryRequest {
                query: args.query.clone(),
                match_case: args.match_case,
                order: match args.order {
                    QueryOrderArg::Best => QueryOrder::Best,
                    QueryOrderArg::Path => QueryOrder::Path,
                },
                limit: args.limit,
            })
            .await?;
        match reply {
            QueryReply::Invalid { errors } => {
                let mut msg = String::from("the query does not run:");
                for e in errors.iter().take(5) {
                    let _ = write!(msg, " {}", e.message);
                }
                Err(ToolError::plain(&msg))
            }
            QueryReply::Hits { hits, truncated } => {
                if hits.is_empty() {
                    return Ok(ToolOutput::plain(format!(
                        "No notes match the query {}.",
                        args.query.trim()
                    )));
                }
                let mut out = format!(
                    "{} result{} for the query {}:",
                    hits.len(),
                    if hits.len() == 1 { "" } else { "s" },
                    args.query.trim()
                );
                for h in &hits {
                    let _ = write!(out, "\n{}: {}", h.path.as_str(), h.snippet.text);
                }
                if truncated {
                    out.push_str(
                        "\n... the query read more text than a query may, so there may be \
                         more notes; make the query narrower",
                    );
                }
                Ok(ToolOutput::note_texts(
                    hits.iter().map(|h| h.id).collect(),
                    out,
                ))
            }
        }
    }
}

// ---- task_set_status ----

/// The arguments of [`TaskSetStatus`], as [`TaskSetStatus::SCHEMA`] describes them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSetStatusArgs {
    /// The note. `.md` may be left out.
    pub path: String,
    /// The task's line, 1-based, as `tasks_list` gives it.
    pub line: u32,
    /// The text after the task's checkbox, as `tasks_list` gives it.
    pub text: String,
    /// The one character to put between the brackets: space is open, `x` done, `/` in
    /// progress, `-` cancelled.
    pub status: String,
    /// A short reason, shown to the user.
    #[serde(default)]
    pub summary: Option<String>,
}

impl TaskSetStatusArgs {
    /// Checks the bounds the schema states, and returns the status character.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<char, ToolError> {
        check_chars("path", &self.path, MAX_PATH_CHARS)?;
        check_chars("text", &self.text, 4096)?;
        check_summary(self.summary.as_ref())?;
        if self.path.trim().is_empty() {
            return Err(ToolError::plain("path is needed"));
        }
        if self.line == 0 || self.line > MAX_POSITION * 100 {
            return Err(ToolError::plain("line starts at 1"));
        }
        let mut chars = self.status.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None)
                if (c == ' ' || !c.is_whitespace())
                    && !c.is_control()
                    && !matches!(c, '[' | ']') =>
            {
                Ok(c)
            }
            _ => Err(ToolError::plain(
                "status is one character, such as a space (open), x (done), / (in progress) or \
                 - (cancelled), and not [ or ]",
            )),
        }
    }
}

/// The byte range of the status character of a task whose line starts at `start`.
fn status_range(text: &str, start: usize) -> Option<std::ops::Range<usize>> {
    let open = start + text.get(start..)?.find('[')?;
    let ch = text.get(open + 1..)?.chars().next()?;
    Some(open + 1..open + 1 + ch.len_utf8())
}

/// `task_set_status`: changes the status character of one task, as an edit for the user to
/// review.
pub struct TaskSetStatus;

impl TaskSetStatus {
    /// The name on the wire.
    pub const NAME: &'static str = "task_set_status";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Propose a new status for one task: the character \
        between its brackets. Name the task by the note's path, its line number and its text, \
        as tasks_list gives them. Only that character changes. The note is not changed: the \
        user reviews the edit and accepts or rejects it.";

    /// JSON Schema of [`TaskSetStatusArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "The note's path" },
    "line": { "type": "integer", "minimum": 1, "description": "The task's line number, 1-based, from tasks_list" },
    "text": { "type": "string", "maxLength": 4096, "description": "The text after the task's checkbox, exactly as tasks_list gives it" },
    "status": { "type": "string", "minLength": 1, "maxLength": 1, "description": "The new status character: space open, x done, / in progress, - cancelled" },
    "summary": { "type": "string", "maxLength": 500, "description": "A short reason for the user" }
  },
  "required": ["path", "line", "text", "status"],
  "additionalProperties": false
}"#;

    /// Safe to run again: a second call with the same key returns the first proposal.
    pub const REPLAY_SAFE: bool = true;

    /// What a second call with the same key does.
    pub const REPLAY: ReplayClass = ReplayClass::Keyed;

    /// Runs the tool.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] the model can act on: arguments out of bounds, a path out of reach
    /// or with no note, no task with that line and text now (`taskChanged`), a task that
    /// has that status already, too many proposals waiting.
    pub async fn call(
        &self,
        scope: &ToolScope,
        key: &ToolCallKey,
        args: TaskSetStatusArgs,
    ) -> Result<ToolOutput, ToolError> {
        let status = args.validate()?;
        let hash = ArgsHash::new(Self::NAME)
            .text(&args.path)
            .text(&args.line.to_string())
            .text(&args.text)
            .text(&args.status)
            .opt(args.summary.as_deref())
            .finish();
        if let Some(done) = replayed(scope, key, hash).await? {
            return Ok(done);
        }
        let file = scope.note_for_path(&args.path).await?;
        let (_, text) = scope.read_note(file).await?;
        let line = args.line as usize;
        let task = parse_tasks(&text)
            .into_iter()
            .find(|t| t.span.line == line && t.text == args.text)
            .ok_or_else(|| changed(ErrorCode::TaskChanged))?;
        let range =
            status_range(&text, task.span.start).ok_or_else(|| changed(ErrorCode::TaskChanged))?;
        if text[range.clone()] == *args.status {
            return Err(ToolError::from_core(&Error::Invalid {
                code: ErrorCode::EditNoChange,
                target: Target::None,
            }));
        }
        let edit = Ranged {
            start: range.start,
            end: range.end,
            text: status.to_string(),
        };
        let request = to_request(&text, &[edit], args.summary);
        let proposal = scope
            .propose_edit_for_call(key, hash, file, request)
            .await?;
        Ok(describe(&proposal))
    }
}

// ---- board_move_card ----

/// The arguments of [`BoardMoveCard`], as [`BoardMoveCard::SCHEMA`] describes them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardMoveCardArgs {
    /// The board's path. `.md` may be left out.
    pub path: String,
    /// The `rev` `board_read` gave; the move is refused when the board has changed since.
    pub rev: String,
    /// The lane the card is in.
    pub from_lane: u32,
    /// The card, in its lane.
    pub from_card: u32,
    /// The lane it goes to.
    pub to_lane: u32,
    /// Its place in that lane after the move.
    pub to_card: u32,
    /// A short reason, shown to the user.
    #[serde(default)]
    pub summary: Option<String>,
}

impl BoardMoveCardArgs {
    /// Checks the bounds the schema states.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<(), ToolError> {
        check_chars("path", &self.path, MAX_PATH_CHARS)?;
        check_chars("rev", &self.rev, 64)?;
        check_summary(self.summary.as_ref())?;
        if self.path.trim().is_empty() {
            return Err(ToolError::plain("path is needed"));
        }
        if self.rev.is_empty() {
            return Err(ToolError::plain(
                "rev is needed: the one board_read gave for this board",
            ));
        }
        for (name, n) in [
            ("from_lane", self.from_lane),
            ("from_card", self.from_card),
            ("to_lane", self.to_lane),
            ("to_card", self.to_card),
        ] {
            if n > MAX_POSITION {
                return Err(ToolError::plain(&format!(
                    "{name} must be from 0 to {MAX_POSITION}"
                )));
            }
        }
        Ok(())
    }
}

/// The board's text edits for a move as replacements at positions.
fn move_edits(board: &Board, args: &BoardMoveCardArgs) -> Result<Vec<Ranged>, ToolError> {
    let op = KanbanOp::MoveCard {
        from_lane: args.from_lane,
        from_card: args.from_card,
        to_lane: args.to_lane,
        to_card: args.to_card,
    };
    let mut edits: Vec<Ranged> = op
        .edits(board)
        .map_err(|e| ToolError::plain(&format!("{e}; read the board again with board_read")))?
        .into_iter()
        .map(|e| Ranged {
            start: e.start,
            end: e.end,
            text: e.text,
        })
        .collect();
    edits.sort_by_key(|e| (e.start, e.end));
    Ok(edits)
}

/// `board_move_card`: moves a card of a Kanban board between lanes or within one, as an
/// edit for the user to review.
pub struct BoardMoveCard;

impl BoardMoveCard {
    /// The name on the wire.
    pub const NAME: &'static str = "board_move_card";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Propose moving a card of a Kanban board to another \
        lane, or to another place in its lane. Name the card and the places by the numbers \
        board_read gave, and pass its rev. Moving a card into a lane marked complete checks \
        it. The note is not changed: the user reviews the edit and accepts or rejects it.";

    /// JSON Schema of [`BoardMoveCardArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "The board note's path" },
    "rev": { "type": "string", "minLength": 1, "maxLength": 64, "description": "The rev board_read gave; refused when the board has changed since" },
    "from_lane": { "type": "integer", "minimum": 0, "maximum": 100000, "description": "The lane the card is in, from 0" },
    "from_card": { "type": "integer", "minimum": 0, "maximum": 100000, "description": "The card in that lane, from 0" },
    "to_lane": { "type": "integer", "minimum": 0, "maximum": 100000, "description": "The lane it goes to" },
    "to_card": { "type": "integer", "minimum": 0, "maximum": 100000, "description": "Its place in that lane after the move; a number past the end puts it last" },
    "summary": { "type": "string", "maxLength": 500, "description": "A short reason for the user" }
  },
  "required": ["path", "rev", "from_lane", "from_card", "to_lane", "to_card"],
  "additionalProperties": false
}"#;

    /// Safe to run again: a second call with the same key returns the first proposal.
    pub const REPLAY_SAFE: bool = true;

    /// What a second call with the same key does.
    pub const REPLAY: ReplayClass = ReplayClass::Keyed;

    /// Runs the tool.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] the model can act on: arguments out of bounds, a path out of reach
    /// or with no note, a note that is not a board, a board changed since `rev`
    /// (`boardChanged`), a lane or card that does not exist, a card that is where it is
    /// asked to go, too many proposals waiting.
    pub async fn call(
        &self,
        scope: &ToolScope,
        key: &ToolCallKey,
        args: BoardMoveCardArgs,
    ) -> Result<ToolOutput, ToolError> {
        args.validate()?;
        let hash = ArgsHash::new(Self::NAME)
            .text(&args.path)
            .text(&args.rev)
            .text(&format!(
                "{} {} {} {}",
                args.from_lane, args.from_card, args.to_lane, args.to_card
            ))
            .opt(args.summary.as_deref())
            .finish();
        if let Some(done) = replayed(scope, key, hash).await? {
            return Ok(done);
        }
        let file = scope.note_for_path(&args.path).await?;
        let (_, text) = scope.read_note(file).await?;
        let board = parse_board(&text).ok_or_else(|| changed(ErrorCode::NotABoard))?;
        if rev_of(&text) != args.rev {
            return Err(changed(ErrorCode::BoardChanged));
        }
        let edits = move_edits(&board, &args)?;
        if edits.is_empty() {
            return Err(ToolError::from_core(&Error::Invalid {
                code: ErrorCode::EditNoChange,
                target: Target::None,
            }));
        }
        let request = to_request(&text, &edits, args.summary);
        let proposal = scope
            .propose_edit_for_call(key, hash, file, request)
            .await?;
        Ok(describe(&proposal))
    }
}
