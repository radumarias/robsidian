//! Kanban boards over the worker protocol (row P5-04b; the format is in
//! `docs/design/kanban-format.md`).

use serde::{Deserialize, Serialize};

use crate::kanban::{Board, Card, Lane};

/// One card of a lane, as the board view draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct KanbanCard {
    /// The card's text without the checkbox and the block id; continuation lines are joined
    /// by `\n`. Plain text: the view must not read it as HTML.
    pub text: String,
    /// Whether the card has a `[ ]` or `[x]` to check. A plain list item has none.
    pub has_checkbox: bool,
    /// Whether the card is checked.
    pub checked: bool,
    /// The date inside `@{...}`, as written.
    pub date: Option<String>,
    /// The time inside `@@{...}`, as written.
    pub time: Option<String>,
    /// The tags in the text, without `#`.
    pub tags: Vec<String>,
}

/// One lane of a board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct KanbanLane {
    /// The heading without its `(n)` limit.
    pub title: String,
    /// The card limit written as `(n)` in the heading.
    pub max_items: Option<u32>,
    /// The lane has the `**Complete**` line: cards moved here are checked.
    pub complete: bool,
    /// The cards, in file order.
    pub cards: Vec<KanbanCard>,
}

/// A note read as a Kanban board: the answer to `kanbanBoard` and `kanbanEdit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct KanbanBoard {
    /// Names the text this board was read from. `kanbanEdit` takes it back, and refuses
    /// when the note has changed since.
    pub rev: String,
    /// The lanes, in file order. Lane and card positions in a [`KanbanOp`] index into this.
    pub lanes: Vec<KanbanLane>,
    /// How many cards the archive section holds (shown by count, not edited).
    pub archived: u32,
}

/// One edit of a board. Positions index into the board the client holds (see
/// [`KanbanBoard::rev`]); `to` positions are the place after the move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum KanbanOp {
    /// Moves a card, within its lane or to another.
    MoveCard {
        /// The lane the card is in.
        from_lane: u32,
        /// The card.
        from_card: u32,
        /// The lane it goes to.
        to_lane: u32,
        /// Its place in that lane after the move.
        to_card: u32,
    },
    /// Adds a card before card `at`, or at the end.
    AddCard {
        /// The lane.
        lane: u32,
        /// The card it goes before; `null` for the end.
        at: Option<u32>,
        /// The text, which must not be empty.
        text: String,
    },
    /// Replaces a card's text. Its checkbox and block id stay.
    EditCard {
        /// The lane.
        lane: u32,
        /// The card.
        card: u32,
        /// The new text, which must not be empty.
        text: String,
    },
    /// Checks or unchecks a card.
    SetChecked {
        /// The lane.
        lane: u32,
        /// The card.
        card: u32,
        /// The new state.
        checked: bool,
    },
    /// Moves a lane, with its cards.
    MoveLane {
        /// The lane.
        from: u32,
        /// Its place after the move.
        to: u32,
    },
}

impl KanbanOp {
    /// The text edits this operation makes on `board`.
    ///
    /// # Errors
    ///
    /// When a lane or card does not exist, text is empty or a card has no checkbox.
    pub(crate) fn edits(
        &self,
        board: &Board,
    ) -> Result<Vec<crate::links::TextEdit>, crate::kanban::KanbanError> {
        let n = |v: u32| v as usize;
        match *self {
            Self::MoveCard {
                from_lane,
                from_card,
                to_lane,
                to_card,
            } => board.move_card(n(from_lane), n(from_card), n(to_lane), n(to_card)),
            Self::AddCard { lane, at, ref text } => board.add_card(n(lane), at.map(n), text),
            Self::EditCard {
                lane,
                card,
                ref text,
            } => board.edit_card(n(lane), n(card), text),
            Self::SetChecked {
                lane,
                card,
                checked,
            } => board.set_checked(n(lane), n(card), checked),
            Self::MoveLane { from, to } => board.move_lane(n(from), n(to)),
        }
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl From<&Card> for KanbanCard {
    fn from(c: &Card) -> Self {
        Self {
            text: c.text.clone(),
            has_checkbox: c.check.is_some(),
            checked: c.checked(),
            date: c.date.clone(),
            time: c.time.clone(),
            tags: c.tags.clone(),
        }
    }
}

impl From<&Lane> for KanbanLane {
    fn from(l: &Lane) -> Self {
        Self {
            title: l.title.clone(),
            max_items: l.max_items,
            complete: l.complete,
            cards: l.cards.iter().map(KanbanCard::from).collect(),
        }
    }
}

impl KanbanBoard {
    /// The board `board` was read from, named by `rev`.
    pub(crate) fn of(board: &Board, rev: String) -> Self {
        Self {
            rev,
            lanes: board.lanes.iter().map(KanbanLane::from).collect(),
            archived: count(board.archive.len()),
        }
    }
}
