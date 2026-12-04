//! Keeping the index (`crate::index`, docs/design/index.md) in step with the vault.
//!
//! Every note-document commit and every view change marks the files it touched as
//! pending (`Tracking::index_pending`). Once the index is built, the after-change step and
//! a local edit apply the pending files at once ([`sync`]) and send `IndexUpdated`. Until
//! then, [`build`] works through them in batches, yielding between batches, and the
//! vault turns `Ready` after it.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

use yrs::ClientID;

use super::VaultInner;
use super::model::Model;
use super::persist;
use crate::api::{Event, FileId, FileKind, INDEX_UPDATED_MAX_IDS};
use crate::error::{Error, Result};
use crate::index::Change;
use crate::model::client::{self, new_doc, text_of};
use crate::model::incview::Delta;

/// Notes per build batch: one lock hold, one state read and one index transaction each.
pub(crate) const BATCH: usize = 200;

/// Marks the files whose path changed between the last events' view and the model's
/// view, appeared or went. Only the ids in `delta` can have.
pub(crate) fn view_changed(m: &mut Model, delta: &Delta) {
    let new = &m.vault.view.files;
    let old = &m.track.emitted.files;
    let ids: Vec<FileId> = if delta.all {
        let mut ids: Vec<FileId> = new
            .iter()
            .filter(|(id, path)| old.get(id) != Some(path))
            .map(|(id, _)| *id)
            .collect();
        ids.extend(old.keys().filter(|id| !new.contains_key(id)));
        ids
    } else {
        delta
            .files
            .iter()
            .filter(|id| old.get(id) != new.get(id))
            .copied()
            .collect()
    };
    m.track.index_pending.extend(ids);
}

/// Whether `id` is a note held as text here.
fn has_text(m: &Model, id: FileId) -> bool {
    m.notes.contains_key(&id)
        || (m.stored.contains(&id)
            && m.vault
                .snapshot
                .files
                .get(&id)
                .is_none_or(|rec| rec.kind == FileKind::Note))
}

/// The text of a stored note from its updates, decoded without keeping its document. The
/// document is only read, so the client id it is built with never writes anything.
pub(crate) fn decode(updates: &[Vec<u8>]) -> Result<String> {
    let merged = client::merge(updates.iter().map(Vec::as_slice))?;
    let doc = new_doc("index", ClientID::new(1));
    client::apply(&doc, &merged, "index")?;
    Ok(text_of(&doc))
}

/// The changes that bring the index to the model for `ids`: a visible file is put with
/// its path and, for a note held as text, its text; anything else is removed.
async fn changes(m: &mut Model, ids: impl IntoIterator<Item = FileId>) -> Result<Vec<Change>> {
    let mut out = Vec::new();
    let mut load = Vec::new();
    for id in ids {
        let Some(path) = m.vault.view.files.get(&id).cloned() else {
            out.push(Change::Remove { id });
            continue;
        };
        if !has_text(m, id) {
            out.push(Change::Put {
                id,
                path,
                text: None,
            });
        } else if let Some(note) = m.notes.get(&id) {
            out.push(Change::Put {
                id,
                path,
                text: Some(text_of(&note.doc)),
            });
        } else {
            load.push((id, path));
        }
    }
    if !load.is_empty() {
        let ids: Vec<FileId> = load.iter().map(|(id, _)| *id).collect();
        let texts = m
            .state
            .read(move |conn| {
                let mut updates = persist::load_note_updates(conn, &ids)?;
                ids.iter()
                    .map(|id| updates.remove(id).map(|u| decode(&u)).transpose())
                    .collect::<Result<Vec<_>>>()
            })
            .await?;
        for ((id, path), text) in load.into_iter().zip(texts) {
            out.push(Change::Put { id, path, text });
        }
    }
    Ok(out)
}

/// Applies `ids` to the index off the async thread; returns what changed.
async fn apply(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    ids: BTreeSet<FileId>,
) -> Result<BTreeSet<FileId>> {
    let result = async {
        let changes = changes(m, ids.iter().copied()).await?;
        let index = cx.index.clone();
        crate::env::blocking(cx.env(), move || index.apply(changes)).await?
    }
    .await;
    if result.is_err() {
        // Nothing was applied: they stay pending for the next change.
        m.track.index_pending.extend(ids);
    }
    result
}

/// Applies every pending file once the index is built, and tells subscribers.
pub(crate) async fn sync(cx: &Arc<VaultInner>, m: &mut Model) -> Result<()> {
    if !m.track.index_built || m.track.index_pending.is_empty() {
        return Ok(());
    }
    let ids = core::mem::take(&mut m.track.index_pending);
    let changed = apply(cx, m, ids).await?;
    if !changed.is_empty() {
        let all = changed.len() > INDEX_UPDATED_MAX_IDS;
        cx.emit(&Event::IndexUpdated {
            ids: if all {
                Vec::new()
            } else {
                changed.into_iter().collect()
            },
            all,
        });
    }
    Ok(())
}

/// The first build, after the scan: every visible file's path in one transaction, so
/// links resolve against the whole vault from the first note on; then the pending files
/// in batches, with a yield between batches. Like the scan it holds the vault weakly
/// between batches, so dropping every handle or closing stops it (`Error::Closed`). A
/// failed batch is warned about and the build goes on; its files stay pending and are
/// tried once more at the end.
pub(crate) async fn build_weak(weak: &Weak<VaultInner>) -> Result<()> {
    let upgrade = || -> Result<Arc<VaultInner>> {
        let cx = weak.upgrade().ok_or(Error::Closed)?;
        cx.check_open()?;
        Ok(cx)
    };
    {
        let cx = upgrade()?;
        let mut m = cx.lock_model().await;
        let paths: Vec<Change> = m
            .vault
            .view
            .files
            .iter()
            .map(|(id, path)| Change::Put {
                id: *id,
                path: path.clone(),
                text: None,
            })
            .collect();
        let ids: Vec<FileId> = m.vault.view.files.keys().copied().collect();
        m.track.index_pending.extend(ids);
        let index = cx.index.clone();
        crate::env::blocking(cx.env(), move || index.apply(paths)).await??;
        cx.env().yield_now().await;
    }
    let mut failed = BTreeSet::new();
    loop {
        let cx = upgrade()?;
        {
            let mut m = cx.lock_model().await;
            let batch: BTreeSet<FileId> = m
                .track
                .index_pending
                .iter()
                .filter(|id| !failed.contains(*id))
                .take(BATCH)
                .copied()
                .collect();
            if batch.is_empty() {
                m.track.index_built = true;
                return sync(&cx, &mut m).await;
            }
            for id in &batch {
                m.track.index_pending.remove(id);
            }
            if let Err(error) = apply(&cx, &mut m, batch.clone()).await {
                cx.warn(&error);
                failed.extend(batch);
            }
        }
        cx.env().yield_now().await;
    }
}
