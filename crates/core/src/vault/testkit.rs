//! The harness the document model's tests run on: devices on one [`ManualEnv`] clock,
//! each with its files and its private state, exchanging updates through the replica
//! seam. Crate-internal, since it drives the seams other rows will call.

#![cfg_attr(
    target_family = "wasm",
    allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
)]

use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use yrs::updates::decoder::Decode;
use yrs::{ReadTxn, StateVector, Text, Transact, Update};

use super::replica::SyncItem;
use super::{Vault, VaultConfig};
use crate::api::{Event, FileId, VaultOptions, VaultPath};
use crate::env::ManualEnv;
use crate::model::TEXT_ROOT;
use crate::model::client::{fresh_client, full_state, new_doc};
use crate::storage::{
    CrashPoint, MemoryOptions, MemoryStorage, SqliteVault, StateStore, Storage, WriteCondition,
};

/// Where a device keeps its files.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Backend {
    /// `MemoryStorage` and `StateStore::memory`: the op-log path.
    Memory,
    /// `SqliteVault::memory` through `from_sqlite`: the colocated path.
    Colocated,
}

pub(crate) struct Device {
    pub(crate) env: Arc<ManualEnv>,
    pub(crate) memory: Option<MemoryStorage>,
    sqlite: Option<SqliteVault>,
    pub(crate) state: StateStore,
    pub(crate) vault: Vault,
    pub(crate) crash: CrashPoint,
    options: VaultOptions,
}

thread_local! {
    static PROBES: core::cell::RefCell<BTreeMap<&'static str, u64>> =
        const { core::cell::RefCell::new(BTreeMap::new()) };
}

/// Counts a rare path the random runs must reach (their statistics); tests only.
pub(crate) fn probe(what: &'static str) {
    PROBES.with(|p| *p.borrow_mut().entry(what).or_default() += 1);
}

/// The counts since the last call, on this thread.
pub(crate) fn probes() -> BTreeMap<&'static str, u64> {
    PROBES.with(|p| core::mem::take(&mut *p.borrow_mut()))
}

/// Rounds a future may take before a test calls it stuck.
const ROUNDS: usize = 100_000;

/// Runs `future` to its end, driving the tasks.
pub(crate) fn run<F: core::future::Future>(env: &ManualEnv, future: F) -> F::Output {
    env.run_until(future, ROUNDS).expect("the future finished")
}

/// Lets every timer fire and every task finish: debounced flushes, repairs, scans.
pub(crate) fn settle(env: &ManualEnv) {
    for _ in 0..400 {
        let mut left = 0;
        for _ in 0..50 {
            left = env.run_pending();
            if left == 0 {
                break;
            }
        }
        if left == 0 {
            return;
        }
        env.advance(Duration::from_millis(50));
    }
    panic!("tasks still running after settling");
}

impl Device {
    pub(crate) fn new(env: &Arc<ManualEnv>, backend: Backend) -> Self {
        Self::with(
            env,
            backend,
            MemoryOptions::default(),
            VaultOptions::default(),
        )
    }

    pub(crate) fn with(
        env: &Arc<ManualEnv>,
        backend: Backend,
        memory: MemoryOptions,
        options: VaultOptions,
    ) -> Self {
        let crash = CrashPoint::new();
        let (memory, sqlite, state) = match backend {
            Backend::Memory => {
                let files = MemoryStorage::new(env.clone(), memory);
                let state = StateStore::memory(env.clone()).expect("state");
                (Some(files), None, state)
            }
            Backend::Colocated => {
                let vault = SqliteVault::memory(env.clone()).expect("sqlite");
                let state = vault.state.clone();
                (None, Some(vault), state)
            }
        };
        let vault = Self::open_vault(env, memory.as_ref(), sqlite.as_ref(), &state, &options);
        let device = Self {
            env: Arc::clone(env),
            memory,
            sqlite,
            state,
            vault,
            crash,
            options,
        };
        device.settle();
        device
    }

    fn open_vault(
        env: &Arc<ManualEnv>,
        memory: Option<&MemoryStorage>,
        sqlite: Option<&SqliteVault>,
        state: &StateStore,
        options: &VaultOptions,
    ) -> Vault {
        let config = match (memory, sqlite) {
            (Some(files), _) => {
                VaultConfig::new(Arc::new(files.reopen()), state.clone(), env.clone())
            }
            (None, Some(vault)) => VaultConfig::from_sqlite(vault.clone(), env.clone()),
            (None, None) => unreachable!(),
        }
        .with_options(options.clone());
        run(env, Vault::open(config)).expect("open")
    }

    pub(crate) fn run<F: core::future::Future>(&self, future: F) -> F::Output {
        run(&self.env, future)
    }

    pub(crate) fn settle(&self) {
        settle(&self.env);
    }

    /// The database of a `Colocated` device.
    pub(crate) fn sqlite(&self) -> Option<&SqliteVault> {
        self.sqlite.as_ref()
    }

    /// The vault's files, as the core sees them.
    pub(crate) fn files(&self) -> Arc<dyn Storage> {
        Arc::clone(&self.vault.inner().config.files)
    }

    /// A handle for changes made outside the app.
    pub(crate) fn outside(&self) -> Arc<dyn Storage> {
        match &self.memory {
            Some(files) => Arc::new(files.outside()),
            None => self.files(),
        }
    }

    pub(crate) fn path(s: &str) -> VaultPath {
        VaultPath::new(s).expect("path")
    }

    /// The bytes at `path`, if any.
    pub(crate) fn bytes(&self, path: &str) -> Option<Vec<u8>> {
        self.run(self.files().read(&Self::path(path))).ok()
    }

    /// The text at `path`, if any.
    pub(crate) fn file(&self, path: &str) -> Option<String> {
        self.bytes(path)
            .map(|b| String::from_utf8(b).expect("utf-8"))
    }

    /// Writes `path` from outside the app.
    pub(crate) fn write_outside(&self, path: &str, bytes: &[u8]) {
        self.env.advance(Duration::from_millis(1));
        let files = self.outside();
        let path = Self::path(path);
        if let Some(parent) = path.parent() {
            self.run(files.create_dir_all(&parent)).expect("mkdir");
        }
        self.run(files.write(&path, bytes.to_vec(), WriteCondition::Any))
            .expect("outside write");
    }

    /// Removes `path` from outside the app.
    pub(crate) fn remove_outside(&self, path: &str) {
        self.run(self.outside().remove_file(&Self::path(path)))
            .expect("outside remove");
    }

    pub(crate) fn id(&self, path: &str) -> FileId {
        self.run(self.vault.id_for_path(&Self::path(path)))
            .expect("id_for_path")
            .unwrap_or_else(|| panic!("no entry at {path}"))
    }

    pub(crate) fn text(&self, id: FileId) -> String {
        self.run(self.vault.read_text(id)).expect("read_text")
    }

    /// A note's text as the model holds it: no outside change is merged first, so a check
    /// sees what the flows left (`text` goes through `read_text`, which merges).
    pub(crate) fn doc_text(&self, id: FileId) -> String {
        self.run(async {
            let mut m = self.vault.inner().model.lock().await;
            let target = super::ops::resolve_for_doc(&m, id);
            crate::model::client::text_of(&m.note(target).await.expect("note").doc)
        })
    }

    /// Opens the vault again on the same files and state without letting its tasks run:
    /// the scan is spawned and has not started.
    pub(crate) fn reopen_unsettled(&mut self) {
        self.vault.kill();
        self.vault = Self::open_vault(
            &self.env,
            self.memory.as_ref(),
            self.sqlite.as_ref(),
            &self.state,
            &self.options,
        );
    }

    pub(crate) fn create(&self, path: &str, text: &str) -> FileId {
        self.run(self.vault.create_note(Self::path(path), text.to_owned()))
            .expect("create_note")
            .id
    }

    /// An editor's edit: a scratch document holding the note's state makes the change,
    /// and its update goes in through `apply_local_update`.
    pub(crate) fn edit(
        &self,
        id: FileId,
        f: impl FnOnce(&yrs::TextRef, &mut yrs::TransactionMut<'_>),
    ) {
        self.try_edit(id, |t, txn| {
            f(t, txn);
            true
        })
        .expect("apply_local_update");
    }

    /// [`Device::edit`] that reports failures. `f` returns whether it changed anything;
    /// when it did not, nothing is sent. Returns the note whose document the edit went
    /// to, when one was sent.
    pub(crate) fn try_edit(
        &self,
        id: FileId,
        f: impl FnOnce(&yrs::TextRef, &mut yrs::TransactionMut<'_>) -> bool,
    ) -> crate::error::Result<Option<FileId>> {
        // The editor holds what was committed: the model is healed first, as any flow is.
        let (target, state, sv) = self.run(async {
            let mut m = self.vault.inner().lock_model().await;
            let target = super::ops::resolve_for_doc(&m, id);
            let note = m.note(target).await?;
            Ok::<_, crate::error::Error>((
                target,
                full_state(&note.doc),
                note.doc.transact().state_vector(),
            ))
        })?;
        let doc = new_doc("editor", fresh_client(&*self.env, &sv));
        {
            let mut txn = doc.transact_mut();
            txn.apply_update(Update::decode_v1(&state).expect("state"))
                .expect("apply");
        }
        let before: StateVector = doc.transact().state_vector();
        let text = doc.get_or_insert_text(TEXT_ROOT);
        let changed = {
            let mut txn = doc.transact_mut();
            f(&text, &mut txn)
        };
        if !changed {
            return Ok(None);
        }
        let update = doc.transact().encode_diff_v1(&before);
        self.run(self.vault.apply_local_update(id, update))?;
        Ok(Some(target))
    }

    /// Inserts `s` at UTF-16 `index`.
    pub(crate) fn insert(&self, id: FileId, index: u32, s: &str) {
        self.edit(id, |t, txn| t.insert(txn, index, s));
    }

    /// Appends `s`.
    pub(crate) fn append(&self, id: FileId, s: &str) {
        self.edit(id, |t, txn| {
            let len = t.len(txn);
            t.insert(txn, len, s);
        });
    }

    /// [`Self::restart`] with other options, such as a read-only vault.
    pub(crate) fn restart_with(&mut self, options: VaultOptions) {
        self.options = options;
        self.restart();
    }

    /// Kills the vault as a crash would and opens it again on the same files and state.
    /// When it had not crashed and memory was not ahead of state, the registers it
    /// remembers are what the restart reads back (the advisor's N5 on P1-02p).
    pub(crate) fn restart(&mut self) {
        if !self.crash.crashed()
            && let Some((memory, read_back)) = self.remembered_read_back()
        {
            assert_eq!(
                memory, read_back,
                "a restart reads back the registers memory remembers"
            );
        }
        self.vault.kill();
        self.crash.clear();
        if let Some(files) = &self.memory {
            files.crash_point(None);
        }
        self.state.clear_faults();
        self.vault = Self::open_vault(
            &self.env,
            self.memory.as_ref(),
            self.sqlite.as_ref(),
            &self.state,
            &self.options,
        );
        self.settle();
    }

    /// Makes the stores usable again after a crash, for checks and outside changes; the
    /// vault itself stays dead until [`Device::restart`].
    pub(crate) fn revive(&self) {
        if let Some(files) = &self.memory {
            files.crash_point(None);
        }
        self.state.clear_faults();
    }

    /// After `n` more changing calls on the files or the state, both fail as if the
    /// process had died.
    pub(crate) fn crash_after(&self, n: usize) {
        if let Some(files) = &self.memory {
            files.crash_point(Some(self.crash.clone()));
        }
        self.state.crash_point(Some(self.crash.clone()));
        self.crash.crash_after(n);
    }

    /// Every event sent to a new subscription while `f` runs (and the device settles).
    pub(crate) fn events(&self, f: impl FnOnce(&Self)) -> Vec<Event> {
        let sub = self.vault.subscribe();
        f(self);
        self.settle();
        let mut out = Vec::new();
        while let Some(Some(event)) = self.env.run_until(sub.next(), 1) {
            out.push(event);
        }
        out
    }

    /// The registers this device remembers (P1-02p): in memory, and as private state keeps
    /// them.
    pub(crate) fn remembered(
        &self,
    ) -> (
        crate::model::vaultdoc::Remembered,
        crate::model::vaultdoc::Remembered,
    ) {
        self.run(async {
            let m = self.vault.inner().model.lock().await;
            let bytes = self
                .state
                .read(super::persist::load_remembered)
                .await
                .expect("load_remembered");
            let (stored, bad) = crate::model::vaultdoc::remembered_of(&bytes);
            assert!(!bad, "the stored remembered registers decode");
            (m.vault.remembered.clone(), stored)
        })
    }

    /// The registers memory remembers, and those a restart would read back: the stored
    /// vault document read with the stored registers. Polled once, so that no task runs
    /// and the run's schedule stays as it was. `None` while a flow holds the model, while
    /// the vault document has changes in memory not stored yet, or when the read is not
    /// done at once.
    fn remembered_read_back(
        &self,
    ) -> Option<(
        crate::model::vaultdoc::Remembered,
        crate::model::vaultdoc::Remembered,
    )> {
        let read = async {
            let m = self.vault.inner().model.try_lock()?;
            if m.track
                .unstored
                .contains_key(&super::persist::DocKey::Vault)
            {
                return None;
            }
            let (stored, bytes) = self
                .state
                .read(|conn| {
                    Ok::<_, crate::error::Error>((
                        super::persist::load_doc(conn, super::persist::DocKey::Vault)?,
                        super::persist::load_remembered(conn)?,
                    ))
                })
                .await
                .ok()?;
            let (remembered, _) = crate::model::vaultdoc::remembered_of(&bytes);
            // An env of its own: loading draws a client id, and the run's random draws
            // stay as they were.
            let env = ManualEnv::new(0);
            let read_back = super::model::load_vault(&env, stored.as_ref(), &remembered).ok()?;
            Some((m.vault.remembered.clone(), read_back.remembered))
        };
        let mut read = core::pin::pin!(read);
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        match core::future::Future::poll(read.as_mut(), &mut cx) {
            core::task::Poll::Ready(out) => out,
            core::task::Poll::Pending => None,
        }
    }

    /// Visible file paths by id.
    pub(crate) fn view(&self) -> BTreeMap<FileId, String> {
        self.run(async {
            let m = self.vault.inner().model.lock().await;
            m.vault
                .view
                .files
                .iter()
                .map(|(id, p)| (*id, p.as_str().to_owned()))
                .collect()
        })
    }

    /// Visible folder paths.
    pub(crate) fn folders(&self) -> BTreeSet<String> {
        self.run(async {
            let m = self.vault.inner().model.lock().await;
            m.vault
                .view
                .folders
                .values()
                .map(|p| p.as_str().to_owned())
                .collect()
        })
    }

    /// Every folder on storage that is not hidden.
    pub(crate) fn dirs(&self) -> BTreeSet<String> {
        self.run(self.files().list(None, true))
            .expect("list")
            .into_iter()
            .filter(|e| e.stat.kind == crate::storage::EntryKind::Dir && !e.path.is_hidden())
            .map(|e| e.path.as_str().to_owned())
            .collect()
    }

    /// Every file on storage (hidden ones included), with its bytes.
    pub(crate) fn tree(&self) -> BTreeMap<String, Vec<u8>> {
        let entries = self.run(self.files().list(None, true)).expect("list");
        let mut out = BTreeMap::new();
        for entry in entries {
            if entry.stat.kind == crate::storage::EntryKind::File {
                let bytes = self.run(self.files().read(&entry.path)).expect("read");
                out.insert(entry.path.as_str().to_owned(), bytes);
            }
        }
        out
    }

    /// The text of every note document in private state: tombstones and merged twins
    /// included.
    pub(crate) fn doc_texts(&self) -> crate::error::Result<BTreeMap<FileId, String>> {
        self.run(async {
            let mut m = self.vault.inner().model.lock().await;
            let ids: Vec<FileId> = m.stored.iter().copied().collect();
            let mut out = BTreeMap::new();
            for id in ids {
                let note = m.note(id).await?;
                out.insert(id, crate::model::client::text_of(&note.doc));
            }
            Ok(out)
        })
    }

    /// The entry whose file this device keeps at `path` (its disk record), if any.
    pub(crate) fn disk_id(&self, path: &str) -> Option<FileId> {
        let path = Self::path(path);
        self.run(async {
            let m = self.vault.inner().model.lock().await;
            m.files
                .iter()
                .find(|(_, r)| r.path.as_ref() == Some(&path))
                .map(|(id, _)| *id)
        })
    }

    /// Visible entries the mass-delete guard holds with no file here (`dm_file.path`
    /// NULL, not in the trash), by their view path.
    pub(crate) fn held(&self) -> BTreeMap<String, FileId> {
        self.run(async {
            let m = self.vault.inner().model.lock().await;
            m.files
                .iter()
                .filter(|(_, r)| r.path.is_none() && r.trash_path.is_none())
                .filter_map(|(id, _)| {
                    let path = m.vault.view.files.get(id)?;
                    Some((path.as_str().to_owned(), *id))
                })
                .collect()
        })
    }

    /// The vault document as plain Rust, and the view computed from it.
    pub(crate) fn snapshot(&self) -> (crate::model::vaultdoc::Snapshot, crate::model::view::View) {
        self.run(async {
            let m = self.vault.inner().model.lock().await;
            (m.vault.snapshot.clone(), m.vault.view.clone())
        })
    }

    /// Whether the files are a `MemoryStorage` (they can be changed from outside).
    pub(crate) fn has_outside(&self) -> bool {
        self.memory.is_some()
    }

    /// The state's op-log rows.
    pub(crate) fn op_rows(&self) -> i64 {
        self.run(self.state.read(super::persist::op_count))
            .expect("op_count")
    }

    pub(crate) fn first_text(&self, id: FileId) -> Option<String> {
        self.run(
            self.state
                .read(move |conn| super::persist::first_text(conn, id)),
        )
        .expect("first_text")
        .map(|b| String::from_utf8(b).expect("utf-8"))
    }
}

impl Device {
    /// Writes `path` from outside the app and scans: a file imported while offline.
    pub(crate) fn import(&self, path: &str, bytes: &[u8]) {
        self.write_outside(path, bytes);
        self.run(self.vault.rescan()).expect("rescan");
        self.settle();
    }

    /// Everything this replica holds, as a first download brings it.
    pub(crate) fn everything(&self) -> Vec<SyncItem> {
        let since = super::replica::ReplicaState {
            vault: vec![0],
            notes: BTreeMap::new(),
        };
        self.run(self.vault.export_since(since)).expect("export")
    }

    /// Attaches this provisional vault to the vault `creator` holds, as a joiner.
    pub(crate) fn try_join(
        &self,
        creator: &Device,
    ) -> crate::error::Result<super::join::JoinReport> {
        let items = creator.everything();
        let report = self.run(self.vault.attach_as_joiner(items));
        self.settle();
        report
    }

    pub(crate) fn join(&self, creator: &Device) -> super::join::JoinReport {
        self.try_join(creator).expect("attach_as_joiner")
    }

    /// Whether the vault is attached to sync.
    pub(crate) fn attached(&self) -> bool {
        self.run(async { self.vault.inner().model.lock().await.attached })
    }
}

/// Sends each device what the other lacks.
pub(crate) fn exchange(a: &Device, b: &Device) {
    send(a, b, false);
    send(b, a, false);
    a.settle();
}

/// Sends only the vault documents.
pub(crate) fn exchange_vault_only(a: &Device, b: &Device) {
    send(a, b, true);
    send(b, a, true);
    a.settle();
}

/// Sends what `from` holds that `to` lacks.
pub(crate) fn send(from: &Device, to: &Device, vault_only: bool) {
    try_send(from, to, vault_only).expect("apply_remote");
    to.settle();
}

/// Sends what `from` holds that `to` lacks, and returns what applying it gave.
pub(crate) fn try_send(from: &Device, to: &Device, vault_only: bool) -> crate::error::Result<()> {
    let since = to.run(to.vault.replica_state())?;
    let mut items = from.run(from.vault.export_since(since)).expect("export");
    if vault_only {
        items.retain(|i| matches!(i, SyncItem::Vault(_)));
    }
    to.run(to.vault.apply_remote(items))
}

/// The two devices hold the same view and texts (I1); no two visible siblings share a
/// key (I5); every id resolves (I6); no note holds `\r` (I7).
pub(crate) fn assert_converged(a: &Device, b: &Device) {
    let view = a.view();
    assert_eq!(view, b.view(), "the views differ");
    assert_eq!(a.folders(), b.folders(), "the folders differ");
    for d in [a, b] {
        let mut keys = BTreeSet::new();
        for path in d.view().values().cloned().chain(d.folders()) {
            let key = Device::path(&path).key().as_str().to_owned();
            assert!(keys.insert(key), "two siblings share the key of {path}");
        }
    }
    let snapshot = a.snapshot().0;
    for (id, path) in &view {
        // Attachments, and notes held as bytes, have no text.
        if !path.to_ascii_lowercase().ends_with(".md")
            || snapshot.files.get(id).is_some_and(|r| r.blob.is_some())
        {
            continue;
        }
        let ta = a.text(*id);
        let tb = b.text(*id);
        assert_eq!(ta, tb, "the texts of {path} differ");
        assert!(!ta.contains('\r'), "{path} holds a carriage return");
        assert_eq!(
            a.run(a.vault.entry(*id)).expect("entry").id,
            *id,
            "{path} resolves"
        );
    }
}
