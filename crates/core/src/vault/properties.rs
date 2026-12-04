//! A note's properties (row P5-05; `docs/design/properties.md`).
//!
//! An edit becomes text edits of the frontmatter (`crate::properties::edit`), made on the
//! note's Yjs document in one transaction with origin `local`, the way Kanban edits and link
//! rewriting are made (`relink::apply_edits`). The commit is stored like an editor's update:
//! sessions open on the note receive it, and the index, the file and sync follow.

use std::sync::Arc;

use super::VaultInner;
use super::ops::{self, resolve_for_doc};
use super::outside::not_editable;
use super::persist::Source;
use super::relink;
use super::{Vault, model::Model};
use crate::api::{ErrorCode, FileId, NoteProperties, PropertyOp};
use crate::error::{Error, Result, Target};
use crate::model::client::text_of;
use crate::properties;

fn invalid(id: FileId) -> Error {
    Error::Invalid {
        code: ErrorCode::BadPropertyEdit,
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

pub(crate) async fn read(cx: &Arc<VaultInner>, id: FileId) -> Result<NoteProperties> {
    let (_, text) = current_text(cx, id).await?;
    Ok(properties::read(&text))
}

pub(crate) async fn edit(
    cx: &Arc<VaultInner>,
    id: FileId,
    op: &PropertyOp,
) -> Result<NoteProperties> {
    let (target, _) = current_text(cx, id).await?;
    let mut m = cx.lock_model().await;
    cx.check_writable(&m)?;
    // Read again under the lock: the text is what the edit applies to.
    let target = resolve_for_doc(&m, target);
    let text = text_of(&m.note(target).await?.doc);
    edit_locked(cx, &mut m, target, op, &text).await
}

async fn edit_locked(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    id: FileId,
    op: &PropertyOp,
    text: &str,
) -> Result<NoteProperties> {
    if m.files.get(&id).is_some_and(|r| r.suspended) {
        return Err(not_editable(id));
    }
    let edits = properties::edit(text, op).map_err(|_| invalid(id))?;
    if edits.is_empty() {
        return Ok(properties::read(text));
    }
    let made = relink::apply_edits(m, id, text, &edits, Source::Local).await?;
    if let Some(commit) = made.commit {
        ops::commit_local(cx, m, id, commit).await?;
    }
    Ok(properties::read(&made.text))
}

impl Vault {
    /// A note's properties with their types (row P5-05). With outside writers, a change to
    /// the file is merged first.
    ///
    /// # Errors
    ///
    /// As [`Vault::read_text`].
    pub async fn note_properties(&self, id: FileId) -> Result<NoteProperties> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { read(&cx, id).await })
            .await
    }

    /// Makes one edit of a note's properties: only the frontmatter lines the edit needs are
    /// rewritten, as one local transaction on the note's Yjs document, so open sessions, the
    /// index, the file and sync see a normal edit and one undo step undoes it in an editor.
    /// Returns the properties after the edit.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] (`badPropertyEdit`) when the operation does not fit the note;
    /// [`Error::Denied`] for a read-only vault or a note held as bytes; and the errors of
    /// [`Vault::read_text`].
    pub async fn property_edit(&self, id: FileId, op: PropertyOp) -> Result<NoteProperties> {
        self.inner.check_open()?;
        self.inner
            .run(move |cx| async move { edit(&cx, id, &op).await })
            .await
    }
}
