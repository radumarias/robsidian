//! `MemoryStorage`: a tree in memory, always built. Every core test that is not about a
//! real backend runs on it.
//!
//! The tree is a map from each entry's lookup key (the path itself, or its NFC and
//! case-folded form on an insensitive flavour) to the entry, behind a `std::sync::Mutex`
//! that is never held across an `.await`. Each call does its work synchronously inside its
//! future, so every operation and every batch is atomic.

use core::time::Duration;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use unicode_normalization::UnicodeNormalization;

use super::{
    BatchError, BatchOp, BatchResult, DirEntry, EntryKind, FileHandle, FileIdentity, FileStat,
    FileWriter, OpenMode, Storage, StorageCaps, StorageError, StorageErrorKind, StorageEvent,
    Version, WriteCondition, check_lengths,
};
use crate::api::{Timestamp, VaultPath};
use crate::env::{BoxFuture, BoxStream, Env};

/// How a [`MemoryStorage`] behaves. Core tests run once per flavour that matters: like
/// the browser, like macOS, like Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a set of independent capability flags"
)]
pub struct MemoryOptions {
    /// `a.md` and `A.md` can both exist.
    pub case_sensitive: bool,
    /// The NFC and NFD spellings of a name are different files.
    pub normalization_sensitive: bool,
    /// [`Storage::watch`] returns a stream.
    pub watch: bool,
    /// Reported as `caps().external_writers`.
    pub external_writers: bool,
    /// Longest name of one segment, in UTF-8 bytes.
    pub max_name_bytes: u32,
    /// Longest vault-relative path, in UTF-8 bytes.
    pub max_path_bytes: u32,
}

impl Default for MemoryOptions {
    /// Like the browser: case- and normalization-sensitive, no watch, 255 and 1,024 bytes.
    fn default() -> Self {
        Self {
            case_sensitive: true,
            normalization_sensitive: true,
            watch: false,
            external_writers: false,
            max_name_bytes: 255,
            max_path_bytes: 1024,
        }
    }
}

/// A storage call, as [`MemoryStorage::ops`] logs it and the fault tools name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OpKind {
    /// [`Storage::stat`].
    Stat,
    /// [`Storage::read`].
    Read,
    /// [`Storage::read_range`].
    ReadRange,
    /// [`Storage::write`].
    Write,
    /// [`Storage::rename`].
    Rename,
    /// [`Storage::remove_file`].
    RemoveFile,
    /// [`Storage::remove_dir`].
    RemoveDir,
    /// [`Storage::create_dir_all`].
    CreateDirAll,
    /// [`Storage::list`].
    List,
    /// [`Storage::batch`].
    Batch,
    /// [`Storage::create_writer`].
    CreateWriter,
    /// [`FileWriter::commit`].
    CommitWriter,
    /// [`Storage::open_file`].
    OpenFile,
    /// A write through a [`FileHandle`]: `write_at` or `set_len`.
    HandleWrite,
}

impl OpKind {
    fn mutates(self) -> bool {
        matches!(
            self,
            Self::Write
                | Self::Rename
                | Self::RemoveFile
                | Self::RemoveDir
                | Self::CreateDirAll
                | Self::Batch
                | Self::CommitWriter
                | Self::HandleWrite
        )
    }
}

/// One logged call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpRecord {
    /// Which call.
    pub op: OpKind,
    /// Its path, when it has one (`from` for a rename).
    pub path: Option<VaultPath>,
    /// Whether it came through an [`outside`](MemoryStorage::outside) handle.
    pub outside: bool,
}

#[derive(Clone)]
enum Node {
    File(Vec<u8>),
    Dir,
}

#[derive(Clone)]
struct Entry {
    /// The stored spelling.
    path: VaultPath,
    node: Node,
    modified: Timestamp,
    version: u64,
    identity: u64,
}

impl Entry {
    fn stat(&self) -> FileStat {
        let (kind, size) = match &self.node {
            Node::File(data) => (EntryKind::File, data.len() as u64),
            Node::Dir => (EntryKind::Dir, 0),
        };
        FileStat {
            kind,
            size,
            modified: self.modified,
            version: Some(Version(self.version.to_le_bytes().into())),
            identity: Some(FileIdentity(self.identity.to_le_bytes().into())),
        }
    }

    fn is_dir(&self) -> bool {
        matches!(self.node, Node::Dir)
    }
}

/// The data, shared by every handle on it.
struct Tree {
    entries: BTreeMap<String, Entry>,
    counter: u64,
    watchers: Vec<async_channel::Sender<StorageEvent>>,
    tools: Tools,
}

#[derive(Default)]
struct Tools {
    ops: Vec<OpRecord>,
    fail_next: Vec<(OpKind, StorageErrorKind)>,
    fail_after: Option<(usize, StorageErrorKind)>,
    crash_after: Option<usize>,
    crashed: bool,
    #[cfg(any(test, feature = "test-util"))]
    crash_point: Option<super::CrashPoint>,
    latency: Vec<(OpKind, Duration)>,
}

struct Shared {
    options: MemoryOptions,
    tree: Mutex<Tree>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn err<T>(kind: StorageErrorKind) -> Result<T, StorageError> {
    Err(StorageError::new(kind))
}

/// A [`Storage`] in memory. See the module and `docs/design/storage.md`.
///
/// `modified` comes from [`Env::now`]; `version` and `identity` from one counter, so runs
/// under [`ManualEnv`](crate::env::ManualEnv) are deterministic. With the `test-util`
/// feature it has tools for tests: [`outside`](Self::outside),
/// [`fail_next`](Self::fail_next), [`fail_after`](Self::fail_after),
/// [`crash_after`](Self::crash_after), [`latency`](Self::latency) and [`ops`](Self::ops).
pub struct MemoryStorage {
    shared: Arc<Shared>,
    env: Arc<dyn Env>,
    closed: Arc<AtomicBool>,
    outside: bool,
}

impl MemoryStorage {
    /// An empty tree.
    #[must_use]
    pub fn new(env: Arc<dyn Env>, options: MemoryOptions) -> Self {
        Self {
            shared: Arc::new(Shared {
                options,
                tree: Mutex::new(Tree {
                    entries: BTreeMap::new(),
                    counter: 0,
                    watchers: Vec::new(),
                    tools: Tools::default(),
                }),
            }),
            env,
            closed: Arc::new(AtomicBool::new(false)),
            outside: false,
        }
    }

    /// An empty tree with another backend's flags: case and normalization sensitivity,
    /// watching, outside writers and length limits.
    #[must_use]
    pub fn like(env: Arc<dyn Env>, caps: StorageCaps) -> Self {
        Self::new(
            env,
            MemoryOptions {
                case_sensitive: caps.case_sensitive,
                normalization_sensitive: caps.normalization_sensitive,
                watch: caps.watch,
                external_writers: caps.external_writers,
                max_name_bytes: caps.max_name_bytes,
                max_path_bytes: caps.max_path_bytes,
            },
        )
    }

    /// A new handle on the same tree, standing in for a restart. Clears a
    /// [`crash_after`](Self::crash_after).
    #[must_use]
    pub fn reopen(&self) -> Self {
        let mut tree = lock(&self.shared.tree);
        tree.tools.crash_after = None;
        tree.tools.crashed = false;
        #[cfg(any(test, feature = "test-util"))]
        {
            tree.tools.crash_point = None;
        }
        drop(tree);
        Self {
            shared: Arc::clone(&self.shared),
            env: Arc::clone(&self.env),
            closed: Arc::new(AtomicBool::new(false)),
            outside: false,
        }
    }

    fn handle(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            env: Arc::clone(&self.env),
            closed: Arc::clone(&self.closed),
            outside: self.outside,
        }
    }

    /// The lookup key of a path: the path itself, or folded as the flavour says.
    fn key(&self, path: &str) -> String {
        let o = &self.shared.options;
        match (o.case_sensitive, o.normalization_sensitive) {
            (true, true) => path.to_owned(),
            (true, false) => path.nfc().collect(),
            (false, true) => path.chars().flat_map(char::to_lowercase).collect(),
            (false, false) => {
                let folded: String = path.nfc().flat_map(char::to_lowercase).collect();
                folded.nfc().collect()
            }
        }
    }

    /// Checks closed, logs the call, applies the fault tools. Returns a latency to sleep.
    fn begin(
        &self,
        op: OpKind,
        path: Option<&VaultPath>,
    ) -> Result<Option<Duration>, StorageError> {
        if self.closed.load(Ordering::SeqCst) {
            return err(StorageErrorKind::Closed);
        }
        let mut tree = lock(&self.shared.tree);
        let tools = &mut tree.tools;
        if tools.crashed {
            return err(StorageErrorKind::Io);
        }
        #[cfg(any(test, feature = "test-util"))]
        if let Some(cp) = &tools.crash_point
            && (cp.crashed() || (op.mutates() && cp.tick()))
        {
            return err(StorageErrorKind::Io);
        }
        tools.ops.push(OpRecord {
            op,
            path: path.cloned(),
            outside: self.outside,
        });
        if let Some(at) = tools.fail_next.iter().position(|(o, _)| *o == op) {
            let (_, kind) = tools.fail_next.remove(at);
            return err(kind);
        }
        if let Some((left, kind)) = tools.fail_after.as_mut() {
            if *left == 0 {
                let kind = *kind;
                tools.fail_after = None;
                return err(kind);
            }
            *left -= 1;
        }
        if op.mutates()
            && let Some(left) = tools.crash_after.as_mut()
        {
            if *left == 0 {
                tools.crashed = true;
                return err(StorageErrorKind::Io);
            }
            *left -= 1;
        }
        Ok(tools
            .latency
            .iter()
            .find(|(o, _)| *o == op)
            .map(|(_, d)| *d))
    }

    async fn enter(&self, op: OpKind, path: Option<&VaultPath>) -> Result<(), StorageError> {
        if let Some(delay) = self.begin(op, path)? {
            self.env.sleep(delay).await;
            // The handle may have been closed while asleep.
            if self.closed.load(Ordering::SeqCst) {
                return err(StorageErrorKind::Closed);
            }
        }
        Ok(())
    }

    fn emit(&self, tree: &mut Tree, events: &[StorageEvent]) {
        if !self.shared.options.watch || events.is_empty() {
            return;
        }
        tree.watchers.retain(|tx| {
            events
                .iter()
                .all(|event| tx.try_send(event.clone()).is_ok())
        });
    }

    /// Runs a change on the entries. Every single operation checks before it changes
    /// anything, so a failure leaves the entries as they were.
    fn mutate<R>(
        &self,
        f: impl FnOnce(&Self, &mut Work) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        self.mutate_with(false, f)
    }

    /// As [`mutate`](Self::mutate), and with `atomic` on a copy kept only on success, so a
    /// failed batch leaves nothing applied.
    fn mutate_with<R>(
        &self,
        atomic: bool,
        f: impl FnOnce(&Self, &mut Work) -> Result<R, StorageError>,
    ) -> Result<R, StorageError> {
        let mut tree = lock(&self.shared.tree);
        let mut work = Work {
            entries: core::mem::take(&mut tree.entries),
            counter: tree.counter,
            events: Vec::new(),
            now: self.env.now(),
        };
        let snapshot = atomic.then(|| work.entries.clone());
        let result = f(self, &mut work);
        match (&result, snapshot) {
            (Err(_), Some(snapshot)) => tree.entries = snapshot,
            (Err(_), None) => tree.entries = work.entries,
            (Ok(_), _) => {
                tree.entries = work.entries;
                tree.counter = work.counter;
                self.emit(&mut tree, &work.events);
            }
        }
        result
    }

    fn read_entries<R>(&self, f: impl FnOnce(&BTreeMap<String, Entry>) -> R) -> R {
        f(&lock(&self.shared.tree).entries)
    }

    // ---- Operations on a working copy ----

    fn lookup<'e>(&self, entries: &'e BTreeMap<String, Entry>, path: &str) -> Lookup<'e> {
        if let Some(entry) = entries.get(&self.key(path)) {
            return Lookup::Found(entry);
        }
        let mut end = 0;
        while let Some(i) = path[end..].find('/') {
            end += i;
            match entries.get(&self.key(&path[..end])) {
                Some(entry) if !entry.is_dir() => return Lookup::UnderFile,
                Some(_) => {}
                None => return Lookup::Missing,
            }
            end += 1;
        }
        Lookup::Missing
    }

    /// The stored spelling that `path` gets in its parent: `NotFound` when the parent is
    /// missing, `NotADirectory` when a file is in the way.
    fn placed(
        &self,
        entries: &BTreeMap<String, Entry>,
        path: &VaultPath,
    ) -> Result<VaultPath, StorageError> {
        let Some(parent) = path.parent() else {
            return Ok(path.clone());
        };
        match self.lookup(entries, parent.as_str()) {
            Lookup::Found(dir) if dir.is_dir() => dir
                .path
                .join(path.file_name())
                .map_err(|e| StorageError::with_source(StorageErrorKind::InvalidPath, e)),
            Lookup::Found(_) | Lookup::UnderFile => err(StorageErrorKind::NotADirectory),
            Lookup::Missing => err(StorageErrorKind::NotFound),
        }
    }

    fn write_in(
        &self,
        work: &mut Work,
        path: &VaultPath,
        data: Vec<u8>,
        when: &WriteCondition,
        modified: Option<Timestamp>,
    ) -> Result<FileStat, StorageError> {
        check_lengths(path, &self.caps())?;
        let placed = self.placed(&work.entries, path)?;
        let key = self.key(path.as_str());
        let modified = modified.unwrap_or(work.now);
        let version = work.next();
        let entry = match work.entries.get_mut(&key) {
            Some(entry) if entry.is_dir() => {
                return err(if matches!(when, WriteCondition::CreateNew) {
                    StorageErrorKind::AlreadyExists
                } else {
                    StorageErrorKind::IsADirectory
                });
            }
            Some(entry) => {
                when.check(Some(&entry.stat()))?;
                entry.node = Node::File(data);
                entry.modified = modified;
                entry.version = version;
                entry.clone()
            }
            None => {
                when.check(None)?;
                let entry = Entry {
                    path: placed,
                    node: Node::File(data),
                    modified,
                    version,
                    identity: work.next(),
                };
                work.entries.insert(key, entry.clone());
                entry
            }
        };
        work.events.push(StorageEvent::Changed {
            path: entry.path.clone(),
        });
        Ok(entry.stat())
    }

    fn rename_in(
        &self,
        work: &mut Work,
        from: &VaultPath,
        to: &VaultPath,
        overwrite: bool,
    ) -> Result<(), StorageError> {
        check_lengths(to, &self.caps())?;
        let (kf, kt) = (self.key(from.as_str()), self.key(to.as_str()));
        let Some(source) = work.entries.get(&kf).cloned() else {
            return err(StorageErrorKind::NotFound);
        };
        if from == to {
            return Ok(());
        }
        if source.is_dir() && super::is_within(&kt, &kf) && kt != kf {
            return err(StorageErrorKind::InvalidPath);
        }
        let placed = self.placed(&work.entries, to)?;
        if kt != kf {
            match work.entries.get(&kt) {
                Some(target) if target.is_dir() || source.is_dir() => {
                    return err(StorageErrorKind::AlreadyExists);
                }
                Some(_) if !overwrite => return err(StorageErrorKind::AlreadyExists),
                Some(_) => {
                    work.entries.remove(&kt);
                }
                None => {}
            }
        }
        let moved: Vec<String> = work
            .entries
            .range(kf.clone()..)
            .take_while(|(k, _)| k.starts_with(&kf))
            .filter(|(k, _)| super::is_within(k, &kf))
            .map(|(k, _)| k.clone())
            .collect();
        let old_prefix = source.path.as_str().len();
        for key in moved {
            let Some(mut entry) = work.entries.remove(&key) else {
                continue;
            };
            let rest = &entry.path.as_str()[old_prefix..];
            entry.path = VaultPath::new(format!("{}{rest}", placed.as_str()))
                .map_err(|e| StorageError::with_source(StorageErrorKind::InvalidPath, e))?;
            work.entries
                .insert(format!("{kt}{}", &key[kf.len()..]), entry);
        }
        work.events.push(StorageEvent::Renamed {
            from: source.path,
            to: placed,
        });
        Ok(())
    }

    fn remove_file_in(&self, work: &mut Work, path: &VaultPath) -> Result<(), StorageError> {
        let key = self.key(path.as_str());
        match work.entries.get(&key) {
            Some(entry) if entry.is_dir() => err(StorageErrorKind::IsADirectory),
            Some(entry) => {
                work.events.push(StorageEvent::Removed {
                    path: entry.path.clone(),
                });
                work.entries.remove(&key);
                Ok(())
            }
            None => err(StorageErrorKind::NotFound),
        }
    }

    fn remove_dir_in(
        &self,
        work: &mut Work,
        path: &VaultPath,
        recursive: bool,
    ) -> Result<(), StorageError> {
        let key = self.key(path.as_str());
        let stored = match work.entries.get(&key) {
            Some(entry) if entry.is_dir() => entry.path.clone(),
            Some(_) => return err(StorageErrorKind::NotADirectory),
            None => return err(StorageErrorKind::NotFound),
        };
        let under: Vec<String> = work
            .entries
            .range(key.clone()..)
            .take_while(|(k, _)| k.starts_with(&key))
            .filter(|(k, _)| super::is_within(k, &key) && **k != key)
            .map(|(k, _)| k.clone())
            .collect();
        if !under.is_empty() && !recursive {
            return err(StorageErrorKind::NotEmpty);
        }
        for k in under {
            work.entries.remove(&k);
        }
        work.entries.remove(&key);
        work.events.push(StorageEvent::Removed { path: stored });
        Ok(())
    }

    fn create_dir_all_in(&self, work: &mut Work, path: &VaultPath) -> Result<(), StorageError> {
        check_lengths(path, &self.caps())?;
        let text = path.as_str();
        let mut ends: Vec<usize> = text.match_indices('/').map(|(i, _)| i).collect();
        ends.push(text.len());
        let mut parent: Option<VaultPath> = None;
        for end in ends {
            let key = self.key(&text[..end]);
            let stored = match work.entries.get(&key) {
                Some(entry) if entry.is_dir() => entry.path.clone(),
                Some(_) => return err(StorageErrorKind::NotADirectory),
                None => {
                    let name = text[..end].rsplit('/').next().unwrap_or_default();
                    let stored = match &parent {
                        Some(p) => p.join(name),
                        None => VaultPath::new(name),
                    }
                    .map_err(|e| StorageError::with_source(StorageErrorKind::InvalidPath, e))?;
                    let (version, identity) = (work.next(), work.next());
                    work.entries.insert(
                        key,
                        Entry {
                            path: stored.clone(),
                            node: Node::Dir,
                            modified: work.now,
                            version,
                            identity,
                        },
                    );
                    work.events.push(StorageEvent::Changed {
                        path: stored.clone(),
                    });
                    stored
                }
            };
            parent = Some(stored);
        }
        Ok(())
    }

    fn apply(&self, work: &mut Work, op: BatchOp) -> Result<BatchResult, StorageError> {
        match op {
            BatchOp::Write {
                path,
                data,
                when,
                modified,
            } => self
                .write_in(work, &path, data, &when, modified)
                .map(BatchResult::Written),
            BatchOp::Rename {
                from,
                to,
                overwrite,
            } => self
                .rename_in(work, &from, &to, overwrite)
                .map(|()| BatchResult::Done),
            BatchOp::RemoveFile { path } => {
                self.remove_file_in(work, &path).map(|()| BatchResult::Done)
            }
            BatchOp::RemoveDir { path, recursive } => self
                .remove_dir_in(work, &path, recursive)
                .map(|()| BatchResult::Done),
            BatchOp::CreateDirAll { path } => self
                .create_dir_all_in(work, &path)
                .map(|()| BatchResult::Done),
        }
    }
}

#[cfg(any(test, feature = "test-util"))]
impl MemoryStorage {
    /// A second handle on the same tree whose calls count as outside changes: they are
    /// logged with `outside: true` and, with `watch`, show up on every watcher.
    #[must_use]
    pub fn outside(&self) -> Self {
        Self {
            outside: true,
            closed: Arc::new(AtomicBool::new(false)),
            ..self.handle()
        }
    }

    /// The next call of `op`, from any handle, fails with `kind`.
    pub fn fail_next(&self, op: OpKind, kind: StorageErrorKind) {
        lock(&self.shared.tree).tools.fail_next.push((op, kind));
    }

    /// After `n` more calls of any kind succeed, the next one fails with `kind`, once.
    pub fn fail_after(&self, n: usize, kind: StorageErrorKind) {
        lock(&self.shared.tree).tools.fail_after = Some((n, kind));
    }

    /// After `n` more changing calls, the process "dies": that call and every later call
    /// on any handle fails with `Io` and changes nothing, until [`reopen`](Self::reopen).
    /// Drives the op-log recovery tables at every step.
    pub fn crash_after(&self, n: usize) {
        let mut tree = lock(&self.shared.tree);
        tree.tools.crash_after = Some(n);
        tree.tools.crashed = false;
    }

    /// Shares a [`CrashPoint`](super::CrashPoint) with a `StateStore`, so one count of
    /// changing calls covers both stores. [`reopen`](Self::reopen) drops it.
    pub fn crash_point(&self, point: Option<super::CrashPoint>) {
        lock(&self.shared.tree).tools.crash_point = point;
    }

    /// Every later call of `op` first waits `delay` through [`Env::sleep`].
    pub fn latency(&self, op: OpKind, delay: Duration) {
        let mut tree = lock(&self.shared.tree);
        tree.tools.latency.retain(|(o, _)| *o != op);
        tree.tools.latency.push((op, delay));
    }

    /// Every call made so far on any handle of this tree, in order.
    #[must_use]
    pub fn ops(&self) -> Vec<OpRecord> {
        lock(&self.shared.tree).tools.ops.clone()
    }

    /// Forgets the logged calls.
    pub fn clear_ops(&self) {
        lock(&self.shared.tree).tools.ops.clear();
    }
}

enum Lookup<'e> {
    Found(&'e Entry),
    Missing,
    UnderFile,
}

struct Work {
    entries: BTreeMap<String, Entry>,
    counter: u64,
    events: Vec<StorageEvent>,
    now: Timestamp,
}

impl Work {
    fn next(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }
}

impl Storage for MemoryStorage {
    fn caps(&self) -> StorageCaps {
        let o = &self.shared.options;
        StorageCaps {
            atomic_write: true,
            atomic_rename: true,
            atomic_batch: true,
            durable: false,
            watch: o.watch,
            external_writers: o.external_writers,
            case_sensitive: o.case_sensitive,
            normalization_sensitive: o.normalization_sensitive,
            random_access: true,
            persistent: false,
            max_name_bytes: o.max_name_bytes,
            max_path_bytes: o.max_path_bytes,
        }
    }

    fn stat<'a>(
        &'a self,
        path: &'a VaultPath,
    ) -> BoxFuture<'a, Result<Option<FileStat>, StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::Stat, Some(path)).await?;
            Ok(
                self.read_entries(|entries| match self.lookup(entries, path.as_str()) {
                    Lookup::Found(entry) => Some(entry.stat()),
                    _ => None,
                }),
            )
        })
    }

    fn read<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<Vec<u8>, StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::Read, Some(path)).await?;
            self.read_entries(|entries| match self.lookup(entries, path.as_str()) {
                Lookup::Found(Entry {
                    node: Node::File(data),
                    ..
                }) => Ok(data.clone()),
                Lookup::Found(_) => err(StorageErrorKind::IsADirectory),
                _ => err(StorageErrorKind::NotFound),
            })
        })
    }

    fn read_range<'a>(
        &'a self,
        path: &'a VaultPath,
        offset: u64,
        len: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::ReadRange, Some(path)).await?;
            self.read_entries(|entries| match self.lookup(entries, path.as_str()) {
                Lookup::Found(Entry {
                    node: Node::File(data),
                    ..
                }) => Ok(slice(data, offset, len).to_vec()),
                Lookup::Found(_) => err(StorageErrorKind::IsADirectory),
                _ => err(StorageErrorKind::NotFound),
            })
        })
    }

    fn write<'a>(
        &'a self,
        path: &'a VaultPath,
        data: Vec<u8>,
        when: WriteCondition,
    ) -> BoxFuture<'a, Result<FileStat, StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::Write, Some(path)).await?;
            self.mutate(|s, work| s.write_in(work, path, data, &when, None))
        })
    }

    fn rename<'a>(
        &'a self,
        from: &'a VaultPath,
        to: &'a VaultPath,
        overwrite: bool,
    ) -> BoxFuture<'a, Result<(), StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::Rename, Some(from)).await?;
            self.mutate(|s, work| s.rename_in(work, from, to, overwrite))
        })
    }

    fn remove_file<'a>(&'a self, path: &'a VaultPath) -> BoxFuture<'a, Result<(), StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::RemoveFile, Some(path)).await?;
            self.mutate(|s, work| s.remove_file_in(work, path))
        })
    }

    fn remove_dir<'a>(
        &'a self,
        path: &'a VaultPath,
        recursive: bool,
    ) -> BoxFuture<'a, Result<(), StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::RemoveDir, Some(path)).await?;
            self.mutate(|s, work| s.remove_dir_in(work, path, recursive))
        })
    }

    fn create_dir_all<'a>(
        &'a self,
        path: &'a VaultPath,
    ) -> BoxFuture<'a, Result<(), StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::CreateDirAll, Some(path)).await?;
            self.mutate(|s, work| s.create_dir_all_in(work, path))
        })
    }

    fn list<'a>(
        &'a self,
        dir: Option<&'a VaultPath>,
        recursive: bool,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>, StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::List, dir).await?;
            self.read_entries(|entries| {
                let prefix = match dir {
                    None => String::new(),
                    Some(dir) => match self.lookup(entries, dir.as_str()) {
                        Lookup::Found(entry) if entry.is_dir() => {
                            format!("{}/", self.key(dir.as_str()))
                        }
                        Lookup::Found(_) | Lookup::UnderFile => {
                            return err(StorageErrorKind::NotADirectory);
                        }
                        Lookup::Missing => return err(StorageErrorKind::NotFound),
                    },
                };
                Ok(entries
                    .range(prefix.clone()..)
                    .take_while(|(k, _)| k.starts_with(&prefix))
                    .filter(|(k, _)| recursive || !k[prefix.len()..].contains('/'))
                    .map(|(_, entry)| DirEntry {
                        path: entry.path.clone(),
                        stat: entry.stat(),
                    })
                    .collect())
            })
        })
    }

    fn close(&self) -> BoxFuture<'_, Result<(), StorageError>> {
        self.closed.store(true, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }

    fn create_writer<'a>(
        &'a self,
        path: &'a VaultPath,
        when: WriteCondition,
        modified: Option<Timestamp>,
    ) -> BoxFuture<'a, Result<Box<dyn FileWriter + 'a>, StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::CreateWriter, Some(path)).await?;
            let writer: Box<dyn FileWriter + 'a> = Box::new(MemoryWriter {
                storage: self.handle(),
                path: path.clone(),
                when,
                modified,
                data: Vec::new(),
            });
            Ok(writer)
        })
    }

    fn batch(&self, ops: Vec<BatchOp>) -> BoxFuture<'_, Result<Vec<BatchResult>, BatchError>> {
        Box::pin(async move {
            self.enter(OpKind::Batch, None)
                .await
                .map_err(|error| BatchError {
                    index: 0,
                    applied: false,
                    error,
                })?;
            let mut failed = None;
            let result = self.mutate_with(true, |s, work| {
                let mut results = Vec::with_capacity(ops.len());
                for (index, op) in ops.into_iter().enumerate() {
                    match s.apply(work, op) {
                        Ok(result) => results.push(result),
                        Err(error) => {
                            failed = Some(index);
                            return Err(error);
                        }
                    }
                }
                Ok(results)
            });
            result.map_err(|error| BatchError {
                index: failed.unwrap_or(0),
                applied: false,
                error,
            })
        })
    }

    fn watch(&self) -> Option<BoxStream<'static, StorageEvent>> {
        if !self.shared.options.watch {
            return None;
        }
        let (tx, rx) = async_channel::unbounded();
        lock(&self.shared.tree).watchers.push(tx);
        Some(Box::pin(rx))
    }

    fn open_file<'a>(
        &'a self,
        path: &'a VaultPath,
        mode: OpenMode,
    ) -> BoxFuture<'a, Result<Box<dyn FileHandle>, StorageError>> {
        Box::pin(async move {
            self.enter(OpKind::OpenFile, Some(path)).await?;
            let identity = self.mutate(|s, work| {
                let key = s.key(path.as_str());
                if let Some(entry) = work.entries.get(&key) {
                    if entry.is_dir() {
                        return err(StorageErrorKind::IsADirectory);
                    }
                    if mode.write && mode.truncate {
                        let version = work.next();
                        let now = work.now;
                        if let Some(entry) = work.entries.get_mut(&key) {
                            entry.node = Node::File(Vec::new());
                            entry.version = version;
                            entry.modified = now;
                        }
                    }
                    return Ok(work.entries.get(&key).map_or(0, |e| e.identity));
                }
                if !(mode.write && mode.create) {
                    return err(StorageErrorKind::NotFound);
                }
                s.write_in(work, path, Vec::new(), &WriteCondition::CreateNew, None)?;
                Ok(work.entries.get(&key).map_or(0, |e| e.identity))
            })?;
            let handle: Box<dyn FileHandle> = Box::new(MemoryFile {
                storage: self.handle(),
                identity,
                write: mode.write,
            });
            Ok(handle)
        })
    }
}

fn slice(data: &[u8], offset: u64, len: u64) -> &[u8] {
    let start = usize::try_from(offset).map_or(data.len(), |o| o.min(data.len()));
    let end = usize::try_from(len).map_or(data.len(), |l| start.saturating_add(l).min(data.len()));
    &data[start..end]
}

struct MemoryWriter {
    storage: MemoryStorage,
    path: VaultPath,
    when: WriteCondition,
    modified: Option<Timestamp>,
    data: Vec<u8>,
}

impl FileWriter for MemoryWriter {
    fn write<'b>(&'b mut self, chunk: &'b [u8]) -> BoxFuture<'b, Result<(), StorageError>> {
        Box::pin(async move {
            if self.storage.closed.load(Ordering::SeqCst) {
                return err(StorageErrorKind::Closed);
            }
            self.data.extend_from_slice(chunk);
            Ok(())
        })
    }

    fn commit<'s>(self: Box<Self>) -> BoxFuture<'s, Result<FileStat, StorageError>>
    where
        Self: 's,
    {
        Box::pin(async move {
            let Self {
                storage,
                path,
                when,
                modified,
                data,
            } = *self;
            storage.enter(OpKind::CommitWriter, Some(&path)).await?;
            storage.mutate(|s, work| s.write_in(work, &path, data, &when, modified))
        })
    }
}

/// A random-access handle: follows the file by identity, so a rename keeps it valid.
struct MemoryFile {
    storage: MemoryStorage,
    identity: u64,
    write: bool,
}

impl MemoryFile {
    fn with_file<R>(
        &self,
        op: Option<OpKind>,
        f: impl FnOnce(&mut Vec<u8>) -> R,
    ) -> Result<R, StorageError> {
        if let Some(op) = op {
            if !self.write {
                return err(StorageErrorKind::PermissionDenied);
            }
            // Latency is not applied to handle writes.
            self.storage.begin(op, None)?;
        } else if self.storage.closed.load(Ordering::SeqCst) {
            return err(StorageErrorKind::Closed);
        }
        let changes = op.is_some();
        self.storage.mutate(|_, work| {
            let version = if changes { Some(work.next()) } else { None };
            let now = work.now;
            let entry = work
                .entries
                .values_mut()
                .find(|e| e.identity == self.identity)
                .ok_or_else(|| StorageError::new(StorageErrorKind::NotFound))?;
            let Node::File(data) = &mut entry.node else {
                return err(StorageErrorKind::IsADirectory);
            };
            let value = f(data);
            if let Some(version) = version {
                entry.version = version;
                entry.modified = now;
                work.events.push(StorageEvent::Changed {
                    path: entry.path.clone(),
                });
            }
            Ok(value)
        })
    }
}

fn grow(data: &mut Vec<u8>, len: u64) -> Result<(), StorageError> {
    let len = usize::try_from(len).map_err(|_| StorageError::new(StorageErrorKind::NoSpace))?;
    data.resize(len, 0);
    Ok(())
}

impl FileHandle for MemoryFile {
    fn read_at(&mut self, offset: u64, len: u64) -> BoxFuture<'_, Result<Vec<u8>, StorageError>> {
        Box::pin(async move { self.with_file(None, |data| slice(data, offset, len).to_vec()) })
    }

    fn write_at<'a>(
        &'a mut self,
        offset: u64,
        data: &'a [u8],
    ) -> BoxFuture<'a, Result<(), StorageError>> {
        Box::pin(async move {
            self.with_file(Some(OpKind::HandleWrite), |file| {
                let end = offset.saturating_add(data.len() as u64);
                if (file.len() as u64) < end {
                    grow(file, end)?;
                }
                let start = usize::try_from(offset)
                    .map_err(|_| StorageError::new(StorageErrorKind::NoSpace))?;
                file[start..start + data.len()].copy_from_slice(data);
                Ok(())
            })?
        })
    }

    fn set_len(&mut self, len: u64) -> BoxFuture<'_, Result<(), StorageError>> {
        Box::pin(async move { self.with_file(Some(OpKind::HandleWrite), |file| grow(file, len))? })
    }

    fn sync(&mut self) -> BoxFuture<'_, Result<(), StorageError>> {
        Box::pin(async move { self.with_file(None, |_| ()) })
    }

    fn close(self: Box<Self>) -> BoxFuture<'static, Result<FileStat, StorageError>> {
        Box::pin(async move {
            if self.storage.closed.load(Ordering::SeqCst) {
                return err(StorageErrorKind::Closed);
            }
            self.storage.read_entries(|entries| {
                entries
                    .values()
                    .find(|e| e.identity == self.identity)
                    .map(Entry::stat)
                    .ok_or_else(|| StorageError::new(StorageErrorKind::NotFound))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::ManualEnv;

    fn p(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap()
    }

    fn setup() -> (Arc<ManualEnv>, MemoryStorage) {
        let env = Arc::new(ManualEnv::new(1));
        let storage = MemoryStorage::new(env.clone(), MemoryOptions::default());
        (env, storage)
    }

    #[test]
    fn ops_log_every_call_and_who_made_it() {
        let (env, s) = setup();
        let outside = s.outside();
        env.run_until(s.write(&p("a.md"), b"a".to_vec(), WriteCondition::Any), 2)
            .unwrap()
            .unwrap();
        env.run_until(outside.stat(&p("a.md")), 2).unwrap().unwrap();
        let ops = s.ops();
        assert_eq!(ops.len(), 2);
        assert_eq!((ops[0].op, ops[0].outside), (OpKind::Write, false));
        assert_eq!((ops[1].op, ops[1].outside), (OpKind::Stat, true));
        assert_eq!(ops[0].path.as_ref().map(VaultPath::as_str), Some("a.md"));
        s.clear_ops();
        assert_eq!(s.ops().len(), 0);
    }

    #[test]
    fn fail_next_and_fail_after_fire_once() {
        let (env, s) = setup();
        s.fail_next(OpKind::Read, StorageErrorKind::QuotaExceeded);
        let f = p("f");
        env.run_until(s.write(&f, b"x".to_vec(), WriteCondition::Any), 2)
            .unwrap()
            .unwrap();
        let read = || env.run_until(s.read(&p("f")), 2).unwrap();
        assert_eq!(read().unwrap_err().kind, StorageErrorKind::QuotaExceeded);
        assert!(read().is_ok());
        s.fail_after(1, StorageErrorKind::Busy);
        assert!(read().is_ok());
        assert_eq!(read().unwrap_err().kind, StorageErrorKind::Busy);
        assert!(read().is_ok());
    }

    #[test]
    fn crash_after_drops_every_later_call_until_reopen() {
        let (env, s) = setup();
        s.crash_after(1);
        let write = |s: &MemoryStorage, name: &str| {
            env.run_until(s.write(&p(name), b"x".to_vec(), WriteCondition::Any), 2)
                .unwrap()
        };
        assert!(write(&s, "one").is_ok());
        assert_eq!(write(&s, "two").unwrap_err().kind, StorageErrorKind::Io);
        assert_eq!(
            env.run_until(s.stat(&p("one")), 2)
                .unwrap()
                .unwrap_err()
                .kind,
            StorageErrorKind::Io
        );
        let s = s.reopen();
        assert!(
            env.run_until(s.stat(&p("one")), 2)
                .unwrap()
                .unwrap()
                .is_some()
        );
        assert!(
            env.run_until(s.stat(&p("two")), 2)
                .unwrap()
                .unwrap()
                .is_none()
        );
        assert!(write(&s, "three").is_ok());
    }

    #[test]
    fn latency_waits_for_the_clock() {
        let (env, s) = setup();
        s.latency(OpKind::Stat, Duration::from_millis(50));
        let path = p("x");
        let mut stat = Box::pin(s.stat(&path));
        assert!(
            env.run_until(stat.as_mut(), 3).is_none(),
            "waits for Env::sleep"
        );
        env.advance(Duration::from_millis(50));
        assert!(env.run_until(stat.as_mut(), 3).unwrap().unwrap().is_none());
    }

    #[test]
    fn outside_changes_reach_watchers() {
        let env = Arc::new(ManualEnv::new(1));
        let options = MemoryOptions {
            watch: true,
            ..MemoryOptions::default()
        };
        let s = MemoryStorage::new(env.clone(), options);
        let mut events = s.watch().unwrap();
        let outside = s.outside();
        env.run_until(
            outside.write(&p("w.md"), Vec::new(), WriteCondition::Any),
            2,
        )
        .unwrap()
        .unwrap();
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        assert_eq!(
            events.as_mut().poll_next(&mut cx),
            core::task::Poll::Ready(Some(StorageEvent::Changed { path: p("w.md") }))
        );
        assert!(
            MemoryStorage::new(env, MemoryOptions::default())
                .watch()
                .is_none()
        );
    }
}
