//! An agent's proposed edit and its hunks: the diff format the review uses
//! (docs/design/agent-tools.md, "The diff format"). Offsets are UTF-16 code units in the
//! proposal's base text.

use serde::{Deserialize, Serialize};

use super::{FileId, ProposalId, Timestamp, VaultPath};

/// One exact replacement in a note's text: `old` must occur exactly once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TextEdit {
    /// The text to replace, as the note has it.
    pub old: String,
    /// The text that takes its place.
    pub new: String,
}

/// What an agent tool asks to change in one note. The agent's tools make it through the
/// tool boundary; the `proposeEdit` request carries the same shape for the app's own
/// tests and tools (docs/design/agent-tools.md, "Accept part, for P3-09").
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct EditRequest {
    /// Exact replacements, applied to the note's text as it is.
    pub edits: Vec<TextEdit>,
    /// Text added at the end, after a line break when the text does not end with one.
    pub append: Option<String>,
    /// The model's own words about the edit, shown to the user as untrusted text.
    pub summary: Option<String>,
}

/// An edit an agent tool proposed for one note. The note is not changed until the user
/// accepts it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ProposedEdit {
    /// The proposal.
    pub id: ProposalId,
    /// The note it edits.
    pub file_id: FileId,
    /// The note's path now, or the path it had when the edit was proposed.
    pub path: VaultPath,
    /// When it was proposed.
    pub created: Timestamp,
    /// The model's own words about the edit. Untrusted: shown as plain text.
    pub summary: Option<String>,
    /// Its hunks, in text order.
    pub hunks: Vec<EditHunk>,
    /// Every hunk accepted or rejected; for a create or a move, decided.
    pub closed: bool,
    /// What the proposal changes: the text of a note (`edit`, the `hunks`), or a new note
    /// or a move, which have no hunks.
    pub change: ProposedChange,
}

/// What a proposal changes. An `edit` is decided hunk by hunk (`ProposedEdit::hunks`); a
/// `create` and a `move` are decided whole, and have no hunks (docs/design/agent-tools.md,
/// "Create and move").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProposedChange {
    /// Changes the text of the note at `ProposedEdit::path`.
    Edit,
    /// Creates the note at `ProposedEdit::path` with this text. The note does not exist
    /// until the user accepts.
    Create {
        /// The new note's text.
        text: String,
        /// `open`, or `stale` when the path is taken now; `accepted` or `rejected` once
        /// decided.
        state: HunkState,
    },
    /// Moves a note. Links to it in other notes are rewritten, as the app's own move does.
    Move {
        /// Where the note was when the move was proposed. The move applies only while it
        /// is still there.
        from: VaultPath,
        /// Where it goes.
        to: VaultPath,
        /// `open`, or `stale` when the note is no longer at `from` or `to` is taken now;
        /// `accepted` or `rejected` once decided.
        state: HunkState,
    },
}

/// One part of a proposal: a range of the base text and the text that takes its place.
/// It never shares a line with another hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct EditHunk {
    /// 0-based, stable for the proposal's life.
    pub index: u32,
    /// 1-based line of `start` in the base text.
    pub line: u32,
    /// Start of the UTF-16 range of the base text the hunk replaces.
    pub start: u32,
    /// End of that range, exclusive.
    pub end: u32,
    /// The base text in `[start, end)`.
    pub removed: String,
    /// The text that takes its place.
    pub inserted: String,
    /// The base text from the start of `line` to `start`.
    pub lead: String,
    /// The base text from `end` to the end of its line, without the line break. When `end`
    /// is at a line's start, the whole of that line.
    pub trail: String,
    /// Where it stands.
    pub state: HunkState,
}

/// Where a hunk stands. `Stale` is worked out when the proposal is read: the note changed
/// where the hunk applies since it was proposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum HunkState {
    /// Waiting for the user.
    Open,
    /// Waiting, but the note changed where it applies: it cannot be accepted as it is.
    Stale,
    /// Accepted: its text is in the note.
    Accepted,
    /// Rejected.
    Rejected,
}
