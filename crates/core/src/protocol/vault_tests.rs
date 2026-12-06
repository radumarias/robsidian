//! The dispatcher's vault requests (P1-01c), natively, on a host that keeps the registry,
//! the locks and every vault's storage (`MemoryStorage` and an in-memory `StateStore`) in
//! memory.
#![cfg_attr(
    target_family = "wasm",
    allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::samples::{epoch, path};
use super::{Dispatcher, Host, RegistryRow, RegistryStatus};
use crate::api::{
    ClientMessage, CoreError, DeleteMode, EntryKind, ErrorCode, ErrorKind, Event, FileEntry,
    FileId, FileRead, Outcome, READ_FILES_MAX_BYTES, READ_FILES_MAX_COUNT, RenameOptions, Reply,
    Request, RequestId, ServerMessage, StorageSpec, SubscriptionId, Timestamp, VaultId,
    VaultOptions, VaultSummary,
};
use crate::env::{BoxFuture, Env, ManualEnv};
use crate::error::{Error, Result};
use crate::storage::{MemoryOptions, MemoryStorage, StateStore};
use crate::vault::VaultConfig;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct State {
    posted: Vec<(String, ServerMessage)>,
    rows: BTreeMap<VaultId, RegistryRow>,
    /// Locks this host holds.
    held: BTreeSet<VaultId>,
    /// Locks "another tab" holds.
    elsewhere: BTreeSet<VaultId>,
    /// Each vault's storage, kept across opens: the device's disk.
    disks: BTreeMap<VaultId, (MemoryStorage, StateStore)>,
    open: BTreeSet<VaultId>,
}

struct TestHost {
    env: Arc<ManualEnv>,
    state: Mutex<State>,
}

impl TestHost {
    fn new() -> Arc<Self> {
        let env = Arc::new(ManualEnv::new(11));
        env.advance(core::time::Duration::from_secs(1_000));
        Arc::new(Self {
            env,
            state: Mutex::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn take_posted(&self) -> Vec<(String, ServerMessage)> {
        core::mem::take(&mut self.state().posted)
    }
}

impl Host for TestHost {
    fn env(&self) -> Arc<dyn Env> {
        Arc::clone(&self.env) as Arc<dyn Env>
    }

    fn post(&self, client: &str, message: &ServerMessage) {
        self.state()
            .posted
            .push((client.to_owned(), message.clone()));
    }

    fn registry_list(&self) -> BoxFuture<'_, Result<Vec<RegistryRow>>> {
        let rows = self.state().rows.values().cloned().collect();
        Box::pin(async move { Ok(rows) })
    }

    fn registry_put(&self, row: RegistryRow) -> BoxFuture<'_, Result<()>> {
        self.state().rows.insert(row.vault_id, row);
        Box::pin(async { Ok(()) })
    }

    fn registry_remove(&self, vault_id: VaultId) -> BoxFuture<'_, Result<()>> {
        self.state().rows.remove(&vault_id);
        Box::pin(async { Ok(()) })
    }

    fn lock_vault(&self, vault_id: VaultId, _wait_ms: u32) -> BoxFuture<'_, Result<bool>> {
        let mut state = self.state();
        let free = !state.held.contains(&vault_id) && !state.elsewhere.contains(&vault_id);
        if free {
            state.held.insert(vault_id);
        }
        Box::pin(async move { Ok(free) })
    }

    fn unlock_vault(&self, vault_id: VaultId) {
        self.state().held.remove(&vault_id);
    }

    fn open_storage(&self, vault_id: VaultId) -> BoxFuture<'_, Result<VaultConfig>> {
        let env = self.env();
        let mut state = self.state();
        assert!(state.held.contains(&vault_id), "opened without the lock");
        let opened = match state.disks.get(&vault_id) {
            Some((files, store)) => Ok((files.reopen(), store.clone())),
            None => StateStore::memory_for(vault_id, Arc::clone(&env)).map(|store| {
                let files = MemoryStorage::new(Arc::clone(&env), MemoryOptions::default());
                state
                    .disks
                    .insert(vault_id, (files.reopen(), store.clone()));
                (files, store)
            }),
        };
        if opened.is_ok() {
            state.open.insert(vault_id);
        }
        Box::pin(async move {
            let (files, store) = opened?;
            Ok(VaultConfig::new(Arc::new(files), store, env))
        })
    }

    fn close_storage(&self, vault_id: VaultId) -> Result<()> {
        self.state().open.remove(&vault_id);
        Ok(())
    }

    fn delete_storage(&self, vault_id: VaultId) -> BoxFuture<'_, Result<()>> {
        let mut state = self.state();
        let result = if state.open.contains(&vault_id) {
            Err(Error::Busy)
        } else {
            state.disks.remove(&vault_id);
            Ok(())
        };
        Box::pin(async move { result })
    }
}

struct Fixture {
    host: Arc<TestHost>,
    core: Dispatcher,
    next: u32,
}

const TAB: &str = "tab-a";

impl Fixture {
    fn new() -> Self {
        let host = TestHost::new();
        let core = Dispatcher::with_host(epoch(), Arc::clone(&host) as Arc<dyn Host>);
        Self {
            host,
            core,
            next: 1,
        }
    }

    fn run<F: Future>(&self, future: F) -> F::Output {
        self.host
            .env
            .run_until(future, 100_000)
            .expect("the request finishes")
    }

    /// One request from `client`, through `handle_from`, as the worker sends it.
    fn send_from(
        &mut self,
        client: &str,
        request: Request,
    ) -> core::result::Result<Reply, CoreError> {
        let id = RequestId(self.next);
        self.next += 1;
        let message = ClientMessage::Request { id, request };
        let answer = self.run(self.core.handle_from(client, message));
        let Some(ServerMessage::Reply { id: got, outcome }) = answer else {
            panic!("expected a reply, got {answer:?}");
        };
        assert_eq!(got, id);
        match outcome {
            Outcome::Ok { value } => Ok(value),
            Outcome::Err { error } => Err(error),
        }
    }

    fn send(&mut self, request: Request) -> core::result::Result<Reply, CoreError> {
        self.send_from(TAB, request)
    }

    fn ok(&mut self, request: Request) -> Reply {
        let name = request.type_name();
        self.send(request)
            .unwrap_or_else(|e| panic!("{name} failed: {e:?}"))
    }

    fn err(&mut self, request: Request) -> (ErrorKind, ErrorCode) {
        let name = request.type_name();
        match self.send(request) {
            Ok(reply) => panic!("{name} should fail, got {reply:?}"),
            Err(error) => (error.kind(), error.fields().code),
        }
    }

    fn create(&mut self, name: &str) -> VaultSummary {
        match self.ok(Request::CreateVault { name: name.into() }) {
            Reply::VaultSummary { value } => value,
            other => panic!("{other:?}"),
        }
    }

    fn vaults(&mut self) -> Vec<VaultSummary> {
        match self.ok(Request::ListVaults) {
            Reply::VaultList { value } => value,
            other => panic!("{other:?}"),
        }
    }

    fn open(&mut self, vault_id: VaultId) -> core::result::Result<Reply, CoreError> {
        self.send(Request::OpenVault {
            spec: StorageSpec::Browser { vault_id },
            options: VaultOptions::default(),
        })
    }

    fn entry(&mut self, request: Request) -> FileEntry {
        match self.ok(request) {
            Reply::FileEntry { value } => value,
            other => panic!("{other:?}"),
        }
    }

    fn id_for(&mut self, p: &str) -> Option<FileId> {
        match self.ok(Request::IdForPath { path: path(p) }) {
            Reply::MaybeFileId { value } => value,
            other => panic!("{other:?}"),
        }
    }

    fn text(&mut self, id: FileId) -> String {
        match self.ok(Request::ReadText { id }) {
            Reply::Text { value } => value,
            other => panic!("{other:?}"),
        }
    }

    fn listing(&mut self, dir: Option<&str>) -> (Vec<String>, Vec<String>) {
        match self.ok(Request::List { dir: dir.map(path) }) {
            Reply::DirListing { value } => (
                value
                    .folders
                    .iter()
                    .map(|p| p.as_str().to_owned())
                    .collect(),
                value
                    .files
                    .iter()
                    .map(|f| f.path.as_str().to_owned())
                    .collect(),
            ),
            other => panic!("{other:?}"),
        }
    }

    /// The events posted since the last call, for `sub`.
    fn events(&self, sub: SubscriptionId) -> Vec<Event> {
        self.host
            .take_posted()
            .into_iter()
            .filter_map(|(to, message)| match message {
                ServerMessage::Event { sub: s, event } if s == sub => {
                    assert_eq!(to, TAB);
                    Some(event)
                }
                _ => None,
            })
            .collect()
    }
}

#[test]
fn the_registry_creates_lists_orders_and_deletes_vaults() {
    let mut f = Fixture::new();
    assert_eq!(f.vaults(), Vec::<VaultSummary>::new());

    let first = f.create("  My vault ");
    assert_eq!(first.name, "My vault");
    assert_eq!(first.last_opened_at, None);
    assert_eq!(first.created_at, Timestamp::from_millis(1_000_000));
    assert!(f.host.state().held.is_empty(), "creating releases the lock");
    assert!(
        f.host.state().open.is_empty(),
        "creating closes the storage"
    );
    assert!(
        f.host.state().disks.contains_key(&first.vault_id),
        "the database is made"
    );

    f.host.env.advance(core::time::Duration::from_millis(5));
    let second = f.create("Work");
    assert_eq!(
        f.vaults()
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        ["Work", "My vault"],
        "newest first while neither was opened"
    );

    // Opening one moves it to the top.
    f.host.env.advance(core::time::Duration::from_millis(5));
    f.open(first.vault_id).expect("opens");
    let listed = f.vaults();
    assert_eq!(listed[0].vault_id, first.vault_id);
    assert_eq!(
        listed[0].last_opened_at,
        Some(Timestamp::from_millis(1_000_010))
    );

    // An open vault, here or in another tab, is not deleted.
    let (kind, code) = f.err(Request::DeleteVault {
        vault_id: first.vault_id,
    });
    assert_eq!((kind, code), (ErrorKind::Busy, ErrorCode::VaultInUse));
    f.host.state().elsewhere.insert(second.vault_id);
    let (kind, code) = f.err(Request::DeleteVault {
        vault_id: second.vault_id,
    });
    assert_eq!((kind, code), (ErrorKind::Busy, ErrorCode::VaultInUse));
    f.host.state().elsewhere.clear();

    f.ok(Request::DeleteVault {
        vault_id: second.vault_id,
    });
    assert_eq!(f.vaults().len(), 1);
    assert!(!f.host.state().disks.contains_key(&second.vault_id));
    let (kind, code) = f.err(Request::DeleteVault {
        vault_id: second.vault_id,
    });
    assert_eq!((kind, code), (ErrorKind::NotFound, ErrorCode::Vault));

    // Closed, it can be deleted.
    f.ok(Request::CloseVault);
    assert!(f.host.state().held.is_empty(), "closing releases the lock");
    f.ok(Request::DeleteVault {
        vault_id: first.vault_id,
    });
    assert_eq!(f.vaults(), Vec::<VaultSummary>::new());
    assert!(f.host.state().disks.is_empty());
}

#[test]
fn a_listing_finishes_what_a_crash_left() {
    let mut f = Fixture::new();
    let kept = f.create("Kept");
    let env = f.host.env();
    let crashed = VaultId::generate(&*env);
    let busy = VaultId::generate(&*env);
    for (vault_id, status) in [
        (crashed, RegistryStatus::Creating),
        (busy, RegistryStatus::Deleting),
    ] {
        f.host.state().rows.insert(
            vault_id,
            RegistryRow {
                vault_id,
                name: "half".into(),
                created_at: env.now(),
                last_opened_at: None,
                status,
            },
        );
    }
    // Another tab is still deleting `busy`: its row stays.
    f.host.state().elsewhere.insert(busy);
    let listed = f.vaults();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].vault_id, kept.vault_id);
    let rows: Vec<_> = f.host.state().rows.keys().copied().collect();
    assert!(
        !rows.contains(&crashed),
        "a free half-made vault is removed"
    );
    assert!(rows.contains(&busy), "a locked one is left to its tab");
    assert!(f.host.state().held.is_empty());
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one vault's whole life, step by step"
)]
fn an_open_vault_serves_the_tree_content_and_folders_and_survives_a_reopen() {
    let mut f = Fixture::new();
    let vault = f.create("My vault");
    let Reply::VaultInfo { value: info } = f.open(vault.vault_id).expect("opens") else {
        panic!()
    };
    assert_eq!(info.vault_id, vault.vault_id);
    assert_eq!(info.name, "My vault");
    assert!(f.host.state().held.contains(&vault.vault_id));

    let Reply::Subscribed { value: sub } = f.ok(Request::Subscribe) else {
        panic!()
    };
    f.events(sub);

    // Folder and note; their events are posted before the reply.
    f.ok(Request::CreateFolder {
        path: path("Notes"),
    });
    assert!(
        f.events(sub)
            .iter()
            .any(|e| matches!(e, Event::FolderCreated { path: p, .. } if p.as_str() == "Notes")),
    );
    let note = f.entry(Request::CreateNote {
        path: path("Notes/Plan.md"),
        text: "# Plan\n\nFirst draft.\n".into(),
    });
    assert!(
        f.events(sub)
            .iter()
            .any(|e| matches!(e, Event::EntryCreated { entry, .. } if entry.id == note.id))
    );
    let other = f.entry(Request::CreateNote {
        path: path("Ideas.md"),
        text: "See [[Plan]] and [p](Notes/Plan.md).\n".into(),
    });

    assert_eq!(
        f.listing(None),
        (vec!["Notes".to_owned()], vec!["Ideas.md".to_owned()])
    );
    assert_eq!(
        f.listing(Some("Notes")),
        (vec![], vec!["Notes/Plan.md".to_owned()])
    );
    assert_eq!(f.id_for("Notes/Plan.md"), Some(note.id));
    assert_eq!(f.id_for("Nope.md"), None);
    assert_eq!(
        f.entry(Request::Entry { id: note.id }).path.as_str(),
        "Notes/Plan.md"
    );
    assert_eq!(f.text(note.id), "# Plan\n\nFirst draft.\n");

    // An edit saved as a whole file.
    let edited = "# Plan\n\nSecond draft with #tag.\n";
    f.entry(Request::WriteFile {
        path: path("Notes/Plan.md"),
        bytes: edited.as_bytes().to_vec(),
        overwrite: true,
        modified: None,
    });
    assert_eq!(f.text(note.id), edited);
    let Reply::Bytes { value: bytes } = f.ok(Request::ReadBytes { id: note.id }) else {
        panic!()
    };
    assert_eq!(bytes, edited.as_bytes());
    let Reply::NoteMetadata { value: meta } = f.ok(Request::Metadata { id: note.id }) else {
        panic!()
    };
    assert_eq!(meta.headings[0].text, "Plan");
    assert_eq!(meta.tags[0].name, "tag");

    // Storage holds the note's file, the folder, and the empty note.
    let Reply::FileList { value: files } = f.ok(Request::ListFiles {
        dir: None,
        recursive: true,
    }) else {
        panic!()
    };
    let listed: Vec<_> = files
        .entries
        .iter()
        .map(|e| (e.path.as_str().to_owned(), e.kind))
        .collect();
    for want in [
        ("Notes".to_owned(), EntryKind::Dir),
        ("Notes/Plan.md".to_owned(), EntryKind::File),
        ("Ideas.md".to_owned(), EntryKind::File),
    ] {
        assert!(listed.contains(&want), "{want:?} in {listed:?}");
    }

    // Rename a note and a folder; the note keeps its id, and links to it follow (P1-08a).
    let renamed = f.entry(Request::Rename {
        id: note.id,
        to: path("Notes/Roadmap.md"),
        options: RenameOptions { update_links: true },
    });
    assert_eq!(
        f.text(other.id),
        "See [[Roadmap]] and [p](Notes/Roadmap.md).\n"
    );
    assert_eq!(renamed.id, note.id);
    assert!(f.events(sub).iter().any(|e| matches!(
        e,
        Event::EntryRenamed { entry, from, .. }
            if entry.path.as_str() == "Notes/Roadmap.md" && from.as_str() == "Notes/Plan.md"
    )));
    f.ok(Request::RenameFolder {
        from: path("Notes"),
        to: path("Work"),
        options: RenameOptions { update_links: true },
    });
    assert_eq!(f.id_for("Work/Roadmap.md"), Some(note.id));
    assert_eq!(
        f.text(other.id),
        "See [[Roadmap]] and [p](Work/Roadmap.md).\n"
    );
    assert_eq!(f.id_for("Notes/Roadmap.md"), None);

    // Delete a note, make and delete a folder.
    f.ok(Request::Delete {
        id: other.id,
        mode: DeleteMode::Trash,
    });
    assert!(
        f.events(sub)
            .iter()
            .any(|e| matches!(e, Event::EntryDeleted { id, .. } if *id == other.id))
    );
    assert_eq!(f.id_for("Ideas.md"), None);
    f.ok(Request::CreateFolder { path: path("Old") });
    f.ok(Request::DeleteFolder {
        path: path("Old"),
        mode: DeleteMode::Permanent,
    });
    let (folders, files) = f.listing(None);
    assert_eq!(folders, ["Work"]);
    assert!(files.is_empty(), "{files:?}");

    // A note at a taken path is refused.
    let (kind, _) = f.err(Request::CreateNote {
        path: path("Work/Roadmap.md"),
        text: String::new(),
    });
    assert_eq!(kind, ErrorKind::AlreadyExists);

    // Close and open again: everything is still there.
    f.ok(Request::Unsubscribe { sub });
    f.ok(Request::CloseVault);
    assert!(f.host.state().held.is_empty());
    assert!(f.host.state().open.is_empty());
    let (kind, code) = f.err(Request::List { dir: None });
    assert_eq!((kind, code), (ErrorKind::Closed, ErrorCode::VaultClosed));
    f.open(vault.vault_id).expect("opens again");
    assert_eq!(f.listing(None).0, ["Work"]);
    let id = f
        .id_for("Work/Roadmap.md")
        .expect("the note is still there");
    assert_eq!(id, note.id);
    assert_eq!(f.text(id), edited);
}

#[test]
fn a_vault_open_elsewhere_is_busy_and_one_vault_is_served_at_a_time() {
    let mut f = Fixture::new();
    let a = f.create("A");
    let b = f.create("B");

    // Another tab leads `a`: this one is told so, and holds nothing.
    f.host.state().elsewhere.insert(a.vault_id);
    let error = f.open(a.vault_id).expect_err("busy");
    assert_eq!(
        (error.kind(), error.fields().code),
        (ErrorKind::Busy, ErrorCode::VaultInUse)
    );
    assert!(error.fields().retryable);
    assert!(f.host.state().held.is_empty());
    f.host.state().elsewhere.clear();

    // An unknown vault.
    let env = f.host.env();
    let error = f.open(VaultId::generate(&*env)).expect_err("unknown");
    assert_eq!(
        (error.kind(), error.fields().code),
        (ErrorKind::NotFound, ErrorCode::Vault)
    );

    f.open(a.vault_id).expect("opens");
    // A second client of the same vault attaches; another vault is a mismatch.
    let Ok(Reply::VaultInfo { value }) = f.send_from(
        "tab-b",
        Request::OpenVault {
            spec: StorageSpec::Browser {
                vault_id: a.vault_id,
            },
            options: VaultOptions::default(),
        },
    ) else {
        panic!()
    };
    assert_eq!(value.vault_id, a.vault_id);
    let error = f.open(b.vault_id).expect_err("mismatch");
    assert_eq!(
        (error.kind(), error.fields().code),
        (ErrorKind::Invalid, ErrorCode::VaultMismatch)
    );

    // Subscriptions belong to their client.
    let Reply::Subscribed { value: sub } = f.ok(Request::Subscribe) else {
        panic!()
    };
    let Err(error) = f.send_from("tab-b", Request::Unsubscribe { sub }) else {
        panic!("another client's subscription")
    };
    assert_eq!(error.fields().code, ErrorCode::Subscription);

    // The vault closes when its last client is gone, and the lock is released.
    f.ok(Request::CloseVault);
    assert!(
        f.host.state().held.contains(&a.vault_id),
        "tab-b is still attached"
    );
    let core = &f.core;
    f.host
        .env
        .run_until(core.client_gone("tab-b"), 100_000)
        .unwrap();
    assert!(f.host.state().held.is_empty());
    assert!(f.host.state().open.is_empty());
    f.open(b.vault_id).expect("another vault opens now");
}

#[test]
fn a_memory_vault_needs_no_registry() {
    let mut f = Fixture::new();
    let Ok(Reply::VaultInfo { value }) = f.send(Request::OpenVault {
        spec: StorageSpec::Memory,
        options: VaultOptions::default(),
    }) else {
        panic!()
    };
    assert_eq!(value.name, "");
    let note = f.entry(Request::CreateNote {
        path: path("Scratch.md"),
        text: "hi".into(),
    });
    assert_eq!(f.text(note.id), "hi");
    assert!(f.host.state().rows.is_empty());
    assert!(f.host.state().held.is_empty());
    f.ok(Request::CloseVault);
    let (kind, code) = f.err(Request::OpenVault {
        spec: StorageSpec::Folder {
            path: "/tmp/vault".into(),
        },
        options: VaultOptions::default(),
    });
    assert_eq!(
        (kind, code),
        (ErrorKind::Unsupported, ErrorCode::Capability)
    );
}

#[test]
fn requests_left_to_later_rows_are_unsupported() {
    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    let note = f.entry(Request::CreateNote {
        path: path("a.md"),
        text: String::new(),
    });
    assert_eq!(
        f.err(Request::WriteFileBegin {
            path: path("a.bin"),
            overwrite: false,
            modified: None,
        }),
        (ErrorKind::Unsupported, ErrorCode::Capability)
    );
    // The document requests (P1-05a) reach the vault this dispatcher opened.
    assert!(matches!(
        f.ok(Request::OpenDoc { id: note.id }),
        Reply::DocSnapshot { .. }
    ));
}

#[test]
fn files_are_read_in_ranges_by_path() {
    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    f.ok(Request::CreateFolder {
        path: path(".obsidian"),
    });
    let data: Vec<u8> = (0..=255u8).cycle().take(10_000).collect();
    for p in [".obsidian/app.json", "pic.bin"] {
        f.entry(Request::WriteFile {
            path: path(p),
            bytes: data.clone(),
            overwrite: false,
            modified: None,
        });
    }
    f.entry(Request::CreateNote {
        path: path("a.md"),
        text: "hello".into(),
    });
    let read =
        |f: &mut Fixture, p: &str, offset: u64, len: u32| match f.ok(Request::ReadFileRange {
            path: path(p),
            offset,
            len,
        }) {
            Reply::Bytes { value } => value,
            other => panic!("{other:?}"),
        };
    // Ranges of a dot-folder's file and an attachment put the file back together.
    for p in [".obsidian/app.json", "pic.bin"] {
        let mut all = Vec::new();
        loop {
            let part = read(&mut f, p, all.len() as u64, 3_000);
            if part.is_empty() {
                break;
            }
            assert!(part.len() <= 3_000);
            all.extend(part);
        }
        assert_eq!(all, data, "{p}");
    }
    assert_eq!(read(&mut f, "a.md", 1, 3), b"ell");
    assert_eq!(read(&mut f, "a.md", 99, 3), b"");
    assert_eq!(read(&mut f, "a.md", 0, 0), b"");
    // No file there.
    assert_eq!(
        f.err(Request::ReadFileRange {
            path: path("missing.md"),
            offset: 0,
            len: 4,
        })
        .0,
        ErrorKind::NotFound
    );
    // A folder is not a file.
    assert_eq!(
        f.err(Request::ReadFileRange {
            path: path(".obsidian"),
            offset: 0,
            len: 4,
        })
        .0,
        ErrorKind::Invalid
    );
}

/// How a batched read went: its bytes, or its error's kind and code.
type ReadOutcome = (u32, Option<(ErrorKind, ErrorCode)>);

/// `readFiles` of `reads`: the results and the bytes.
fn read_files(f: &mut Fixture, reads: &[(&str, u64, u32)]) -> (Vec<ReadOutcome>, Vec<u8>) {
    let reads = reads
        .iter()
        .map(|&(p, offset, len)| FileRead {
            path: path(p),
            offset,
            len,
        })
        .collect();
    match f.ok(Request::ReadFiles { reads }) {
        Reply::FileBatch { value } => (
            value
                .results
                .iter()
                .map(|r| (r.len, r.error.as_ref().map(|e| (e.kind(), e.fields().code))))
                .collect(),
            value.bytes,
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn many_files_are_read_in_one_request() {
    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    f.ok(Request::CreateFolder {
        path: path(".obsidian"),
    });
    let data: Vec<u8> = (0..=255u8).cycle().take(10_000).collect();
    f.entry(Request::WriteFile {
        path: path(".obsidian/app.json"),
        bytes: data.clone(),
        overwrite: false,
        modified: None,
    });
    for (p, text) in [("a.md", "hello"), ("b.md", "world!"), ("empty.md", "")] {
        f.entry(Request::CreateNote {
            path: path(p),
            text: text.into(),
        });
    }
    // Packed in order; a range, a read past the end, and a dot-folder's file.
    let (results, bytes) = read_files(
        &mut f,
        &[
            ("a.md", 0, 6),
            ("b.md", 1, 3),
            ("empty.md", 0, 1),
            ("a.md", 99, 3),
            (".obsidian/app.json", 9_990, 100),
        ],
    );
    assert_eq!(
        results,
        [(5, None), (3, None), (0, None), (0, None), (10, None)]
    );
    let mut want = b"helloorl".to_vec();
    want.extend(&data[9_990..]);
    assert_eq!(bytes, want);
    // No reads, no results.
    assert_eq!(read_files(&mut f, &[]), (vec![], vec![]));
    // A missing file or a folder fails its own entry; the others are served.
    let (results, bytes) = read_files(
        &mut f,
        &[
            ("a.md", 0, 5),
            ("missing.md", 0, 4),
            (".obsidian", 0, 4),
            ("b.md", 0, 6),
        ],
    );
    assert_eq!(
        results,
        [
            (5, None),
            (0, Some((ErrorKind::NotFound, ErrorCode::File))),
            (0, Some((ErrorKind::Invalid, ErrorCode::IsADirectory))),
            (6, None),
        ]
    );
    assert_eq!(bytes, b"helloworld!");
    // A file read at its listed size changed meanwhile: it is read as it is now, or fails
    // alone if it is gone.
    let listed = read_files(&mut f, &[("a.md", 0, 6), ("b.md", 0, 7)]);
    assert_eq!(listed.1, b"helloworld!");
    f.entry(Request::WriteFile {
        path: path("a.md"),
        bytes: b"changed meanwhile".to_vec(),
        overwrite: true,
        modified: None,
    });
    let id = f.id_for("b.md").unwrap();
    f.ok(Request::Delete {
        id,
        mode: DeleteMode::Permanent,
    });
    let (results, bytes) = read_files(&mut f, &[("a.md", 0, 6), ("b.md", 0, 7), ("a.md", 8, 99)]);
    assert_eq!(
        results,
        [
            (6, None),
            (0, Some((ErrorKind::NotFound, ErrorCode::File))),
            (9, None)
        ]
    );
    assert_eq!(bytes, b"changemeanwhile");
}

#[test]
fn a_batch_of_reads_is_capped_by_bytes_and_by_count() {
    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    let cap = READ_FILES_MAX_BYTES;
    let big: Vec<u8> = (0..=255u8).cycle().take(cap as usize).collect();
    for p in ["one.bin", "two.bin"] {
        f.entry(Request::WriteFile {
            path: path(p),
            bytes: big.clone(),
            overwrite: false,
            modified: None,
        });
    }
    f.entry(Request::CreateNote {
        path: path("s.md"),
        text: "small".into(),
    });
    // The sum of the lens decides, not the bytes read: the first takes the whole allowance,
    // so the rest wait for the caller's next request.
    let (results, bytes) = read_files(&mut f, &[("one.bin", 0, cap), ("s.md", 0, 5)]);
    assert_eq!(results, [(cap, None)]);
    assert_eq!(bytes, big);
    // Two reads that fit together are served together, and one that does not stops the
    // batch, with the reads after it, though a later one would have fitted.
    let (results, _) = read_files(
        &mut f,
        &[("s.md", 0, cap - 10), ("two.bin", 0, 11), ("s.md", 0, 5)],
    );
    assert_eq!(results, [(5, None)]);
    // A read over the cap fails alone and takes none of the allowance.
    let (results, bytes) = read_files(&mut f, &[("one.bin", 0, cap + 1), ("s.md", 0, 5)]);
    assert_eq!(
        results,
        [
            (0, Some((ErrorKind::Invalid, ErrorCode::BadMessage))),
            (5, None)
        ]
    );
    assert_eq!(bytes, b"small");
    // At most READ_FILES_MAX_COUNT reads are served.
    let many: Vec<(&str, u64, u32)> = vec![("s.md", 0, 5); READ_FILES_MAX_COUNT + 10];
    let (results, bytes) = read_files(&mut f, &many);
    assert_eq!(results.len(), READ_FILES_MAX_COUNT);
    assert_eq!(bytes.len(), 5 * READ_FILES_MAX_COUNT);
}

#[test]
fn document_sessions_follow_the_open_vault() {
    use yrs::updates::decoder::Decode;
    use yrs::{GetString, ReadTxn, Text, Transact, Update};

    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    f.send_from(
        "tab-b",
        Request::OpenVault {
            spec: StorageSpec::Browser {
                vault_id: vault.vault_id,
            },
            options: VaultOptions::default(),
        },
    )
    .expect("a second client attaches");
    let note = f.entry(Request::CreateNote {
        path: path("a.md"),
        text: "a".into(),
    });
    let open_doc = |f: &mut Fixture, client: &str| {
        let Ok(Reply::DocSnapshot { value }) =
            f.send_from(client, Request::OpenDoc { id: note.id })
        else {
            panic!("a snapshot")
        };
        value
    };
    let (mine, theirs) = (open_doc(&mut f, TAB), open_doc(&mut f, "tab-b"));

    // tab-b types; once answered, the edit is the vault's.
    let doc = crate::model::client::new_doc("editor", yrs::ClientID::new(500));
    doc.transact_mut()
        .apply_update(Update::decode_v1(&theirs.update).unwrap())
        .unwrap();
    let text = doc.get_or_insert_text(crate::model::TEXT_ROOT);
    let apply = |f: &mut Fixture, client: &str, s: &crate::api::DocSnapshot, at: u32, what| {
        let before = doc.transact().state_vector();
        text.insert(&mut doc.transact_mut(), at, what);
        let update = doc.transact().encode_diff_v1(&before);
        f.send_from(
            client,
            Request::ApplyUpdate {
                session: s.session,
                lineage: s.lineage,
                update,
            },
        )
    };
    assert_eq!(apply(&mut f, "tab-b", &theirs, 1, "b"), Ok(Reply::Unit));
    assert_eq!(text.get_string(&doc.transact()), "ab");

    // TAB closes the vault: its session ends, tab-b's goes on.
    f.ok(Request::CloseVault);
    let Err(error) = f.send_from(
        TAB,
        Request::CloseDoc {
            session: mine.session,
        },
    ) else {
        panic!("TAB's session is gone")
    };
    assert_eq!(error.fields().code, ErrorCode::Session);
    assert_eq!(apply(&mut f, "tab-b", &theirs, 2, "c"), Ok(Reply::Unit));

    // tab-b goes too: the vault closes, and the edits are on its disk.
    let core = &f.core;
    f.host
        .env
        .run_until(core.client_gone("tab-b"), 100_000)
        .unwrap();
    assert!(f.host.state().held.is_empty());
    assert!(
        apply(&mut f, "tab-b", &theirs, 3, "d").is_err(),
        "no session survives its vault"
    );
    f.open(vault.vault_id).unwrap();
    assert_eq!(f.text(note.id), "abc");
}

#[test]
fn link_queries_are_served_through_the_dispatcher() {
    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    let mut make = |p: &str, text: &str| {
        f.entry(Request::CreateNote {
            path: path(p),
            text: text.to_owned(),
        })
    };
    let target = make(
        "Target.md",
        "---\naliases: [Goal]\n---\n# Target\n\n## Part\n\nbody\n",
    );
    let source = make("Source.md", "[[Target#Part]]\n");

    let wanted = |path: &str, heading: Option<&str>| crate::api::LinkTarget {
        path: path.to_owned(),
        heading: heading.map(str::to_owned),
        block: None,
    };
    let Reply::ResolvedTargets { value } = f.ok(Request::ResolveLinks {
        from: source.id,
        targets: vec![wanted("Target", Some("Part")), wanted("Nope", None)],
    }) else {
        panic!("resolved targets")
    };
    assert_eq!(value.len(), 2);
    assert!(matches!(
        value[0].resolution,
        crate::api::Resolution::Resolved { id, fragment: crate::api::Fragment::Heading, .. } if id == target.id
    ));
    assert!(value[0].range.is_some());
    assert_eq!(value[1].resolution, crate::api::Resolution::Unresolved);

    let Reply::LinkSuggestions { value } = f.ok(Request::SuggestLinks {
        from: source.id,
        query: "go".to_owned(),
        limit: 10,
    }) else {
        panic!("link suggestions")
    };
    let inserts: Vec<_> = value.iter().map(|s| s.insert.as_str()).collect();
    assert_eq!(inserts, ["Target|Goal"]);
}

#[test]
fn kanban_boards_are_read_and_edited_through_the_dispatcher() {
    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    let board_text = "---\n\nkanban-plugin: board\n\n---\n\n## A\n\n- [ ] one\n- [ ] two\n\n\n\n## B\n\n**Complete**\n\n\n\n";
    let board = f.entry(Request::CreateNote {
        path: path("Board.md"),
        text: board_text.to_owned(),
    });
    let plain = f.entry(Request::CreateNote {
        path: path("Plain.md"),
        text: "# Plain\n".to_owned(),
    });

    let Reply::KanbanBoard { value } = f.ok(Request::KanbanBoard { id: plain.id }) else {
        panic!("board")
    };
    assert_eq!(value, None);
    let Reply::KanbanBoard { value } = f.ok(Request::KanbanBoard { id: board.id }) else {
        panic!("board")
    };
    let read = value.expect("a board");
    assert_eq!(read.lanes.len(), 2);
    assert_eq!(read.lanes[0].cards[1].text, "two");

    let op = crate::api::KanbanOp::MoveCard {
        from_lane: 0,
        from_card: 0,
        to_lane: 1,
        to_card: 0,
    };
    let Reply::KanbanBoard { value } = f.ok(Request::KanbanEdit {
        id: board.id,
        rev: read.rev.clone(),
        op: op.clone(),
    }) else {
        panic!("board")
    };
    let moved = value.expect("a board");
    assert_eq!(moved.lanes[1].cards[0].text, "one");
    assert!(moved.lanes[1].cards[0].checked);
    assert_eq!(
        f.text(board.id),
        "---\n\nkanban-plugin: board\n\n---\n\n## A\n\n- [ ] two\n\n\n\n## B\n\n**Complete**\n- [x] one\n\n\n\n"
    );

    // The old revision is stale; a note that is no board and a bad position are invalid.
    assert_eq!(
        f.err(Request::KanbanEdit {
            id: board.id,
            rev: read.rev.clone(),
            op: op.clone(),
        }),
        (ErrorKind::Conflict, ErrorCode::BoardChanged)
    );
    assert_eq!(
        f.err(Request::KanbanEdit {
            id: plain.id,
            rev: read.rev,
            op,
        }),
        (ErrorKind::Invalid, ErrorCode::NotABoard)
    );
    assert_eq!(
        f.err(Request::KanbanEdit {
            id: board.id,
            rev: moved.rev,
            op: crate::api::KanbanOp::MoveLane { from: 0, to: 7 },
        }),
        (ErrorKind::Invalid, ErrorCode::BadBoardEdit)
    );
}

#[test]
fn properties_are_read_and_edited_through_the_dispatcher() {
    use crate::api::{PropertyKind, PropertyOp};
    use crate::markdown::PropertyValue;
    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    let note = f.entry(Request::CreateNote {
        path: path("N.md"),
        text: "---\ntags: [a]\n---\nBody\n".to_owned(),
    });
    let Reply::NoteProperties { value } = f.ok(Request::Properties { id: note.id }) else {
        panic!("properties")
    };
    assert_eq!(value.properties[0].kind, PropertyKind::List);
    let Reply::NoteProperties { value } = f.ok(Request::PropertyEdit {
        id: note.id,
        op: PropertyOp::Set {
            name: "n".to_owned(),
            value: PropertyValue::Integer(3),
        },
    }) else {
        panic!("properties")
    };
    assert_eq!(value.properties[1].kind, PropertyKind::Number);
    assert_eq!(f.text(note.id), "---\ntags: [a]\nn: 3\n---\nBody\n");
    assert_eq!(
        f.err(Request::PropertyEdit {
            id: note.id,
            op: PropertyOp::Delete {
                name: "zz".to_owned()
            },
        }),
        (ErrorKind::Invalid, ErrorCode::BadPropertyEdit)
    );
}

#[test]
fn proposals_are_made_listed_accepted_in_part_and_rejected_through_the_dispatcher() {
    use crate::api::{EditRequest, HunkState, ProposedEdit, TextEdit};
    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    let base = "one\ntwo\nthree\nfour\n";
    let note = f.entry(Request::CreateNote {
        path: path("Plan.md"),
        text: base.to_owned(),
    });
    let edit = |old: &str, new: &str| TextEdit {
        old: old.to_owned(),
        new: new.to_owned(),
    };
    let proposed = |f: &mut Fixture, request: Request| match f.ok(request) {
        Reply::ProposedEdit { value } => value,
        other => panic!("{other:?}"),
    };
    let listed = |f: &mut Fixture, file| match f.ok(Request::Proposals { file }) {
        Reply::ProposedEdits { value } => value,
        other => panic!("{other:?}"),
    };
    let p = proposed(
        &mut f,
        Request::ProposeEdit {
            id: note.id,
            request: EditRequest {
                edits: vec![edit("one", "ONE"), edit("two", "TWO"), edit("four", "FOUR")],
                append: None,
                summary: Some("Shout".to_owned()),
            },
        },
    );
    assert_eq!(p.hunks.len(), 3);
    assert_eq!(f.text(note.id), base, "a proposal leaves the note alone");
    assert_eq!(listed(&mut f, None), core::slice::from_ref(&p));
    assert_eq!(listed(&mut f, Some(note.id)), core::slice::from_ref(&p));
    assert_eq!(proposed(&mut f, Request::Proposal { id: p.id }), p);

    // Part of it: hunk 1 only.
    let q = proposed(
        &mut f,
        Request::AcceptEdit {
            id: p.id,
            hunks: Some(vec![1]),
        },
    );
    let states = |q: &ProposedEdit| q.hunks.iter().map(|h| h.state).collect::<Vec<_>>();
    assert_eq!(
        states(&q),
        [HunkState::Open, HunkState::Accepted, HunkState::Open]
    );
    assert_eq!(f.text(note.id), "one\nTWO\nthree\nfour\n");

    // An index the proposal has no hunk for is invalid; the note is as it was.
    assert_eq!(
        f.err(Request::AcceptEdit {
            id: p.id,
            hunks: Some(vec![9]),
        }),
        (ErrorKind::Invalid, ErrorCode::BadMessage)
    );
    // The user's edit on hunk 2's line makes it stale: the error names it, nothing is
    // written, and the proposal reads it as stale.
    f.ok(Request::WriteFile {
        path: path("Plan.md"),
        bytes: b"one\nTWO\nthree\nfour!\n".to_vec(),
        overwrite: true,
        modified: None,
    });
    let error = f
        .send(Request::AcceptEdit {
            id: p.id,
            hunks: Some(vec![0, 2]),
        })
        .unwrap_err();
    assert_eq!(
        (error.kind(), error.fields().code),
        (ErrorKind::Conflict, ErrorCode::ProposalStale)
    );
    assert_eq!(error.fields().detail, Some("2"));
    assert_eq!(f.text(note.id), "one\nTWO\nthree\nfour!\n");
    let q = proposed(&mut f, Request::Proposal { id: p.id });
    assert_eq!(
        states(&q),
        [HunkState::Open, HunkState::Accepted, HunkState::Stale]
    );

    // Hunk 0 alone is fine; then the rest is rejected.
    proposed(
        &mut f,
        Request::AcceptEdit {
            id: p.id,
            hunks: Some(vec![0]),
        },
    );
    assert_eq!(f.text(note.id), "ONE\nTWO\nthree\nfour!\n");
    let q = proposed(&mut f, Request::RejectEdit { id: p.id });
    assert!(q.closed);
    assert_eq!(
        states(&q),
        [
            HunkState::Accepted,
            HunkState::Accepted,
            HunkState::Rejected
        ]
    );
    assert_eq!(f.text(note.id), "ONE\nTWO\nthree\nfour!\n");
}

#[test]
#[allow(clippy::too_many_lines, reason = "one request per index query")]
fn index_queries_are_served_through_the_dispatcher() {
    let mut f = Fixture::new();
    let vault = f.create("V");
    f.open(vault.vault_id).unwrap();
    let make = |f: &mut Fixture, p: &str, text: &str| {
        f.entry(Request::CreateNote {
            path: path(p),
            text: text.to_owned(),
        })
    };
    let target = make(
        &mut f,
        "Target.md",
        "---\naliases: [Goal]\ntags: [a/b]\n---\n# Target\n\n## Part\n\n- [ ] do #a/c\n",
    );
    let source = make(
        &mut f,
        "Source.md",
        "# Source\n\nSee [[Target#Part|part]], [[Nowhere]] and the goal.\n",
    );

    let Reply::LinkRefs { value } = f.ok(Request::Backlinks { id: target.id }) else {
        panic!("link refs")
    };
    assert_eq!(value.len(), 1);
    assert_eq!(value[0].from, source.id);
    assert_eq!(value[0].target.heading.as_deref(), Some("Part"));
    assert_eq!(value[0].alias.as_deref(), Some("part"));
    assert_eq!(
        value[0].to_path.as_ref().map(crate::api::VaultPath::as_str),
        Some("Target.md")
    );

    let Reply::LinkRefs { value } = f.ok(Request::OutgoingLinks { id: source.id }) else {
        panic!("link refs")
    };
    assert_eq!(value.len(), 2);
    let Reply::LinkRefs { value } = f.ok(Request::UnresolvedLinks { id: None }) else {
        panic!("link refs")
    };
    assert_eq!(value.len(), 1);
    assert_eq!(value[0].target.path, "Nowhere");

    let Reply::Mentions { value } = f.ok(Request::UnlinkedMentions { id: target.id }) else {
        panic!("mentions")
    };
    assert_eq!(value.len(), 1);
    assert_eq!(value[0].name, "Goal");

    let Reply::TagCounts { value } = f.ok(Request::Tags) else {
        panic!("tags")
    };
    let tags: Vec<_> = value.iter().map(|t| (t.name.as_str(), t.count)).collect();
    assert_eq!(tags, [("a", 2), ("a/b", 1), ("a/c", 1)]);
    let Reply::FileRefs { value } = f.ok(Request::FilesWithTag { tag: "#A".into() }) else {
        panic!("files")
    };
    assert_eq!(value.len(), 1);

    let Reply::AliasRefs { value } = f.ok(Request::Aliases { id: None }) else {
        panic!("aliases")
    };
    assert_eq!(value[0].alias, "Goal");
    let Reply::Headings { value } = f.ok(Request::Outline { id: target.id }) else {
        panic!("headings")
    };
    let outline: Vec<_> = value.iter().map(|h| (h.level, h.text.as_str())).collect();
    assert_eq!(outline, [(1, "Target"), (2, "Part")]);
    let Reply::TaskRefs { value } = f.ok(Request::Tasks {
        id: Some(target.id),
    }) else {
        panic!("tasks")
    };
    assert_eq!(value[0].task.text, "do #a/c");
    let Reply::SearchHits { value } = f.ok(Request::Search {
        query: "targ".into(),
        limit: 10,
    }) else {
        panic!("hits")
    };
    assert_eq!(value[0].title, "Target");
    let Reply::QueryResult { value } = f.ok(Request::Query {
        request: crate::api::QueryRequest {
            query: "file:targ OR path:/^Nowhere/".into(),
            match_case: false,
            order: crate::api::QueryOrder::Path,
            limit: 10,
        },
    }) else {
        panic!("query")
    };
    let crate::api::QueryReply::Hits { hits, truncated } = value else {
        panic!("hits")
    };
    assert_eq!((hits[0].title.as_str(), truncated), ("Target", false));
    let Reply::QueryResult { value } = f.ok(Request::Query {
        request: crate::api::QueryRequest {
            query: "block:x".into(),
            match_case: false,
            order: crate::api::QueryOrder::Best,
            limit: 10,
        },
    }) else {
        panic!("query")
    };
    assert!(matches!(value, crate::api::QueryReply::Invalid { .. }));
    let Reply::Graph { value } = f.ok(Request::Graph {
        options: crate::api::GraphOptions::default(),
    }) else {
        panic!("graph")
    };
    let nodes: Vec<_> = value.nodes.iter().map(|n| n.label.as_str()).collect();
    assert_eq!(nodes, ["Source", "Target", "Nowhere"]);
    let edges: Vec<_> = value.edges.iter().map(|e| (e.source, e.target)).collect();
    assert_eq!(edges, [(0, 1), (0, 2)]);

    // An id the vault does not know is not found; with no vault open, so is the vault.
    let missing = crate::protocol::samples::other_file_id();
    assert_eq!(
        f.err(Request::Backlinks { id: missing }),
        (ErrorKind::NotFound, ErrorCode::File)
    );
    f.ok(Request::CloseVault);
    assert_eq!(
        f.err(Request::Tags),
        (ErrorKind::Closed, ErrorCode::VaultClosed)
    );
}
