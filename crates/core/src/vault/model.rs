//! The in-memory model of one vault, behind the vault's lock: the vault document, the note
//! documents loaded so far, this device's disk records and folder paths.
//!
//! Every change to private state goes through [`Model::commit`], which runs a list of
//! [`Row`]s in one transaction and then mirrors them in memory. A failed commit reloads the
//! documents it touched from state and tells their listeners.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use yrs::updates::decoder::Decode;
use yrs::{Doc, ReadTxn, StateVector, TextRef, Transact, TransactionMut, Update};

use super::persist::{self, Commit, DocKey, Done, Row, Source, StoredDoc, TailCut};
use crate::api::ErrorCode;
use crate::api::{FileId, LineageId, Origin, SessionId, VaultPath};
use crate::env::Env;
use crate::error::{Error, Result, Target};
use crate::model::client::{self, EMPTY_UPDATE, corrupt, full_state, text_of};
use crate::model::envelope::Envelope;
use crate::model::genesis::at_genesis;
use crate::model::vaultdoc::{Snapshot, VaultDoc};
use crate::model::view::{CaseMode, View};
use crate::model::{FolderId, Hash, TEXT_ROOT};
use crate::storage::{FileStat, StateStore};

/// This device's file for an entry.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct DiskRecord {
    /// Where the file is; `None` when it is in `.trash/` or vanished and held.
    pub(crate) path: Option<VaultPath>,
    pub(crate) stat: FileStat,
    pub(crate) hash: Hash,
    /// For a note held as text.
    pub(crate) envelope: Option<Envelope>,
    /// Where this device put it in `.trash/`.
    pub(crate) trash_path: Option<VaultPath>,
    /// The file is not UTF-8 any more: the note is read-only and never written.
    pub(crate) suspended: bool,
}

/// What a note's listeners hear: the seam document sessions are built on.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum NoteSignal {
    /// A committed update, and the session whose editor made it (`None` for every other
    /// writer).
    Update {
        update: Vec<u8>,
        origin: Origin,
        by: Option<SessionId>,
    },
    /// The document was loaded again from state after a failed commit, or replaced: a
    /// session sends a `Reset` (same lineage after a reload, so the editor resyncs by state
    /// vector).
    Reloaded { lineage: LineageId },
    /// The note's id was replaced or its document may have moved: a session checks which
    /// document it is on and sends a `Reset` only when that changed.
    Retarget,
}

/// A loaded note document.
pub(crate) struct NoteState {
    pub(crate) doc: Doc,
    pub(crate) text: TextRef,
    pub(crate) lineage: LineageId,
    /// The merge base: the state the file and the document both descend from.
    pub(crate) base: Vec<u8>,
    /// The last tail row's `seq`; `None` when the tail is empty (not dirty).
    pub(crate) tail_last: Option<i64>,
}

/// The loaded vault document and what is computed from it.
pub(crate) struct VaultDocState {
    pub(crate) doc: Doc,
    pub(crate) vd: VaultDoc,
    pub(crate) snapshot: Snapshot,
    pub(crate) view: View,
}

pub(crate) struct Model {
    pub(crate) env: Arc<dyn Env>,
    pub(crate) state: StateStore,
    pub(crate) vault: VaultDocState,
    pub(crate) notes: HashMap<FileId, NoteState>,
    /// Notes whose document is in private state.
    pub(crate) stored: BTreeSet<FileId>,
    /// Stored notes with a non-empty tail: their file needs writing.
    pub(crate) dirty: BTreeSet<FileId>,
    pub(crate) files: BTreeMap<FileId, DiskRecord>,
    pub(crate) folders: BTreeMap<FolderId, VaultPath>,
    pub(crate) attached: bool,
    pub(crate) read_only: bool,
    pub(crate) case: CaseMode,
    /// The envelope, and the text it was decoded from, for a note's first write
    /// (`create_note` with `\r\n`, a conflict copy).
    pub(crate) hints: HashMap<FileId, (Envelope, String)>,
    pub(crate) listeners: HashMap<FileId, Vec<async_channel::Sender<NoteSignal>>>,
    /// Clash renames already reported with a `collisionRenamed` warning.
    pub(crate) reported: BTreeSet<FileId>,
    /// Resurrections already reported with a `resurrected` warning.
    pub(crate) revived: BTreeSet<FileId>,
}

fn not_found(id: FileId) -> Error {
    Error::NotFound {
        code: ErrorCode::File,
        target: Target::File(id),
    }
}

/// Builds a vault document from its stored base and tail.
pub(crate) fn load_vault(env: &dyn Env, stored: Option<&StoredDoc>) -> Result<VaultDocState> {
    let updates: Vec<&[u8]> = stored.map_or_else(Vec::new, |s| {
        core::iter::once(s.base.as_slice())
            .chain(s.tail.iter().map(|(_, d)| d.as_slice()))
            .collect()
    });
    let doc = client::load(env, "vault", updates)?;
    let vd = VaultDoc::new(&doc);
    let snapshot = vd.snapshot(&doc.transact());
    Ok(VaultDocState {
        doc,
        vd,
        snapshot,
        view: View::default(),
    })
}

impl Model {
    /// The note's document, loaded from state on first use.
    pub(crate) async fn note(&mut self, id: FileId) -> Result<&mut NoteState> {
        if !self.notes.contains_key(&id) {
            let stored = self
                .state
                .read(move |conn| persist::load_doc(conn, DocKey::Note(id)))
                .await?
                .ok_or_else(|| not_found(id))?;
            let lineage = stored
                .lineage
                .unwrap_or_else(|| LineageId::generate(&*self.env));
            let updates = core::iter::once(stored.base.as_slice())
                .chain(stored.tail.iter().map(|(_, d)| d.as_slice()));
            let doc = client::load(&*self.env, &lineage.to_string(), updates)?;
            let text = doc.get_or_insert_text(TEXT_ROOT);
            self.notes.insert(
                id,
                NoteState {
                    doc,
                    text,
                    lineage,
                    base: stored.base,
                    tail_last: stored.tail.last().map(|(seq, _)| *seq),
                },
            );
        }
        Ok(self.notes.get_mut(&id).expect("loaded"))
    }

    /// A new, empty note document in memory, for an id that has no stored document yet;
    /// the caller commits its `EnsureDoc` row with the first update.
    pub(crate) fn fresh_note(&mut self, id: FileId, lineage: LineageId) -> Result<()> {
        let doc = client::load(&*self.env, &lineage.to_string(), [EMPTY_UPDATE.as_slice()])?;
        let text = doc.get_or_insert_text(TEXT_ROOT);
        self.notes.insert(
            id,
            NoteState {
                doc,
                text,
                lineage,
                base: EMPTY_UPDATE.to_vec(),
                tail_last: None,
            },
        );
        Ok(())
    }

    /// The text of a note's base.
    pub(crate) async fn base_text(&mut self, id: FileId) -> Result<String> {
        let env = Arc::clone(&self.env);
        let base = self.note(id).await?.base.clone();
        Ok(text_of(&client::load(&*env, "base", [base.as_slice()])?))
    }

    /// Changes a note document in one transaction. Returns the commit, or `None` when the
    /// transaction changed nothing. In a provisional vault the commit carries the first
    /// text when it takes the document away from its genesis.
    pub(crate) async fn change_note<R>(
        &mut self,
        id: FileId,
        source: Source,
        f: impl FnOnce(&TextRef, &mut TransactionMut<'_>) -> R,
    ) -> Result<(R, Option<Commit>)> {
        let attached = self.attached;
        let note = self.note(id).await?;
        let before = (!attached && at_genesis(&note.doc)).then(|| text_of(&note.doc));
        let (value, update) = {
            let mut txn = note.doc.transact_mut_with(source.tag());
            let value = f(&note.text, &mut txn);
            (value, txn.encode_update_v1())
        };
        if update == EMPTY_UPDATE {
            return Ok((value, None));
        }
        let first_text = before
            .filter(|_| !at_genesis(&note.doc))
            .map(String::into_bytes);
        Ok((
            value,
            Some(Commit {
                doc: DocKey::Note(id),
                update,
                source,
                first_text,
                session: None,
            }),
        ))
    }

    /// Applies an update made elsewhere (another replica, an editor, a scratch document)
    /// to a note. The commit stores `update` as given, so pending structs survive.
    pub(crate) async fn apply_note_update(
        &mut self,
        id: FileId,
        update: &[u8],
        source: Source,
    ) -> Result<Option<Commit>> {
        let attached = self.attached;
        let note = self.note(id).await?;
        let decoded = Update::decode_v1(update).map_err(corrupt)?;
        let before = (!attached && at_genesis(&note.doc)).then(|| text_of(&note.doc));
        let sv = note.doc.transact().state_vector();
        let integrated = {
            let mut txn = note.doc.transact_mut_with(source.tag());
            txn.apply_update(decoded).map_err(corrupt)?;
            txn.encode_update_v1()
        };
        let pending = note.doc.transact().has_missing_updates();
        if integrated == EMPTY_UPDATE && !pending && note.doc.transact().state_vector() == sv {
            return Ok(None);
        }
        let first_text = before
            .filter(|_| !at_genesis(&note.doc))
            .map(String::into_bytes);
        Ok(Some(Commit {
            doc: DocKey::Note(id),
            update: if source == Source::Received {
                update.to_vec()
            } else {
                integrated
            },
            source,
            first_text,
            session: None,
        }))
    }

    /// Changes the vault document in one transaction (local writes also set
    /// `meta.format` the first time).
    pub(crate) fn change_vault(
        &mut self,
        source: Source,
        f: impl FnOnce(&VaultDoc, &mut TransactionMut<'_>),
    ) -> Option<Commit> {
        let update = {
            let mut txn = self.vault.doc.transact_mut_with(source.tag());
            if source != Source::Received {
                self.vault.vd.ensure_format(&mut txn);
            }
            f(&self.vault.vd, &mut txn);
            txn.encode_update_v1()
        };
        self.vault.snapshot = self.vault.vd.snapshot(&self.vault.doc.transact());
        (update != EMPTY_UPDATE).then_some(Commit {
            doc: DocKey::Vault,
            update,
            source,
            first_text: None,
            session: None,
        })
    }

    /// Applies a received update to the vault document.
    pub(crate) fn receive_vault(&mut self, update: &[u8]) -> Result<Commit> {
        let decoded = Update::decode_v1(update).map_err(corrupt)?;
        {
            let mut txn = self.vault.doc.transact_mut_with(Source::Received.tag());
            txn.apply_update(decoded).map_err(corrupt)?;
        }
        self.vault.snapshot = self.vault.vd.snapshot(&self.vault.doc.transact());
        Ok(Commit {
            doc: DocKey::Vault,
            update: update.to_vec(),
            source: Source::Received,
            first_text: None,
            session: None,
        })
    }

    /// A note's state vector, from its loaded document or its stored updates.
    pub(crate) async fn note_sv(&mut self, id: FileId) -> Result<StateVector> {
        Ok(self.note(id).await?.doc.transact().state_vector())
    }

    /// Runs `rows` in one state transaction and mirrors them in memory. On failure the
    /// documents they touched are dropped from memory (the next use loads them from
    /// state), their listeners hear `Reloaded`, and the vault document is loaded again.
    pub(crate) async fn commit(&mut self, rows: Vec<Row>) -> Result<Done> {
        let touched: Vec<DocKey> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Commit(c) => Some(c.doc),
                Row::Rebase { doc, .. } => Some(*doc),
                _ => None,
            })
            .collect();
        let mirror: Vec<Mirror> = rows.iter().map(Mirror::of).collect();
        let signals: Vec<(FileId, NoteSignal)> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Commit(Commit {
                    doc: DocKey::Note(id),
                    update,
                    source,
                    session,
                    ..
                }) => Some((
                    *id,
                    NoteSignal::Update {
                        update: update.clone(),
                        origin: source.origin(),
                        by: *session,
                    },
                )),
                _ => None,
            })
            .collect();
        let result = self.state.write(move |tx| persist::run(tx, rows)).await;
        let done = match result {
            Ok(done) => done,
            Err(error) => {
                self.reload(&touched).await;
                return Err(error);
            }
        };
        let mut tails = done.tail.iter();
        for m in mirror {
            self.mirror(m, &mut tails);
        }
        for (id, record) in &done.written {
            self.put_record(*id, record.clone());
        }
        for (id, signal) in signals {
            self.signal(id, &signal);
        }
        Ok(done)
    }

    async fn reload(&mut self, touched: &[DocKey]) {
        for doc in touched {
            match doc {
                DocKey::Note(id) => {
                    if let Some(note) = self.notes.remove(id) {
                        let lineage = note.lineage;
                        self.signal(*id, &NoteSignal::Reloaded { lineage });
                    }
                }
                DocKey::Vault => {
                    let stored = self
                        .state
                        .read(|conn| persist::load_doc(conn, DocKey::Vault))
                        .await;
                    if let Ok(stored) = stored
                        && let Ok(mut vault) = load_vault(&*self.env, stored.as_ref())
                    {
                        vault.view = core::mem::take(&mut self.vault.view);
                        self.vault = vault;
                    }
                }
            }
        }
    }

    /// Tells a note's listeners. A listener whose channel is closed is dropped.
    pub(crate) fn signal(&mut self, id: FileId, signal: &NoteSignal) {
        if let Some(list) = self.listeners.get_mut(&id) {
            list.retain(|tx| tx.try_send(signal.clone()).is_ok() || !tx.is_closed());
        }
    }

    fn put_record(&mut self, id: FileId, record: DiskRecord) {
        if let Some(path) = &record.path {
            self.files
                .retain(|other, r| *other == id || r.path.as_ref() != Some(path));
        }
        self.files.insert(id, record);
    }

    fn mirror<'a>(&mut self, m: Mirror, tails: &mut impl Iterator<Item = &'a (DocKey, i64)>) {
        match m {
            Mirror::Tail(DocKey::Note(id)) => {
                if let Some((_, seq)) = tails.next() {
                    if let Some(note) = self.notes.get_mut(&id) {
                        note.tail_last = Some(*seq);
                    }
                    self.dirty.insert(id);
                }
            }
            Mirror::Tail(DocKey::Vault) => {
                tails.next();
            }
            Mirror::Stored(id) => {
                self.stored.insert(id);
            }
            Mirror::Base(DocKey::Note(id), base, cut) => {
                let cleared = if let Some(note) = self.notes.get_mut(&id) {
                    note.base = base;
                    match cut {
                        TailCut::All => note.tail_last = None,
                        TailCut::Upto(upto) => {
                            if note.tail_last.is_some_and(|last| last <= upto) {
                                note.tail_last = None;
                            }
                        }
                        TailCut::Keep => {}
                    }
                    note.tail_last.is_none()
                } else {
                    cut == TailCut::All
                };
                if cleared {
                    self.dirty.remove(&id);
                }
            }
            Mirror::Rebase(DocKey::Note(id), base) => {
                if let Some((_, seq)) = tails.next() {
                    if let Some(note) = self.notes.get_mut(&id) {
                        note.base = base;
                        note.tail_last = Some(*seq);
                    }
                    self.dirty.insert(id);
                }
            }
            Mirror::File(id, Some(record)) => self.put_record(id, record),
            Mirror::File(id, None) => {
                self.files.remove(&id);
            }
            Mirror::Folder(id, Some(path)) => {
                self.folders.insert(id, path);
            }
            Mirror::Folder(id, None) => {
                self.folders.remove(&id);
            }
            Mirror::Attached(attached) => self.attached = attached,
            Mirror::Base(DocKey::Vault, ..) | Mirror::Rebase(DocKey::Vault, _) | Mirror::None => {}
        }
    }

    /// The whole state of a loaded note, and its last tail `seq`.
    pub(crate) fn note_state_now(&self, id: FileId) -> Option<(Vec<u8>, Option<i64>)> {
        self.notes
            .get(&id)
            .map(|n| (full_state(&n.doc), n.tail_last))
    }
}

/// What a row changes in memory once its transaction committed.
enum Mirror {
    Tail(DocKey),
    Stored(FileId),
    Base(DocKey, Vec<u8>, TailCut),
    Rebase(DocKey, Vec<u8>),
    File(FileId, Option<DiskRecord>),
    Folder(FolderId, Option<VaultPath>),
    Attached(bool),
    None,
}

impl Mirror {
    fn of(row: &Row) -> Self {
        match row {
            Row::Commit(c) => Self::Tail(c.doc),
            Row::EnsureDoc {
                doc: DocKey::Note(id),
                ..
            } => Self::Stored(*id),
            Row::SetBase { doc, base, cut } => Self::Base(*doc, base.clone(), *cut),
            Row::Rebase { doc, base, .. } => Self::Rebase(*doc, base.clone()),
            Row::PutFile(id, record) => Self::File(*id, Some(record.clone())),
            Row::DeleteFile(id) => Self::File(*id, None),
            Row::PutFolder(id, path) => Self::Folder(*id, Some(path.clone())),
            Row::DeleteFolder(id) => Self::Folder(*id, None),
            Row::SetAttached(a) => Self::Attached(*a),
            Row::EnsureDoc { .. }
            | Row::SetCandidate { .. }
            | Row::OpBegin(_)
            | Row::OpEnd(_)
            | Row::WriteFile { .. } => Self::None,
        }
    }
}
