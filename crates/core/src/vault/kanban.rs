//! Kanban boards of notes (row P5-04b; `docs/design/kanban-format.md`).
//!
//! A board is read from the note's text, and an operation on it becomes text edits that are
//! made on the note's Yjs document in one transaction with origin `local`, the way link
//! rewriting makes its edits (`relink::apply_edits`). The commit is stored like an editor's
//! update: sessions open on the note receive it, and the index, the file and sync follow.

use std::sync::Arc;

use super::VaultInner;
use super::ops::{self, resolve_for_doc};
use super::outside::not_editable;
use super::persist::Source;
use super::relink;
use super::{Vault, model::Model};
use crate::api::{ErrorCode, FileId, KanbanBoard, KanbanOp};
use crate::error::{Error, Result, Target};
use crate::kanban::parse_board;
use crate::model::Hash;
use crate::model::client::text_of;

/// Names a text: the first bytes of its SHA-256, in hex. Not a secret and not stored; it
/// only tells a client whether the note changed under its board.
fn rev_of(text: &str) -> String {
    format!("{:?}", Hash::of(text.as_bytes()))
}

fn invalid(code: ErrorCode, id: FileId) -> Error {
    Error::Invalid {
        code,
        target: Target::File(id),
    }
}

/// The current text of the note `id`, merged with an outside change first when the vault
/// has outside writers (as `read_text` does).
async fn current_text(cx: &Arc<VaultInner>, id: FileId) -> Result<(FileId, String)> {
    let target = {
        let m = cx.lock_model().await;
        let target = resolve_for_doc(&m, id);
        ops::readable(&m, target)?;
        target
    };
    if cx.caps.external_writers {
        super::scan::merge_with_fetch(cx, target, Source::Disk).await?;
    }
    let mut m = cx.lock_model().await;
    let target = resolve_for_doc(&m, id);
    let text = text_of(&m.note(target).await?.doc);
    Ok((target, text))
}

pub(crate) async fn board(cx: &Arc<VaultInner>, id: FileId) -> Result<Option<KanbanBoard>> {
    let (_, text) = current_text(cx, id).await?;
    Ok(parse_board(&text).map(|b| KanbanBoard::of(&b, rev_of(&text))))
}

pub(crate) async fn edit(
    cx: &Arc<VaultInner>,
    id: FileId,
    rev: &str,
    op: &KanbanOp,
) -> Result<KanbanBoard> {
    let (target, _) = current_text(cx, id).await?;
    let mut m = cx.lock_model().await;
    cx.check_writable(&m)?;
    // Read again under the lock: the text is what the edit applies to.
    let target = resolve_for_doc(&m, target);
    let text = text_of(&m.note(target).await?.doc);
    edit_locked(cx, &mut m, target, rev, op, &text).await
}

async fn edit_locked(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    rev: &str,
    op: &KanbanOp,
    text: &str,
) -> Result<KanbanBoard> {
    if m.files.get(&id).is_some_and(|r| r.suspended) {
        return Err(not_editable(id));
    }
    let board = parse_board(text).ok_or_else(|| invalid(ErrorCode::NotABoard, id))?;
    if rev_of(text) != rev {
        return Err(Error::Conflict {
            code: ErrorCode::BoardChanged,
            target: Target::File(id),
        });
    }
    let edits = op
        .edits(&board)
        .map_err(|_| invalid(ErrorCode::BadBoardEdit, id))?;
    if edits.is_empty() {
        return Ok(KanbanBoard::of(&board, rev_of(text)));
    }
    let made = relink::apply_edits(m, id, text, &edits, Source::Local).await?;
    if let Some(commit) = made.commit {
        ops::commit_local(cx, m, id, commit).await?;
    }
    let board = parse_board(&made.text).ok_or_else(|| invalid(ErrorCode::NotABoard, id))?;
    Ok(KanbanBoard::of(&board, rev_of(&made.text)))
}

impl Vault {
    /// A note read as a Kanban board, or `None` when it has no `kanban-plugin: board`
    /// frontmatter (row P5-04b). With outside writers, a change to the file is merged first.
    ///
    /// # Errors
    ///
    /// As [`Vault::read_text`].
    pub async fn kanban_board(&self, id: FileId) -> Result<Option<KanbanBoard>> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { board(&cx, id).await })
            .await
    }

    /// Makes one edit on a note's Kanban board: the operation's text edits are made on the
    /// note's Yjs document in one local transaction, so open sessions, the index, the file
    /// and sync see a normal edit, and one undo step undoes it in an editor. Returns the
    /// board after the edit.
    ///
    /// `rev` is the `rev` of the board the operation was made against.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] (`notABoard`, `badBoardEdit`); [`Error::Conflict`]
    /// (`boardChanged`) when the note has changed since `rev`; [`Error::Denied`] for a
    /// read-only vault or a note held as bytes; and the errors of [`Vault::read_text`].
    pub async fn kanban_edit(&self, id: FileId, rev: String, op: KanbanOp) -> Result<KanbanBoard> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { edit(&cx, id, &rev, &op).await })
            .await
    }
}
