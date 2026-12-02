//! Link rewriting on a rename or move with `update_links` (P1-08a; document-model.md,
//! "Links and renames", rule L1; link-resolution.md, "Rewriting links").
//!
//! The rename's flow calls [`rewrite_links`] before it writes the rename: each note whose
//! links need it gets one transaction of whole-segment replacements in its document, with
//! origin `local`, made by the core's client in that document. The returned rows are
//! committed in the same private-state transaction as the rename's vault-document commit,
//! whose register lists the rewrites in `rw`. Nothing is written before that commit, so a
//! crash leaves the rename and its rewrites together or neither (decision 16), and the
//! sessions and the index see the rewrites only once they are stored.

use std::collections::BTreeSet;
use std::sync::Arc;

use yrs::{Any, ReadTxn, Transact};

use super::VaultInner;
use super::model::Model;
use super::outside::{has_doc, not_editable};
use super::persist::{self, Row, Source};
use crate::api::{FileId, FileKind, VaultPath};
use crate::error::{Error, Result};
use crate::index::name_key;
use crate::links::{Relinker, TextEdit};
use crate::model::client::text_of;
use crate::model::text::{self, Op, Tag};
use crate::model::vaultdoc::{Rewrites, rewrites_any};

/// One file of a move: its id, its path before and its path after.
pub(crate) type Move = (FileId, VaultPath, VaultPath);

/// The visible files under the folder `from`, each with where it goes when the folder
/// becomes `to`.
pub(crate) fn folder_moves(m: &Model, from: &VaultPath, to: &VaultPath) -> Result<Vec<Move>> {
    let prefix = format!("{}/", from.as_str());
    m.vault
        .view
        .files
        .iter()
        .filter_map(|(id, path)| {
            let rest = path.as_str().strip_prefix(&prefix)?;
            Some(to.join(rest).map(|new| (*id, path.clone(), new)))
        })
        .collect()
}

/// The notes whose index rows hold a link under one of `keys`. `None` when the index
/// cannot say (not built yet, or the query failed): every note is then looked at.
async fn indexed(
    cx: &Arc<VaultInner>,
    m: &Model,
    keys: BTreeSet<String>,
) -> Option<BTreeSet<FileId>> {
    if !m.track.index_built {
        return None;
    }
    let index = cx.index.clone();
    let ids = crate::env::blocking(cx.env(), move || {
        index.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT DISTINCT file.file_id FROM link JOIN file ON file.id = link.note
                 WHERE link.key = ?1",
            )?;
            let mut out = Vec::new();
            for key in &keys {
                for id in stmt.query_map([key], |r| r.get::<_, String>(0))? {
                    out.push(id?);
                }
            }
            Ok(out)
        })
    })
    .await
    .ok()?
    .ok()?;
    let mut out: BTreeSet<FileId> = ids.iter().filter_map(|s| FileId::parse(s).ok()).collect();
    // Rows not brought up to date yet may be stale: those notes are looked at too.
    out.extend(m.track.index_pending.iter().copied());
    Some(out)
}

/// The notes that may hold a link the move changes: those with a link under the old or
/// new name of a moved file (the index's `key`), and the moved notes themselves, whose
/// links read from a new folder.
async fn candidates(cx: &Arc<VaultInner>, m: &Model, moves: &[Move]) -> BTreeSet<FileId> {
    let mut keys: BTreeSet<String> = moves
        .iter()
        .flat_map(|(_, old, new)| [name_key(old), name_key(new)])
        .collect();
    // `[[..]]` names a folder's note by the folder's name; its key is `..`.
    keys.extend([".".to_owned(), "..".to_owned()]);
    let mut out = match indexed(cx, m, keys).await {
        Some(ids) => ids,
        None => m.vault.view.files.keys().copied().collect(),
    };
    out.extend(moves.iter().map(|(id, _, _)| *id));
    out.retain(|id| has_doc(m, *id) && m.vault.view.files.get(id).is_some_and(VaultPath::is_note));
    out
}

/// The texts of `ids`: from the loaded document, else decoded from state without keeping
/// the document. A note whose text cannot be read is warned about and left out.
async fn texts(m: &mut Model, ids: &BTreeSet<FileId>) -> Result<Vec<(FileId, String)>> {
    let mut out = Vec::with_capacity(ids.len());
    let mut load = Vec::new();
    for id in ids {
        match m.notes.get(id) {
            Some(note) => out.push((*id, text_of(&note.doc))),
            None => load.push(*id),
        }
    }
    if !load.is_empty() {
        let decoded = m
            .state
            .read(move |conn| {
                let mut updates = persist::load_note_updates(conn, &load)?;
                let out: Vec<(FileId, Option<Result<String>>)> = load
                    .iter()
                    .map(|id| (*id, updates.remove(id).map(|u| super::indexing::decode(&u))))
                    .collect();
                Ok::<_, Error>(out)
            })
            .await?;
        for (id, text) in decoded {
            match text {
                Some(Ok(text)) => out.push((id, text)),
                Some(Err(error)) => m.track.warnings.push(error),
                None => {}
            }
        }
    }
    out.sort_by_key(|(id, _)| *id);
    Ok(out)
}

/// The diff ops that make `edits` on `text`: kept text, then each removal and insertion.
fn ops(text: &str, edits: &[TextEdit]) -> Vec<Op> {
    let mut out = Vec::new();
    let mut at = 0;
    for edit in edits {
        for (tag, part) in [
            (Tag::Equal, text[at..edit.start].to_owned()),
            (Tag::Remove, text[edit.start..edit.end].to_owned()),
            (Tag::Insert, edit.text.clone()),
        ] {
            if !part.is_empty() {
                out.push(Op { tag, text: part });
            }
        }
        at = edit.end;
    }
    out
}

/// Makes, in memory, the link rewrites that `moves` need (L1) and returns their commits
/// with the `rw` value for the rename's register; the caller commits both in one
/// transaction. Notes not visible (trashed, deleted) are never touched; a note whose file
/// is no longer UTF-8 (suspended) is skipped with a `notEditable` warning.
///
/// # Errors
///
/// [`Error::Busy`] (retryable) when a live note's document has not arrived yet: the
/// rewrite needs every note (L1); a failed state read.
pub(crate) async fn rewrite_links(
    cx: &Arc<VaultInner>,
    m: &mut Model,
    moves: &[Move],
) -> Result<(Vec<Row>, Option<Any>)> {
    let moves: Vec<Move> = moves.iter().filter(|(_, a, b)| a != b).cloned().collect();
    if moves.is_empty() {
        return Ok((Vec::new(), None));
    }
    let waiting = m.vault.view.files.keys().any(|id| {
        m.vault.snapshot.files.get(id).is_some_and(|rec| {
            rec.kind == FileKind::Note && rec.blob.is_none() && !m.stored.contains(id)
        })
    });
    if waiting {
        return Err(Error::Busy);
    }
    let relinker = Relinker::new(
        m.vault.view.files.values(),
        moves.iter().map(|(_, a, b)| (a.clone(), b.clone())),
    );
    let ids = candidates(cx, m, &moves).await;
    let mut rows = Vec::new();
    let mut rw = Rewrites::new();
    for (id, text) in texts(m, &ids).await? {
        let Some(path) = m.vault.view.files.get(&id).cloned() else {
            continue;
        };
        if relinker.rewrite(&path, &text).edits.is_empty() {
            continue;
        }
        if m.files.get(&id).is_some_and(|r| r.suspended) {
            m.track.warnings.push(not_editable(id));
            continue;
        }
        // The document is the text; planned again on it in case the decoded text differed.
        let note = m.note(id).await?;
        let current = text_of(&note.doc);
        let client = note.doc.client_id();
        let from = note.doc.transact().state_vector().get(&client);
        let edits = relinker.rewrite(&path, &current).edits;
        if edits.is_empty() {
            continue;
        }
        let ops = ops(&current, &edits);
        let (to, commit) = m
            .change_note(id, Source::Local, |t, txn| {
                text::apply(t, txn, &ops);
                txn.state_vector().get(&client)
            })
            .await?;
        if let Some(commit) = commit {
            rw.insert(id, (client.get(), u64::from(from), u64::from(to)));
            rows.push(Row::Commit(commit));
        }
    }
    Ok((rows, (!rw.is_empty()).then(|| rewrites_any(&rw))))
}
