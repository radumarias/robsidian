//! The replica seam sync builds on (provisional: P4-08 and P1-02d may reshape it).
//!
//! Updates are read from and written to private state as stored, so what a replica holds
//! survives a restart exactly, pending structs included: a received update is stored as
//! received, and [`replica_state`] merges the stored updates rather than encoding a loaded
//! document.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::model::Model;
use super::persist::{self, DocKey, Row, StoredDoc};
use super::{Vault, VaultInner};
use crate::api::{FileId, LineageId, Origin};
use crate::error::Result;
use crate::model::client::{self, corrupt};

/// One document's update between replicas.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum SyncItem {
    /// An update v1 of the vault document.
    Vault(Vec<u8>),
    /// An update v1 of a note document.
    Note(FileId, Vec<u8>),
}

/// What a replica holds: each document's state vector, encoded.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) struct ReplicaState {
    pub(crate) vault: Vec<u8>,
    pub(crate) notes: BTreeMap<FileId, Vec<u8>>,
}

/// Every stored document, as one merged update each.
async fn stored_updates(m: &Model) -> Result<(Vec<u8>, BTreeMap<FileId, Vec<u8>>)> {
    let ids: Vec<FileId> = m.stored.iter().copied().collect();
    m.state
        .read(move |conn| {
            let merged = |doc: Option<StoredDoc>| -> Result<Vec<u8>> {
                let Some(doc) = doc else {
                    return Ok(client::EMPTY_UPDATE.to_vec());
                };
                client::merge(
                    core::iter::once(doc.base.as_slice())
                        .chain(doc.tail.iter().map(|(_, d)| d.as_slice())),
                )
            };
            let vault = merged(persist::load_doc(conn, DocKey::Vault)?)?;
            let mut notes = BTreeMap::new();
            for id in ids {
                notes.insert(id, merged(persist::load_doc(conn, DocKey::Note(id))?)?);
            }
            Ok((vault, notes))
        })
        .await
}

/// The state vectors of what this replica holds, from its stored updates.
pub(crate) async fn replica_state(m: &Model) -> Result<ReplicaState> {
    let (vault, notes) = stored_updates(m).await?;
    let sv = |update: &[u8]| -> Result<Vec<u8>> {
        yrs::encode_state_vector_from_update_v1(update).map_err(corrupt)
    };
    Ok(ReplicaState {
        vault: sv(&vault)?,
        notes: notes
            .iter()
            .map(|(id, u)| Ok((*id, sv(u)?)))
            .collect::<Result<_>>()?,
    })
}

/// What this replica holds that `since` does not.
pub(crate) async fn export_since(m: &Model, since: &ReplicaState) -> Result<Vec<SyncItem>> {
    let (vault, notes) = stored_updates(m).await?;
    let diff = |update: &[u8], sv: Option<&Vec<u8>>| -> Result<Vec<u8>> {
        yrs::diff_updates_v1(update, sv.map_or(&[0u8][..], Vec::as_slice)).map_err(corrupt)
    };
    let mut items = vec![SyncItem::Vault(diff(&vault, Some(&since.vault))?)];
    for (id, update) in &notes {
        items.push(SyncItem::Note(*id, diff(update, since.notes.get(id))?));
    }
    Ok(items)
}

/// Applies received items in one state transaction, then runs the after-change step
/// once. A note update for an id with no document yet is stored under a new lineage and
/// shows when its entry arrives. An item that cannot be applied fails the call and
/// stores nothing: the documents the items before it changed in memory are loaded again
/// by [`super::heal`] (the diff review's MUST 1), and sync sends them again.
pub(crate) async fn apply_items(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    items: Vec<SyncItem>,
) -> Result<()> {
    let mut rows = Vec::new();
    let mut touched = Vec::new();
    for item in items {
        match item {
            SyncItem::Vault(update) => {
                if update == client::EMPTY_UPDATE {
                    continue;
                }
                rows.push(Row::Commit(m.receive_vault(&update)?));
            }
            SyncItem::Note(id, update) => {
                // A note created empty has a document with no update at all: its empty
                // item is still stored, or the note would never be readable here.
                let fresh = !m.stored.contains(&id) && !m.notes.contains_key(&id);
                if fresh {
                    let lineage = LineageId::generate(&*m.env);
                    m.fresh_note(id, lineage)?;
                    rows.push(Row::EnsureDoc {
                        doc: DocKey::Note(id),
                        lineage: Some(lineage),
                        base: client::EMPTY_UPDATE.to_vec(),
                    });
                }
                if update == client::EMPTY_UPDATE {
                    continue;
                }
                if let Some(mut commit) = m
                    .apply_note_update(id, &update, super::persist::Source::Received)
                    .await?
                {
                    // A note first heard of through sync never held its genesis here.
                    if fresh {
                        commit.first_text = None;
                    }
                    rows.push(Row::Commit(commit));
                    touched.push(id);
                }
            }
        }
    }
    if !rows.is_empty() {
        m.commit(rows).await?;
    }
    for id in touched {
        cx.emit(&crate::api::Event::FileChanged {
            id: m.vault.view.resolve(id),
            origin: Origin::Sync,
        });
    }
    super::after::after_change(cx, m, Origin::Sync).await
}

#[allow(
    dead_code,
    reason = "the seam P4-08 and P1-02d build on; the harness calls each"
)]
impl Vault {
    /// What this replica holds.
    pub(crate) async fn replica_state(&self) -> Result<ReplicaState> {
        let m = self.inner().model.lock().await;
        replica_state(&m).await
    }

    /// What this replica holds that `since` does not.
    pub(crate) async fn export_since(&self, since: ReplicaState) -> Result<Vec<SyncItem>> {
        let m = self.inner().model.lock().await;
        export_since(&m, &since).await
    }

    /// Applies another replica's updates: one state transaction and one after-change
    /// pass per call.
    pub(crate) async fn apply_remote(&self, items: Vec<SyncItem>) -> Result<()> {
        self.inner().check_open()?;
        self.inner()
            .run(move |cx| async move {
                let mut m = cx.lock_model().await;
                apply_items(&cx, &mut m, items).await
            })
            .await
    }

    /// Attaches this vault as the one that creates the shared vault: every `first_text`
    /// is dropped (P1-02d adds the joiner's side).
    pub(crate) async fn attach_as_creator(&self) -> Result<()> {
        self.inner()
            .run(|cx| async move {
                let mut m = cx.lock_model().await;
                m.commit(vec![Row::SetAttached(true)]).await.map(|_| ())
            })
            .await
    }

    /// Installs the fetch of step 4.
    pub(crate) fn set_fetch(&self, fetch: Option<Arc<dyn super::RemoteFetch>>) {
        *super::lock(&self.inner().fetch) = fetch;
    }
}
