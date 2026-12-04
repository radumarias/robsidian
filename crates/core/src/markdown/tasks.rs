//! The Obsidian Tasks format: reads the dates, priority, recurrence and ids of a task line,
//! and the subtask tree of a note.
//!
//! This follows the Tasks plugin's own reading rules (see `docs/design/tasks-format.md`):
//!
//! - Signifiers are read from the end of the task text, in any order, and what is left is
//!   the description. Hashtags among them are kept in the description.
//! - Both written forms are read: emoji (`📅 2026-12-05`) and Dataview (`[due:: 2026-12-05]`
//!   or `(due:: 2026-12-05)`).
//! - A date must be a real calendar date, written `YYYY-MM-DD`. Anything else stays in the
//!   description.
//! - The recurrence rule is kept as text. It is not checked and not expanded.
//!
//! This code only reads. The task line is never changed, and [`ParsedTask::text`] holds it
//! as it was written.
//!
//! ```
//! use robsidian_core::markdown::{Priority, parse_tasks};
//!
//! let tasks = parse_tasks("- [ ] Pay rent ⏫ 🔁 every month 📅 2026-12-05\n  - [ ] Check amount\n");
//! assert_eq!(tasks[0].fields.description, "Pay rent");
//! assert_eq!(tasks[0].fields.priority, Priority::High);
//! assert_eq!(tasks[0].fields.recurrence.as_deref(), Some("every month"));
//! assert_eq!(tasks[0].fields.due.as_deref(), Some("2026-12-05"));
//! assert_eq!(tasks[1].parent, Some(0));
//! ```

use super::model::{Span, Task};
use super::source::{Mask, SourceMap};
use super::tags;
use serde::{Deserialize, Serialize};

/// The most passes over a line that the Tasks plugin makes. A pass reads each signifier once.
const MAX_PASSES: usize = 20;

/// What a task's status character means.
///
/// Follows the Tasks plugin's default statuses: a space is to do, `x` is done, `/` is in
/// progress and `-` is cancelled. A character it does not know counts as to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum StatusType {
    /// `[ ]`, and any character that is not known.
    Todo,
    /// `[/]`.
    InProgress,
    /// `[x]` or `[X]`.
    Done,
    /// `[-]`.
    Cancelled,
}

impl StatusType {
    /// The type of a status character.
    #[must_use]
    pub fn of(status: char) -> Self {
        match status {
            'x' | 'X' => Self::Done,
            '/' => Self::InProgress,
            '-' => Self::Cancelled,
            _ => Self::Todo,
        }
    }
}

/// A task's priority, from `Lowest` to `Highest`. A task with no priority is `Normal`.
///
/// The order follows the Tasks plugin: `Highest` first when sorting by urgency.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    /// `⏬` or `[priority:: lowest]`.
    Lowest,
    /// `🔽` or `[priority:: low]`.
    Low,
    /// No priority signifier.
    #[default]
    Normal,
    /// `🔼` or `[priority:: medium]`.
    Medium,
    /// `⏫` or `[priority:: high]`.
    High,
    /// `🔺` or `[priority:: highest]`.
    Highest,
}

/// What happens to a task when it is completed, from `🏁` or `[onCompletion:: ...]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum OnCompletion {
    /// `keep`: the task stays.
    Keep,
    /// `delete`: the task is removed.
    Delete,
}

/// What a task line says, apart from where it is in the note.
///
/// Dates are `YYYY-MM-DD` strings, so they sort in date order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TaskFields {
    /// The text left after the signifiers are taken out. Hashtags stay, after the text.
    pub description: String,
    /// The hashtags of the description, without `#`.
    pub tags: Vec<String>,
    /// The priority.
    pub priority: Priority,
    /// `➕` or `created::`.
    pub created: Option<String>,
    /// `🛫` or `start::`.
    pub start: Option<String>,
    /// `⏳` (or `⌛`) or `scheduled::`.
    pub scheduled: Option<String>,
    /// `📅` (or `📆`, `🗓`) or `due::`.
    pub due: Option<String>,
    /// `✅` or `completion::`.
    pub done: Option<String>,
    /// `❌` or `cancelled::`.
    pub cancelled: Option<String>,
    /// The rule after `🔁` or `repeat::`, as written, such as `every week when done`.
    pub recurrence: Option<String>,
    /// `🏁` or `onCompletion::`. `None` when absent or not `keep` or `delete`.
    pub on_completion: Option<OnCompletion>,
    /// `🆔` or `id::`.
    pub id: Option<String>,
    /// The ids after `⛔` or `dependsOn::`.
    pub depends_on: Vec<String>,
}

/// One task of a note, with its place in the subtask tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ParsedTask {
    /// The character between the brackets.
    pub status: char,
    /// What the status character means.
    pub status_type: StatusType,
    /// What the task line says.
    #[serde(flatten)]
    #[cfg_attr(feature = "ts", ts(flatten))]
    pub fields: TaskFields,
    /// The text after the checkbox, untouched. Equal to [`Task::text`].
    pub text: String,
    /// How many list items this one is nested inside, as in [`Task::depth`].
    pub depth: usize,
    /// The index, in the same list, of the nearest task this one is nested in. Items that
    /// are not tasks do not count. `None` for a task that is not a subtask.
    pub parent: Option<usize>,
    /// The first line of the item, as in [`Task::span`].
    pub span: Span,
}

/// Parses every task of a note, in source order, with its subtask parent.
///
/// A parent always comes before its subtasks, so `parent` is smaller than the index.
#[must_use]
pub fn parse_tasks(source: &str) -> Vec<ParsedTask> {
    let (meta, parents) = super::parse_inner(source);
    meta.tasks
        .iter()
        .zip(parents)
        .map(|(task, parent)| ParsedTask::new(task, parent))
        .collect()
}

impl ParsedTask {
    fn new(task: &Task, parent: Option<usize>) -> Self {
        Self {
            status: task.status,
            status_type: StatusType::of(task.status),
            fields: parse_task_text(&task.text),
            text: task.text.clone(),
            depth: task.depth,
            parent,
            span: task.span,
        }
    }
}

/// What kind of value a signifier holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Priority,
    Start,
    Scheduled,
    Due,
    Done,
    Cancelled,
    Created,
    Recurrence,
    OnCompletion,
    DependsOn,
    Id,
}

/// The order the Tasks plugin tries the signifiers in, within one pass.
const ORDER: [Kind; 11] = [
    Kind::Priority,
    Kind::Start,
    Kind::Scheduled,
    Kind::Due,
    Kind::Done,
    Kind::Cancelled,
    Kind::Created,
    Kind::Recurrence,
    Kind::OnCompletion,
    Kind::DependsOn,
    Kind::Id,
];

impl Kind {
    /// The emoji that start this signifier. A variation selector may follow any of them.
    fn emoji(self) -> &'static [char] {
        match self {
            Self::Priority => &['🔺', '⏫', '🔼', '🔽', '⏬'],
            Self::Start => &['🛫'],
            Self::Scheduled => &['⏳', '⌛'],
            Self::Due => &['📅', '📆', '🗓'],
            Self::Done => &['✅'],
            Self::Cancelled => &['❌'],
            Self::Created => &['➕'],
            Self::Recurrence => &['🔁'],
            Self::OnCompletion => &['🏁'],
            Self::DependsOn => &['⛔'],
            Self::Id => &['🆔'],
        }
    }

    /// The Dataview field name.
    fn key(self) -> &'static str {
        match self {
            Self::Priority => "priority",
            Self::Start => "start",
            Self::Scheduled => "scheduled",
            Self::Due => "due",
            Self::Done => "completion",
            Self::Cancelled => "cancelled",
            Self::Created => "created",
            Self::Recurrence => "repeat",
            Self::OnCompletion => "onCompletion",
            Self::DependsOn => "dependsOn",
            Self::Id => "id",
        }
    }
}

/// A value read for one signifier.
enum Value {
    Priority(Priority),
    Date(String),
    Text(String),
    List(Vec<String>),
}

const VARIATION_SELECTOR: char = '\u{fe0f}';

fn is_id(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `YYYY-MM-DD` and a real date.
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let part = s.get(r)?;
        if part.bytes().all(|c| c.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    let (Some(year), Some(month), Some(day)) = (num(0..4), num(5..7), num(8..10)) else {
        return false;
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}

/// Reads the value of a signifier from the text after its emoji or its `key::`.
/// `value` has no space at either end.
fn value_of(kind: Kind, value: &str) -> Option<Value> {
    match kind {
        Kind::Priority => match value {
            "lowest" => Some(Value::Priority(Priority::Lowest)),
            "low" => Some(Value::Priority(Priority::Low)),
            "medium" => Some(Value::Priority(Priority::Medium)),
            "high" => Some(Value::Priority(Priority::High)),
            "highest" => Some(Value::Priority(Priority::Highest)),
            _ => None,
        },
        Kind::Start
        | Kind::Scheduled
        | Kind::Due
        | Kind::Done
        | Kind::Cancelled
        | Kind::Created => is_date(value).then(|| Value::Date(value.to_string())),
        Kind::Recurrence => value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ',' | ' ' | '!'))
            .then(|| Value::Text(value.to_string())),
        Kind::OnCompletion => value
            .chars()
            .all(|c| c.is_ascii_alphabetic())
            .then(|| Value::Text(value.to_string())),
        Kind::Id => is_id(value).then(|| Value::Text(value.to_string())),
        Kind::DependsOn => {
            let ids: Vec<_> = value.split(',').map(str::trim).collect();
            ids.iter()
                .all(|i| is_id(i))
                .then(|| Value::List(ids.into_iter().map(str::to_string).collect()))
        }
    }
    .filter(|_| !value.is_empty())
}

/// Finds a signifier of `kind` at the very end of `rest`, which has no space at its end.
/// Returns where the match starts and what it holds.
fn match_kind(rest: &str, kind: Kind) -> Option<(usize, Value)> {
    dataview_match(rest, kind).or_else(|| emoji_match(rest, kind))
}

/// `[key:: value]` or `(key:: value)`.
fn dataview_match(rest: &str, kind: Kind) -> Option<(usize, Value)> {
    let open = match rest.chars().last()? {
        ']' => '[',
        ')' => '(',
        _ => return None,
    };
    let start = rest.rfind(open)?;
    let inner = &rest[start + 1..rest.len() - 1];
    let value = inner
        .strip_prefix(kind.key())?
        .strip_prefix("::")?
        .trim_start();
    // The value runs to the closing bracket: a space before it is not part of the format.
    if value.ends_with(char::is_whitespace) {
        return None;
    }
    value_of(kind, value).map(|v| (start, v))
}

/// An emoji, then optional space, then the value to the end of the text.
fn emoji_match(rest: &str, kind: Kind) -> Option<(usize, Value)> {
    kind.emoji()
        .iter()
        .filter_map(|&emoji| {
            let at = rest.rfind(emoji)?;
            let tail = &rest[at + emoji.len_utf8()..];
            let tail = tail.strip_prefix(VARIATION_SELECTOR).unwrap_or(tail);
            if kind == Kind::Priority {
                return tail
                    .is_empty()
                    .then(|| (at, Value::Priority(priority_of(emoji))));
            }
            value_of(kind, tail.trim_start()).map(|v| (at, v))
        })
        .max_by_key(|&(at, _)| at)
}

fn priority_of(emoji: char) -> Priority {
    match emoji {
        '🔺' => Priority::Highest,
        '⏫' => Priority::High,
        '🔼' => Priority::Medium,
        '🔽' => Priority::Low,
        _ => Priority::Lowest,
    }
}

/// Reads the signifiers at the end of the text of a task: everything after `- [ ] `.
///
/// A signifier that appears twice takes the value nearest the description, as in the
/// plugin, which reads from the end and overwrites. Text that is not a signifier, such as
/// a date that is not on the calendar, is left in the description.
#[must_use]
pub fn parse_task_text(text: &str) -> TaskFields {
    let mut fields = TaskFields::default();
    let mut rest = text.trim();
    // Trailing hashtags are set aside so the signifiers before them can be read, then put
    // back after the description.
    let mut trailing: Vec<&str> = Vec::new();
    for _ in 0..MAX_PASSES {
        let mut matched = false;
        for kind in ORDER {
            if let Some((start, value)) = match_kind(rest, kind) {
                rest = rest[..start].trim_end();
                matched = true;
                fields.set(kind, value);
            }
        }
        if let Some(at) = rest.rfind(' ') {
            let token = &rest[at + 1..];
            if token.len() > 1 && token.starts_with('#') {
                trailing.push(token);
                rest = rest[..at].trim_end();
                matched = true;
            }
        }
        if !matched {
            break;
        }
    }
    let mut description = rest.to_string();
    for tag in trailing.iter().rev() {
        if !description.is_empty() {
            description.push(' ');
        }
        description.push_str(tag);
    }
    fields.tags = hashtags(&description);
    fields.description = description;
    fields
}

/// The tags of the description, by the same rules as the tags of a note.
fn hashtags(description: &str) -> Vec<String> {
    let map = SourceMap::new(description, 0);
    let mask = Mask::new(description.len());
    tags::scan(&map, &mask)
        .into_iter()
        .map(|t| t.name)
        .collect()
}

impl TaskFields {
    fn set(&mut self, kind: Kind, value: Value) {
        match (kind, value) {
            (Kind::Priority, Value::Priority(p)) => self.priority = p,
            (Kind::Start, Value::Date(d)) => self.start = Some(d),
            (Kind::Scheduled, Value::Date(d)) => self.scheduled = Some(d),
            (Kind::Due, Value::Date(d)) => self.due = Some(d),
            (Kind::Done, Value::Date(d)) => self.done = Some(d),
            (Kind::Cancelled, Value::Date(d)) => self.cancelled = Some(d),
            (Kind::Created, Value::Date(d)) => self.created = Some(d),
            (Kind::Recurrence, Value::Text(t)) => self.recurrence = Some(t),
            (Kind::OnCompletion, Value::Text(t)) => {
                self.on_completion = match t.to_ascii_lowercase().as_str() {
                    "keep" => Some(OnCompletion::Keep),
                    "delete" => Some(OnCompletion::Delete),
                    _ => None,
                };
            }
            (Kind::Id, Value::Text(t)) => self.id = Some(t),
            (Kind::DependsOn, Value::List(l)) => self.depends_on = l,
            _ => {}
        }
    }
}
