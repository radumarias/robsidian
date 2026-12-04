//! The in-memory model of one vault, behind the vault's lock: the vault document, the note
//! documents loaded so far, this device's disk records and folder paths.
//!
//! Every change to private state goes through [`Model::commit`], which runs a list of
//! [`Row`]s in one transaction and then mirrors them in memory. A failed commit reloads the
//! documents it touched from state and tells their listeners.
//!
//! Memory never stays ahead of private state once a flow is done (the diff review's
//! MUSTs 1 and 3): a document changed in memory and not committed, and an op-log row whose
//! closing commit failed, are both tracked here and put right by [`super::heal`] before the
//! next flow uses the model.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use yrs::updates::decoder::Decode;
use yrs::{Doc, ReadTxn, StateVector, TextRef, Transact, TransactionMut, Update};

use super::journal::Change;
use super::persist::{self, Commit, DocKey, Done, FileOp, Row, Source, StoredDoc, TailCut};
use crate::api::ErrorCode;
use crate::api::{FileId, LineageId, Origin, SessionId, VaultPath};
use crate::env::Env;
use crate::error::{Error, Result, Target};
use crate::model::client::{self, EMPTY_UPDATE, corrupt, full_state, text_of};
use crate::model::envelope::Envelope;
use crate::model::genesis::at_genesis;
use crate::model::incview::{self, Delta, Inc, ViewIndex};
use crate::model::vaultdoc::{self, Remembered, Snapshot, Touched, VaultDoc};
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
    /// The registers this device remembers (the note's "Absent registers", P1-02p): the
    /// ones `snapshot` read for absent `name` and `parent` keys. Private state keeps them
    /// with the update that made them so.
    pub(crate) remembered: Remembered,
    pub(crate) view: View,
    /// What the view is computed from, kept between changes (P1-02f).
    pub(crate) inc: Inc,
    /// The view by path, kept with it.
    pub(crate) index: ViewIndex,
    /// The entries the document's transactions touched since the snapshot last read them.
    pub(crate) touched: Arc<Mutex<Touched>>,
}

impl VaultDocState {
    /// The visible file at `path`, by exact name or by key ([`View::file_at`]).
    pub(crate) fn file_at(&self, path: &VaultPath, case: CaseMode) -> Option<FileId> {
        self.index.file_at(path, case)
    }

    /// The visible folder at `path`, exactly ([`View::folder_at`]).
    pub(crate) fn folder_at(&self, path: &VaultPath) -> Option<FolderId> {
        self.index.folder_at(path)
    }
}

/// Ids that files following the view, and E34's conflict copies, must look at (P1-02f):
/// every id whose view entry, record, document or entry changed, and every id not at its
/// target after the last run. `all` stands for every id.
#[derive(Default, Debug)]
pub(crate) struct Pending {
    pub(crate) all: bool,
    pub(crate) files: BTreeSet<FileId>,
    pub(crate) folders: BTreeSet<FolderId>,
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
    /// Local aliases (the join): an id the join replaced, to the shared entry it became.
    pub(crate) aliases: BTreeMap<FileId, FileId>,
    /// The link-rewrite journal (P1-08c): what this device's renames wrote into links.
    pub(crate) journal: super::journal::Journal,
    /// What keeps memory and private state in step, and what is warned about once.
    pub(crate) track: Tracking,
}

/// What the model tracks besides the documents and records (one field, so later rows that
/// build a [`Model`] need only `track: Tracking::default()`).
#[derive(Default)]
pub(crate) struct Tracking {
    /// Changes made to a document in memory and not committed yet, by document: a
    /// [`Row::Commit`] takes one off, a [`Row::Rebase`] all of them. A count left over
    /// once a flow is done (it failed before its commit) makes [`super::heal`] load the
    /// document again from state.
    pub(crate) unstored: HashMap<DocKey, usize>,
    /// Op-log rows begun in this session and not ended. A row left over once a flow is
    /// done (its closing commit failed) is recovered by [`super::heal`] as at open.
    pub(crate) open_ops: BTreeMap<i64, FileOp>,
    /// Warnings raised under the lock where no vault handle is at hand; the next heal
    /// sends them.
    pub(crate) warnings: Vec<Error>,
    /// Notes whose stored document could not be loaded, warned about once.
    pub(crate) unreadable: BTreeSet<FileId>,
    /// Notes whose flush failed, warned about once until a flush succeeds.
    pub(crate) flush_failing: BTreeSet<FileId>,
    /// The view the last events were sent for: the next after-change step diffs against
    /// it, so a step that fails half way loses no event. Its `files`, `folders` and
    /// `revived` are kept; it is updated for the ids in `unemitted` once their events are
    /// out.
    pub(crate) emitted: View,
    /// The ids whose view entries changed since the last events (P1-02f).
    pub(crate) unemitted: Delta,
    /// Notes whose document changed since the view's facts read it.
    pub(crate) facts_docs: BTreeSet<FileId>,
    /// What files following the view must look at.
    pub(crate) follow: Pending,
    /// The disk records by path, by key when storage ignores case.
    by_path: HashMap<String, FileId>,
    /// Files whose index rows may be stale: a note-document commit or a view change
    /// touched them (`vault::indexing`).
    pub(crate) index_pending: BTreeSet<FileId>,
    /// The first index build is done: pending files are applied at once from now on.
    pub(crate) index_built: bool,
    /// Stored remembered registers that did not decode were warned about.
    pub(crate) remembered_warned: bool,
    /// The agent's proposed edits: which are open, and which notes have any
    /// (docs/design/agent-tools.md).
    pub(crate) proposals: super::proposals::Track,
}

/// The probe a test-only check fires when an entry left out of the snapshot has a file or
/// a folder on this device ([`Model::check_left_out`]).
#[cfg(test)]
pub(crate) const LEFT_OUT_WITH_A_FILE: &str = "left out with a file or folder here";

fn not_found(id: FileId) -> Error {
    Error::NotFound {
        code: ErrorCode::File,
        target: Target::File(id),
    }
}

/// Builds a vault document from its stored base and tail, with the registers private state
/// remembers for it.
pub(crate) fn load_vault(
    env: &dyn Env,
    stored: Option<&StoredDoc>,
    remembered: &Remembered,
) -> Result<VaultDocState> {
    let updates: Vec<&[u8]> = stored.map_or_else(Vec::new, |s| {
        core::iter::once(s.base.as_slice())
            .chain(s.tail.iter().map(|(_, d)| d.as_slice()))
            .collect()
    });
    let doc = client::load(env, "vault", updates)?;
    let vd = VaultDoc::new(&doc);
    let (snapshot, remembered) = vd.snapshot_remembering(&doc.transact(), &|entry, field| {
        remembered.get(&(entry, field)).cloned()
    });
    let touched = Arc::new(Mutex::new(Touched::default()));
    vd.observe(&touched);
    Ok(VaultDocState {
        doc,
        vd,
        snapshot,
        remembered,
        view: View::default(),
        inc: Inc::default(),
        index: ViewIndex::default(),
        touched,
    })
}

/// The registers private state remembers, from their stored bytes, and whether some did
/// not decode. Those are left out, and warned about once, as `corrupt`; open writes the
/// row again without them.
pub(crate) fn decode_remembered(track: &mut Tracking, bytes: &[u8]) -> (Remembered, bool) {
    let (remembered, bad) = vaultdoc::remembered_of(bytes);
    if bad && !track.remembered_warned {
        track.remembered_warned = true;
        track.warnings.push(Error::Corrupt {
            code: ErrorCode::PathMap,
            target: Target::None,
            source: None,
        });
    }
    (remembered, bad)
}

impl Model {
    /// The entry an id a caller gave stands for before twin groups: a local alias's
    /// target, or the id itself. One step: a vault is joined once, and an alias's target
    /// is a shared id, never aliased itself.
    pub(crate) fn unalias(&self, id: FileId) -> FileId {
        self.aliases.get(&id).copied().unwrap_or(id)
    }

    /// The visible entry an id a caller gave answers for: its alias first, then that
    /// entry's twin group (E17).
    pub(crate) fn resolve(&self, id: FileId) -> FileId {
        self.vault.view.resolve(self.unalias(id))
    }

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
        self.mark(DocKey::Note(id));
        Ok((
            value,
            Some(Commit {
                doc: DocKey::Note(id),
                update,
                source,
                first_text,
                remembered: None,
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
        // Marked before the apply: an apply that fails half way leaves the document changed.
        *self.track.unstored.entry(DocKey::Note(id)).or_default() += 1;
        let note = self.notes.get_mut(&id).expect("loaded");
        let integrated = {
            let mut txn = note.doc.transact_mut_with(source.tag());
            txn.apply_update(decoded).map_err(corrupt)?;
            txn.encode_update_v1()
        };
        let pending = note.doc.transact().has_missing_updates();
        if integrated == EMPTY_UPDATE && !pending && note.doc.transact().state_vector() == sv {
            self.unmark(DocKey::Note(id));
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
            remembered: None,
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
        let remembered = self.read_vault();
        if update != EMPTY_UPDATE {
            self.mark(DocKey::Vault);
        }
        (update != EMPTY_UPDATE).then_some(Commit {
            doc: DocKey::Vault,
            update,
            source,
            first_text: None,
            remembered,
            session: None,
        })
    }

    /// Applies a received update to the vault document.
    pub(crate) fn receive_vault(&mut self, update: &[u8]) -> Result<Commit> {
        let decoded = Update::decode_v1(update).map_err(corrupt)?;
        self.mark(DocKey::Vault);
        {
            let mut txn = self.vault.doc.transact_mut_with(Source::Received.tag());
            txn.apply_update(decoded).map_err(corrupt)?;
        }
        let remembered = self.read_vault();
        Ok(Commit {
            doc: DocKey::Vault,
            update: update.to_vec(),
            source: Source::Received,
            first_text: None,
            remembered,
            session: None,
        })
    }

    /// Reads the vault document's snapshot again after a change. An absent `name` or
    /// `parent` reads as the register this device read last for it: the one it remembers,
    /// else the one in the previous snapshot (the note's "Absent registers", P1-02p).
    /// Returns the remembered registers' bytes when they changed, for the change's commit:
    /// they are stored with the update that changed them, or with none.
    ///
    /// Only the entries the change touched are read again (P1-02f); in debug and test
    /// builds the whole read checks them.
    fn read_vault(&mut self) -> Option<Vec<u8>> {
        let touched = core::mem::take(
            &mut *self
                .vault
                .touched
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let vault = &mut self.vault;
        let whole = incview::checks().then(|| {
            let last = |entry, field| {
                vault
                    .remembered
                    .get(&(entry, field))
                    .cloned()
                    .or_else(|| vault.snapshot.register_any(entry, field))
            };
            vault.vd.snapshot_remembering(&vault.doc.transact(), &last)
        });
        let before = vault.remembered.clone();
        let (files, folders) = vault.vd.read_entries(
            &vault.doc.transact(),
            &mut vault.snapshot,
            &mut vault.remembered,
            &touched,
        );
        if let Some((snapshot, remembered)) = whole {
            incview::check_snapshot(&vault.snapshot, &snapshot);
            assert!(
                vault.remembered == remembered,
                "the remembered registers differ from a whole read"
            );
        }
        vault.inc.absorb(&vault.snapshot, &files, &folders);
        self.track.follow.files.extend(files);
        self.track.follow.folders.extend(folders);
        let changed = self.vault.remembered != before;
        #[cfg(test)]
        self.check_left_out();
        changed.then(|| vaultdoc::remembered_bytes(&self.vault.remembered))
    }

    /// Tests only: an entry left out of the snapshot with nothing remembered never showed
    /// here, so this device has no file at a path for it, nor a folder (the advisor's B1).
    /// The random runs fail a run that meets one.
    #[cfg(test)]
    pub(crate) fn check_left_out(&self) {
        use crate::model::vaultdoc::Entry;
        use crate::vault::testkit::probe;
        for entry in &self.vault.snapshot.left_out {
            probe("absent name or parent, nothing remembered");
            match entry {
                Entry::File(id) => {
                    if self.files.get(id).is_some_and(|r| r.path.is_some()) {
                        probe(LEFT_OUT_WITH_A_FILE);
                    }
                }
                Entry::Folder(id) => {
                    if self.folders.contains_key(id) {
                        probe(LEFT_OUT_WITH_A_FILE);
                    }
                }
            }
        }
    }

    /// A note's state vector, from its loaded document or its stored updates.
    pub(crate) async fn note_sv(&mut self, id: FileId) -> Result<StateVector> {
        Ok(self.note(id).await?.doc.transact().state_vector())
    }

    /// Counts a change made to `doc` in memory and not committed yet.
    fn mark(&mut self, doc: DocKey) {
        *self.track.unstored.entry(doc).or_default() += 1;
    }

    fn unmark(&mut self, doc: DocKey) {
        if let Some(n) = self.track.unstored.get_mut(&doc) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.track.unstored.remove(&doc);
            }
        }
    }

    /// Runs `rows` in one state transaction and mirrors them in memory. On failure the
    /// documents they touched are dropped from memory (the next use loads them from
    /// state), their listeners hear `Reloaded`, and the vault document is loaded again.
    ///
    /// A commit that would store a change on top of an earlier one that was made in memory
    /// and never committed is refused (`internal`/`bug`), with the same reload: stored, it
    /// would leave a gap in the document's clock that hides every later change after a
    /// restart. [`super::heal`] keeps this from happening; the check is the net under it.
    pub(crate) async fn commit(&mut self, mut rows: Vec<Row>) -> Result<Done> {
        self.release_paths(&mut rows);
        let mut counts: HashMap<DocKey, usize> = HashMap::new();
        let mut touched: Vec<DocKey> = Vec::new();
        let mut rebased: Vec<DocKey> = Vec::new();
        for row in &rows {
            let doc = match row {
                Row::Commit(c) => {
                    *counts.entry(c.doc).or_default() += 1;
                    c.doc
                }
                Row::Rebase { doc, .. } => {
                    rebased.push(*doc);
                    *doc
                }
                Row::EnsureDoc { doc, .. } | Row::ReplaceDoc { doc, .. } => *doc,
                Row::RekeyDoc { to, .. } => DocKey::Note(*to),
                Row::DropDoc(id) => DocKey::Note(*id),
                _ => continue,
            };
            if !touched.contains(&doc) {
                touched.push(doc);
            }
        }
        let orphaned = counts.iter().any(|(doc, n)| {
            !rebased.contains(doc) && self.track.unstored.get(doc).is_some_and(|left| left > n)
        });
        if orphaned {
            self.reload(&touched).await;
            return Err(Error::Internal {
                code: ErrorCode::Bug,
                source: None,
            });
        }
        let begun: Vec<FileOp> = rows
            .iter()
            .filter_map(|r| match r {
                Row::OpBegin(op) => Some(op.clone()),
                _ => None,
            })
            .collect();
        let ended: Vec<i64> = rows
            .iter()
            .filter_map(|r| match r {
                Row::OpEnd(seq) => Some(*seq),
                _ => None,
            })
            .collect();
        let mirror: Vec<Mirror> = rows.iter().map(Mirror::of).collect();
        let proposals: Vec<_> = rows
            .iter()
            .filter_map(super::proposals::Change::of)
            .collect();
        self.mark_for_index(&touched);
        let signals = note_signals(&rows);
        let result = self.state.write(move |tx| persist::run(tx, rows)).await;
        let done = match result {
            Ok(done) => done,
            Err(error) => {
                self.reload(&touched).await;
                return Err(error);
            }
        };
        for (doc, n) in counts {
            for _ in 0..n {
                self.unmark(doc);
            }
        }
        for doc in rebased {
            self.track.unstored.remove(&doc);
        }
        for (seq, op) in done.ops.iter().zip(begun) {
            self.track.open_ops.insert(*seq, op);
        }
        for seq in ended {
            self.track.open_ops.remove(&seq);
        }
        let mut tails = done.tail.iter();
        for m in mirror {
            self.mirror(m, &mut tails);
        }
        for (id, record) in &done.written {
            self.put_record(*id, record.clone());
        }
        for change in proposals {
            self.track.proposals.mirror(change);
        }
        for (id, signal) in signals {
            self.signal(id, &signal);
        }
        Ok(done)
    }

    /// When storage ignores case, a record whose path has the key of a path another
    /// record is put at is dropped in the same transaction (`dm_file.path` is unique only
    /// by exact spelling).
    fn release_paths(&self, rows: &mut Vec<Row>) {
        if self.case != CaseMode::Key {
            return;
        }
        let mut out = Vec::with_capacity(rows.len());
        for row in rows.drain(..) {
            if let Row::PutFile(id, record) = &row
                && let Some(path) = &record.path
                && let Some(other) = self.record_at(path)
                && other != *id
            {
                out.push(Row::DeleteFile(other));
            }
            out.push(row);
        }
        *rows = out;
    }

    /// Loads again every document changed in memory and not committed: what a flow left
    /// when it failed between a change and its commit.
    pub(crate) async fn reload_unstored(&mut self) {
        if self.track.unstored.is_empty() {
            return;
        }
        let docs: Vec<DocKey> = self.track.unstored.keys().copied().collect();
        self.reload(&docs).await;
    }

    /// Marks the notes whose documents `touched` names as pending for the index.
    fn mark_for_index(&mut self, touched: &[DocKey]) {
        for doc in touched {
            if let DocKey::Note(id) = doc {
                self.track.index_pending.insert(*id);
                // Its edits past a delete are read again (P1-02f).
                self.track.facts_docs.insert(*id);
            }
        }
    }

    /// Drops the notes among `docs` from memory (their listeners hear `Reloaded`) and
    /// loads the vault document again. A vault document that cannot be loaded leaves
    /// memory ahead of private state: the vault turns read-only, with a warning.
    async fn reload(&mut self, docs: &[DocKey]) {
        self.mark_for_index(docs);
        for doc in docs {
            match doc {
                DocKey::Note(id) => {
                    self.track.unstored.remove(doc);
                    if let Some(note) = self.notes.remove(id) {
                        let lineage = note.lineage;
                        self.signal(*id, &NoteSignal::Reloaded { lineage });
                    }
                }
                DocKey::Vault => {
                    // The document and its remembered registers in one read: one view of
                    // state.
                    let loaded = self
                        .state
                        .read(|conn| {
                            Ok::<_, Error>((
                                persist::load_doc(conn, DocKey::Vault)?,
                                persist::load_remembered(conn)?,
                            ))
                        })
                        .await
                        .and_then(|(stored, bytes)| {
                            let (remembered, _) = decode_remembered(&mut self.track, &bytes);
                            load_vault(&*self.env, stored.as_ref(), &remembered)
                        });
                    match loaded {
                        Ok(mut vault) => {
                            vault.view = core::mem::take(&mut self.vault.view);
                            vault.index = core::mem::take(&mut self.vault.index);
                            self.vault = vault;
                            self.track.unstored.remove(doc);
                            #[cfg(test)]
                            self.check_left_out();
                        }
                        Err(error) => {
                            if !self.read_only {
                                self.read_only = true;
                                self.track.warnings.push(error);
                            }
                        }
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

    /// `path` as this device's storage tells paths apart: by key when it ignores case.
    pub(crate) fn path_key(&self, path: &VaultPath) -> String {
        match self.case {
            CaseMode::Exact => path.as_str().to_owned(),
            CaseMode::Key => path.key().as_str().to_owned(),
        }
    }

    /// The entry whose disk record is at `path`: by key when storage ignores case.
    pub(crate) fn record_at(&self, path: &VaultPath) -> Option<FileId> {
        self.track
            .by_path
            .get(&self.path_key(path))
            .copied()
            .filter(|id| {
                self.files
                    .get(id)
                    .and_then(|r| r.path.as_ref())
                    .is_some_and(|p| self.path_key(p) == self.path_key(path))
            })
    }

    /// Builds the path index of the records loaded at open.
    pub(crate) fn index_records(&mut self) {
        let index: HashMap<String, FileId> = self
            .files
            .iter()
            .filter_map(|(id, r)| Some((self.path_key(r.path.as_ref()?), *id)))
            .collect();
        self.track.by_path = index;
    }

    fn unindex(&mut self, id: FileId) {
        let key = self
            .files
            .get(&id)
            .and_then(|r| r.path.as_ref())
            .map(|p| self.path_key(p));
        if let Some(key) = key
            && self.track.by_path.get(&key) == Some(&id)
        {
            self.track.by_path.remove(&key);
        }
    }

    /// Puts a record; another record at the same path (by key when storage ignores case)
    /// is dropped, and the note's envelope hint goes with the old record.
    fn put_record(&mut self, id: FileId, record: DiskRecord) {
        self.unindex(id);
        self.track.follow.files.insert(id);
        if let Some(path) = &record.path {
            let key = self.path_key(path);
            if let Some(other) = self.track.by_path.insert(key, id)
                && other != id
            {
                self.files.remove(&other);
                self.track.follow.files.insert(other);
            }
        }
        self.hints.remove(&id);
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
                self.track.follow.files.insert(id);
                self.track.facts_docs.insert(id);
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
                self.unindex(id);
                self.files.remove(&id);
                self.track.follow.files.insert(id);
            }
            Mirror::Folder(id, Some(path)) => {
                self.folders.insert(id, path);
                self.track.follow.folders.insert(id);
            }
            Mirror::Folder(id, None) => {
                self.folders.remove(&id);
                self.track.follow.folders.insert(id);
            }
            Mirror::Attached(attached) => self.attached = attached,
            Mirror::Replace(id, dirty) => {
                self.notes.remove(&id);
                self.stored.insert(id);
                self.track.follow.files.insert(id);
                self.track.facts_docs.insert(id);
                if dirty {
                    self.dirty.insert(id);
                } else {
                    self.dirty.remove(&id);
                }
            }
            Mirror::Rekey(from, to) => {
                self.track.follow.files.extend([from, to]);
                self.track.facts_docs.extend([from, to]);
                // Loaded again from state on first use, with whatever rows follow.
                self.notes.remove(&from);
                self.notes.remove(&to);
                if self.stored.remove(&from) {
                    self.stored.insert(to);
                }
                if self.dirty.remove(&from) {
                    self.dirty.insert(to);
                }
                // The same document under its new key: its sessions keep listening.
                if let Some(list) = self.listeners.remove(&from) {
                    self.listeners.entry(to).or_default().extend(list);
                }
            }
            Mirror::Drop(id) => {
                self.track.follow.files.insert(id);
                self.track.facts_docs.insert(id);
                self.notes.remove(&id);
                self.stored.remove(&id);
                self.dirty.remove(&id);
            }
            Mirror::Alias(old, new) => {
                self.aliases.insert(old, new);
            }
            Mirror::Journal(change) => self.journal.mirror(change),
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
    /// A note document replaced (the join); whether its tail is not empty.
    Replace(FileId, bool),
    Rekey(FileId, FileId),
    Drop(FileId),
    Alias(FileId, FileId),
    Journal(Change),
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
            Row::ReplaceDoc {
                doc: DocKey::Note(id),
                tail,
                ..
            } => Self::Replace(*id, !tail.is_empty()),
            Row::RekeyDoc { from, to } => Self::Rekey(*from, *to),
            Row::DropDoc(id) => Self::Drop(*id),
            Row::PutAlias(old, new) => Self::Alias(*old, *new),
            Row::PutJournal(key, bytes) => Self::Journal(Change::Put(key.clone(), bytes.clone())),
            Row::DropJournal(key) => Self::Journal(Change::Drop(key.clone())),
            Row::ClearJournal => Self::Journal(Change::Clear),
            Row::ReplaceDoc { .. }
            | Row::JoinCopies(_)
            | Row::AckJoin
            | Row::SetRemembered(_)
            | Row::EnsureDoc { .. }
            | Row::SetCandidate { .. }
            | Row::OpBegin(_)
            | Row::OpEnd(_)
            | Row::PutProposal(_)
            | Row::ProposalStates { .. }
            | Row::PurgeProposals(_)
            | Row::PruneProposals(_)
            | Row::RekeyProposals(..)
            | Row::WriteFile { .. } => Self::None,
        }
    }
}

/// The signals a commit sends to the sessions of the notes it changes.
fn note_signals(rows: &[Row]) -> Vec<(FileId, NoteSignal)> {
    rows.iter()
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
        .collect()
}
