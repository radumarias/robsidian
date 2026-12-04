//! Tests of link resolution and of importing an Obsidian vault unchanged (row P1-03).

#![cfg_attr(
    target_family = "wasm",
    allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
)]
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

mod editor;
mod fixture;
#[cfg(not(target_family = "wasm"))]
pub(crate) mod generate;
mod graph;
mod import;
mod queries;
mod query_language;
mod resolve;
mod rewrite;
#[cfg(not(target_family = "wasm"))]
mod rewrite_prop;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::Vault;
use crate::VaultConfig;
use crate::api::{Timestamp, VaultPath};
use crate::env::ManualEnv;
use crate::storage::{
    BatchOp, DirEntry, EntryKind, MemoryOptions, MemoryStorage, SqliteVault, StateStore, Storage,
    WriteCondition,
};
use crate::vault::testkit::{run, settle};

/// One file of a vault on disk, with the time it is given when it is imported.
#[derive(Clone, Debug)]
pub(super) struct SourceFile {
    pub(super) path: String,
    pub(super) bytes: Vec<u8>,
    pub(super) modified: Timestamp,
}

/// The first file's time; each next file is a day later, so no two are alike.
const BASE_TIME: i64 = 1_700_000_000_000;
const DAY: i64 = 86_400_000;

pub(super) fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/vaults/sample")
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            walk(root, &path, out);
        } else {
            let relative = path
                .strip_prefix(root)
                .expect("under root")
                .to_str()
                .expect("utf-8 name")
                .replace('\\', "/");
            out.push((relative, std::fs::read(&path).expect("read file")));
        }
    }
}

/// Every file of the fixture vault, `.obsidian/` and attachments included, sorted by path.
pub(super) fn fixture_files() -> Vec<SourceFile> {
    let root = fixture_root();
    let mut found = Vec::new();
    walk(&root, &root, &mut found);
    found.sort();
    stamp(found)
}

/// Gives each file a distinct, fixed time.
pub(super) fn stamp(files: Vec<(String, Vec<u8>)>) -> Vec<SourceFile> {
    files
        .into_iter()
        .enumerate()
        .map(|(i, (path, bytes))| SourceFile {
            path,
            bytes,
            modified: Timestamp::from_millis(BASE_TIME + i64::try_from(i).unwrap() * DAY),
        })
        .collect()
}

/// The backends a vault is imported into.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Backend {
    /// `MemoryStorage` the way the browser reports itself: names exact.
    Memory,
    /// `MemoryStorage` the way a desktop file system reports itself: names compared
    /// without case, outside writers.
    MemoryNative,
    /// `SqliteVault`: files and private state in one database, the web's backend.
    Sqlite,
}

pub(super) const BACKENDS: [Backend; 3] = [Backend::Memory, Backend::MemoryNative, Backend::Sqlite];

/// A vault whose files were put on storage first and opened afterwards, as when a user
/// opens a folder they already have.
pub(super) struct Opened {
    pub(super) env: Arc<ManualEnv>,
    pub(super) vault: Vault,
    /// The storage the vault reads and writes.
    pub(super) files: Arc<dyn Storage>,
    /// A config on the same files and the same private state, for opening the vault again.
    config: Box<dyn Fn() -> VaultConfig>,
}

fn path(s: &str) -> VaultPath {
    VaultPath::new(s).expect("path")
}

/// The batch that puts `files` on storage, folders first, with their times.
fn copy_in(files: &[SourceFile]) -> Vec<BatchOp> {
    let mut ops = Vec::new();
    let mut made = std::collections::BTreeSet::new();
    for file in files {
        if let Some(parent) = path(&file.path).parent()
            && made.insert(parent.clone())
        {
            ops.push(BatchOp::CreateDirAll { path: parent });
        }
    }
    for file in files {
        ops.push(BatchOp::Write {
            path: path(&file.path),
            data: file.bytes.clone(),
            when: WriteCondition::CreateNew,
            modified: Some(file.modified),
        });
    }
    ops
}

/// A new storage of `backend` holding `files`, and a way to make a config on it.
fn storage_with(
    backend: Backend,
    env: &Arc<ManualEnv>,
    files: &[SourceFile],
) -> (Arc<dyn Storage>, Box<dyn Fn() -> VaultConfig>) {
    let env = Arc::clone(env);
    match backend {
        Backend::Memory | Backend::MemoryNative => {
            let options = if backend == Backend::Memory {
                MemoryOptions::default()
            } else {
                MemoryOptions {
                    case_sensitive: false,
                    normalization_sensitive: false,
                    external_writers: true,
                    ..MemoryOptions::default()
                }
            };
            let storage = MemoryStorage::new(env.clone(), options);
            if !files.is_empty() {
                run(&env, storage.batch(copy_in(files))).expect("copy in");
            }
            let state = StateStore::memory(env.clone()).expect("state");
            let handle: Arc<dyn Storage> = Arc::new(storage.reopen());
            let config =
                move || VaultConfig::new(Arc::new(storage.reopen()), state.clone(), env.clone());
            (handle, Box::new(config))
        }
        Backend::Sqlite => {
            let vault = SqliteVault::memory(env.clone()).expect("sqlite");
            if !files.is_empty() {
                run(&env, vault.files.batch(copy_in(files))).expect("copy in");
            }
            let handle: Arc<dyn Storage> = Arc::new(vault.files.clone());
            let config = move || VaultConfig::from_sqlite(vault.clone(), env.clone());
            (handle, Box::new(config))
        }
    }
}

/// Puts `files` on a new storage of `backend`, then opens the vault and waits for its scan.
pub(super) fn open_with(backend: Backend, files: &[SourceFile]) -> Opened {
    let env = Arc::new(ManualEnv::new(7));
    let (files, config) = storage_with(backend, &env, files);
    let vault = run(&env, Vault::open(config())).expect("open");
    run(&env, vault.ready()).expect("ready");
    settle(&env);
    Opened {
        env,
        vault,
        files,
        config,
    }
}

impl Opened {
    pub(super) fn run<F: core::future::Future>(&self, future: F) -> F::Output {
        run(&self.env, future)
    }

    pub(super) fn settle(&self) {
        settle(&self.env);
    }

    /// Everything on storage, folders and files, dot-files included, sorted by path.
    pub(super) fn listing(&self) -> Vec<DirEntry> {
        let mut entries = self.run(self.files.list(None, true)).expect("list");
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        entries
    }

    /// Closes the vault and opens it again on the same files and state.
    pub(super) fn reopen(&mut self) {
        self.run(self.vault.close()).expect("close");
        self.settle();
        self.vault = self.run(Vault::open((self.config)())).expect("open");
        self.run(self.vault.ready()).expect("ready");
        self.settle();
    }

    pub(super) fn id(&self, p: &str) -> crate::api::FileId {
        self.run(self.vault.id_for_path(&path(p)))
            .expect("id_for_path")
            .unwrap_or_else(|| panic!("no entry at {p}"))
    }
}

/// The paths of the file entries of a listing.
pub(super) fn file_paths(listing: &[DirEntry]) -> Vec<String> {
    listing
        .iter()
        .filter(|e| e.stat.kind == EntryKind::File)
        .map(|e| e.path.as_str().to_owned())
        .collect()
}
