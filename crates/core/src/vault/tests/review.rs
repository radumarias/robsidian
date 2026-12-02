//! The tests the finished diff's review asked for (docs/design/document-model-impl-plan.md,
//! "Diff review"): memory never ahead of private state, bytes writes through the op log,
//! case-only renames, closing, a document that cannot be read, the guard, the flush's
//! backoff, folders, and the events after a folder rename.

use std::collections::{BTreeMap, BTreeSet};

use super::extra::{crash_sweep_by, outcome};
use super::*;
use crate::api::{DeleteMode, ErrorCode, ErrorKind, Event, FileId, VaultState};
use crate::storage::{MemoryOptions, OpKind, StorageErrorKind};
use crate::vault::replica::SyncItem;
use crate::vault::testkit::{exchange, send};

fn note(d: &Device, path: &str, text: &str) -> FileId {
    let id = d.create(path, text);
    d.settle();
    id
}

fn names(d: &Device) -> Vec<String> {
    d.tree().keys().cloned().collect()
}

fn warned(events: &[Event], code: ErrorCode) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, Event::Warning { error } if error.fields().code == code))
        .count()
}

fn paths(d: &Device) -> BTreeSet<String> {
    d.view().into_values().collect()
}

fn case_blind(env: &Arc<ManualEnv>) -> Device {
    Device::with(
        env,
        Backend::Memory,
        MemoryOptions {
            case_sensitive: false,
            ..MemoryOptions::default()
        },
        VaultOptions::default(),
    )
}

// MUST 1: a document changed in memory and not committed is loaded again.

#[test]
fn failed_mkdir_leaves_no_gap() {
    let env = env(201);
    let mut d = Device::new(&env, Backend::Memory);
    note(&d, "a.md", "a\n");
    d.memory
        .as_ref()
        .unwrap()
        .fail_next(OpKind::CreateDirAll, StorageErrorKind::Io);
    let written = d.run(
        d.vault
            .write_file(Device::path("Sub/x.bin"), vec![1, 2, 3], false, None),
    );
    assert!(written.is_err());
    let b = note(&d, "b.md", "b\n");
    d.restart();
    assert_eq!(paths(&d), BTreeSet::from(["a.md".into(), "b.md".into()]));
    assert_eq!(d.doc_text(b), "b\n");
    assert_eq!(d.op_rows(), 0);
}

#[test]
fn bad_remote_item_leaves_no_gap() {
    let env = env(202);
    let (a, mut b) = pair(&env, Backend::Memory);
    let id = note(&a, "a.md", "a\n");
    exchange(&a, &b);
    a.append(id, "A1\n");
    a.settle();
    let since = b.run(b.vault.replica_state()).unwrap();
    let mut items = a.run(a.vault.export_since(since)).unwrap();
    items.retain(|i| matches!(i, SyncItem::Note(n, _) if *n == id));
    assert_eq!(items.len(), 1);
    // The good update goes in memory, the next one cannot be read: nothing is stored.
    items.push(SyncItem::Note(id, vec![0xff, 0xff, 0xff]));
    assert!(b.run(b.vault.apply_remote(items)).is_err());
    // The editor holds what was committed; its edit is stored on that.
    b.append(id, "B1\n");
    b.settle();
    b.restart();
    let text = b.doc_text(id);
    assert_eq!(text, "a\nB1\n");
    // Sync sends A1 again.
    exchange(&a, &b);
    assert!(b.doc_text(id).contains("A1\n"), "{:?}", b.doc_text(id));
    assert!(b.doc_text(id).contains("B1\n"));
}

// MUST 2: bytes writes and their entry change go through the op log together.

#[test]
fn crash_sweep_attachment_create() {
    // A retried create makes a new id: the views are compared by path.
    crash_sweep_by(
        || {
            let d = Device::new(&env(205), Backend::Memory);
            note(&d, "a.md", "a\n");
            d
        },
        |d| d,
        |d| {
            let _ =
                d.run(
                    d.vault
                        .write_file(Device::path("Sub/x.bin"), vec![1, 2, 3, 4], false, None),
                );
        },
        |_| {},
        &[],
        |d| (paths(d), d.tree()),
    );
}

#[test]
fn crash_sweep_attachment_overwrite() {
    crash_sweep_by(
        || {
            let d = Device::new(&env(206), Backend::Memory);
            d.run(
                d.vault
                    .write_file(Device::path("x.bin"), vec![1, 2, 3], false, None),
            )
            .unwrap();
            d.settle();
            d
        },
        |d| d,
        |d| {
            let _ = d.run(
                d.vault
                    .write_file(Device::path("x.bin"), vec![9, 9], true, None),
            );
        },
        |_| {},
        &[],
        outcome,
    );
}

#[test]
fn attachment_onto_an_untracked_file() {
    let env = env(207);
    let d = Device::new(&env, Backend::Memory);
    d.write_outside("x.bin", b"theirs");
    let err = d
        .run(
            d.vault
                .write_file(Device::path("x.bin"), b"mine".to_vec(), false, None),
        )
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::AlreadyExists);
    // The file in the way is tracked now, and kept.
    assert_eq!(paths(&d), BTreeSet::from(["x.bin".into()]));
    assert_eq!(d.bytes("x.bin").unwrap(), b"theirs");
    let entry = d
        .run(
            d.vault
                .write_file(Device::path("x.bin"), b"mine".to_vec(), true, None),
        )
        .unwrap();
    assert_eq!(entry.path.as_str(), "x.bin");
    assert_eq!(d.bytes("x.bin").unwrap(), b"mine");
    assert_eq!(d.op_rows(), 0);
}

// MUST 3: a write whose closing commit failed is recovered before the next flow.

#[test]
fn failed_closing_commit_is_recovered_in_session() {
    let env = env(203);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "x.md", "Hello\n");
    d.insert(id, 5, "World!");
    // The flush: the op-log row commits, the file is written, the closing commit fails.
    d.state.fail_writes_after(1, 1);
    let flushed = d.run(async {
        let cx = d.vault.inner();
        let mut m = cx.model.lock().await;
        crate::vault::flush::flush_all(cx, &mut m).await
    });
    assert!(flushed.is_err());
    assert_eq!(d.file("x.md").as_deref(), Some("HelloWorld!\n"));
    // An edit inside the one just written, before anything else ran.
    d.insert(id, 6, "W");
    d.settle();
    let text = d.doc_text(id);
    assert_eq!(text, "HelloWWorld!\n");
    assert_eq!(text.matches("World!").count(), 1);
    assert_eq!(d.file("x.md").as_deref(), Some("HelloWWorld!\n"));
    assert_eq!(d.text(id), "HelloWWorld!\n");
    assert_eq!(d.op_rows(), 0);
}

#[test]
fn failed_recovery_turns_the_vault_read_only() {
    let env = env(208);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "x.md", "a\n");
    d.append(id, "b\n");
    // The closing commit fails, and so does every later write: the row stays.
    d.state.fail_writes_after(1, 100);
    let _ = d.run(async {
        let cx = d.vault.inner();
        let mut m = cx.model.lock().await;
        crate::vault::flush::flush_all(cx, &mut m).await
    });
    let events = d.events(|d| {
        let err = d
            .run(d.vault.create_note(Device::path("y.md"), "y\n".into()))
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::ReadOnlyVault);
    });
    assert!(
        events.iter().any(|e| matches!(e, Event::Warning { .. })),
        "{events:?}"
    );
    assert_eq!(d.op_rows(), 1);
}

// SHOULD 4: a rename by case only, outside, on storage that ignores case.

#[test]
fn case_only_outside_rename_keeps_the_file() {
    let env = env(209);
    let d = case_blind(&env);
    let id = note(&d, "a.md", "a\n");
    let b = note(&d, "b.md", "b\n");
    d.run(
        d.outside()
            .rename(&Device::path("a.md"), &Device::path("A.md"), false),
    )
    .unwrap();
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    assert_eq!(
        d.view(),
        BTreeMap::from([(id, "A.md".to_owned()), (b, "b.md".to_owned())])
    );
    assert_eq!(names(&d), vec!["A.md", "b.md"]);
    assert_eq!(d.doc_text(id), "a\n");
    // Looked at again under either spelling: nothing changes.
    for p in ["a.md", "A.md"] {
        d.run(d.vault.check_path(Device::path(p))).unwrap();
        d.settle();
        assert_eq!(names(&d), vec!["A.md", "b.md"]);
        assert_eq!(d.view().len(), 2);
    }
    d.append(id, "c\n");
    d.settle();
    assert_eq!(d.file("A.md").as_deref(), Some("a\nc\n"));
}

/// Renames `from` to `to` (by case only) with a crash at every step.
fn folder_case_rename_sweep(from: &'static str, to: &'static str) {
    crash_sweep_by(
        || {
            let d = case_blind(&env(210));
            d.run(d.vault.create_folder(Device::path("Work"))).unwrap();
            note(&d, "Docs/a.md", "a\n");
            d.settle();
            d
        },
        |d| d,
        |d| {
            let _ = d.run(d.vault.rename_folder(
                Device::path(from),
                Device::path(to),
                RenameOptions::default(),
            ));
        },
        |_| {},
        &[],
        |d| (d.view(), d.folders(), d.dirs(), d.tree()),
    );
}

#[test]
fn crash_sweep_folder_case_rename() {
    // An empty folder: the recovery must not take it as half moved and remove it.
    folder_case_rename_sweep("Work", "WORK");
    // A folder with a file.
    folder_case_rename_sweep("Docs", "DOCS");
}

// SHOULD 5: closing stops the background work.

#[test]
fn close_stops_the_scan() {
    let env = env(211);
    let mut d = Device::new(&env, Backend::Memory);
    let n = crate::vault::scan::BATCH * 3;
    for i in 0..n {
        d.write_outside(&format!("n{i:04}.md"), b"x\n");
    }
    d.reopen_unsettled();
    d.run(d.vault.close()).unwrap();
    d.settle();
    assert_eq!(d.vault.state(), VaultState::Closed);
    assert!(d.view().len() < n, "the scan went on: {}", d.view().len());
}

// SHOULD 6: one document that cannot be read, and a step that fails half way.

#[test]
fn unreadable_note_does_not_block_open() {
    let env = env(212);
    let mut d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    note(&d, "b.md", "b\n");
    d.run(d.vault.delete(id, DeleteMode::Trash)).unwrap();
    d.settle();
    let key = id.to_string();
    d.run(d.state.write(move |tx| -> crate::error::Result<()> {
        tx.execute("UPDATE dm_doc SET base = x'ff' WHERE doc = ?1", [&key])?;
        Ok(())
    }))
    .unwrap();
    d.restart();
    assert_eq!(paths(&d), BTreeSet::from(["b.md".into()]));
    assert!(d.run(async {
        d.vault
            .inner()
            .model
            .lock()
            .await
            .track
            .unreadable
            .contains(&id)
    }));
    // Warned once, not at every view.
    let events = d.events(|d| {
        note(d, "c.md", "c\n");
    });
    assert!(
        !events.iter().any(|e| matches!(e, Event::Warning { .. })),
        "{events:?}"
    );
}

#[test]
fn events_survive_a_step_that_failed() {
    let env = env(213);
    let d = Device::new(&env, Backend::Memory);
    d.write_outside("b.md", b"b\n");
    // A step that moved the view and stopped before its events.
    d.run(async {
        let cx = d.vault.inner();
        let mut m = cx.model.lock().await;
        crate::vault::scan::import_paths(cx, &mut m, vec![Device::path("b.md")])
            .await
            .unwrap();
        crate::vault::after::compute_view(&mut m).await.unwrap();
    });
    let events = d.events(|d| {
        note(d, "c.md", "c\n");
    });
    for path in ["b.md", "c.md"] {
        assert!(
            events.iter().any(
                |e| matches!(e, Event::EntryCreated { entry, .. } if entry.path.as_str() == path)
            ),
            "{path}: {events:?}"
        );
    }
}

// SHOULD 7: the guard in a small vault.

#[test]
fn mass_delete_guard_holds_small_vaults() {
    let env = env(214);
    let d = Device::new(&env, Backend::Memory);
    for i in 0..5 {
        d.write_outside(&format!("n{i}.md"), b"x\n");
    }
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    // Two go: trashed.
    d.remove_outside("n0.md");
    d.remove_outside("n1.md");
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    assert_eq!(d.view().len(), 3);
    // The rest go, and the listing is empty: held.
    for i in 2..5 {
        d.remove_outside(&format!("n{i}.md"));
    }
    let events = d.events(|d| d.run(d.vault.rescan()).unwrap());
    assert_eq!(warned(&events, ErrorCode::MassDeleteHeld), 1, "{events:?}");
    assert_eq!(d.view().len(), 3);

    // Every tracked file of more than a few, with something else still listed: held.
    let d = Device::new(&env, Backend::Memory);
    for i in 0..5 {
        d.write_outside(&format!("Dir/n{i}.md"), b"x\n");
    }
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    for i in 0..5 {
        d.remove_outside(&format!("Dir/n{i}.md"));
    }
    let events = d.events(|d| d.run(d.vault.rescan()).unwrap());
    assert_eq!(warned(&events, ErrorCode::MassDeleteHeld), 1, "{events:?}");
    assert_eq!(d.view().len(), 5);
}

// SHOULD 8: a failing flush backs off and warns once.

#[test]
fn failing_flush_backs_off_and_warns_once() {
    let env = env(215);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "x.md", "a\n");
    let files = d.memory.as_ref().unwrap();
    for _ in 0..4 {
        files.fail_next(OpKind::Write, StorageErrorKind::Io);
    }
    files.clear_ops();
    let start = crate::env::Env::now(&*env);
    let events = d.events(|d| d.append(id, "b\n"));
    let writes = files
        .ops()
        .iter()
        .filter(|op| op.op == OpKind::Write)
        .count();
    assert_eq!(writes, 5);
    let warnings = events
        .iter()
        .filter(|e| matches!(e, Event::Warning { .. }))
        .count();
    assert_eq!(warnings, 1, "{events:?}");
    assert_eq!(d.file("x.md").as_deref(), Some("a\nb\n"));
    // 0.5 s, then 1, 2, 4 and 8 s, not 0.5 s each time.
    let waited = crate::env::Env::now(&*env).as_millis() - start.as_millis();
    assert!(waited >= 15_000, "{waited}");
    assert_eq!(d.op_rows(), 0);
}

// SHOULD 9: a folder moved onto a folder that is there already.

#[test]
fn folder_rename_onto_an_existing_folder_leaves_no_orphan() {
    let env = env(216);
    let d = Device::new(&env, Backend::Memory);
    note(&d, "Work/a.md", "a\n");
    d.run(d.outside().create_dir_all(&Device::path("Job")))
        .unwrap();
    d.run(d.vault.rename_folder(
        Device::path("Work"),
        Device::path("Job"),
        RenameOptions::default(),
    ))
    .unwrap();
    d.settle();
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    assert_eq!(d.folders(), BTreeSet::from(["Job".to_owned()]));
    assert_eq!(d.dirs(), BTreeSet::from(["Job".to_owned()]));
    assert_eq!(names(&d), vec!["Job/a.md"]);
}

// SHOULD 12: a sweep for deleting a folder.

#[test]
fn crash_sweep_delete_folder() {
    crash_sweep_by(
        || {
            let d = Device::new(&env(217), Backend::Memory);
            note(&d, "Work/a.md", "a\n");
            let b = note(&d, "Work/Sub/b.md", "b\n");
            d.append(b, "MARK\n");
            d
        },
        |d| d,
        |d| {
            let _ = d.run(
                d.vault
                    .delete_folder(Device::path("Work"), DeleteMode::Trash),
            );
        },
        |_| {},
        &["MARK"],
        |d| (outcome(d), d.folders()),
    );
}

// Nit 17: a path after `FolderRenamed` is given as the rename leaves it.

#[test]
fn entry_rename_after_folder_rename_uses_the_new_folder() {
    let env = env(218);
    let (a, b) = pair(&env, Backend::Memory);
    let id = note(&a, "Work/a.md", "a\n");
    exchange(&a, &b);
    a.run(a.vault.rename_folder(
        Device::path("Work"),
        Device::path("Job"),
        RenameOptions::default(),
    ))
    .unwrap();
    a.run(
        a.vault
            .rename(id, Device::path("Job/b.md"), RenameOptions::default()),
    )
    .unwrap();
    let events = b.events(|b| send(&a, b, false));
    let renamed: Vec<(String, String)> = events
        .iter()
        .filter_map(|e| match e {
            Event::FolderRenamed { from, to, .. } => {
                Some((from.as_str().to_owned(), to.as_str().to_owned()))
            }
            Event::EntryRenamed { entry, from, .. } => {
                Some((from.as_str().to_owned(), entry.path.as_str().to_owned()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        renamed,
        vec![
            ("Work".to_owned(), "Job".to_owned()),
            ("Job/a.md".to_owned(), "Job/b.md".to_owned())
        ]
    );
}

// The net under MUST 1: a commit on top of a change never committed is refused.

#[test]
fn commit_over_an_uncommitted_change_is_refused() {
    use crate::model::FolderId;
    use crate::model::vaultdoc::{FolderRec, FolderState, Parent, Reg};
    use crate::vault::persist::{Row, Source};

    let env = env(219);
    let mut d = Device::new(&env, Backend::Memory);
    note(&d, "a.md", "a\n");
    let (refused, left) = d.run(async {
        let mut m = d.vault.inner().model.lock().await;
        let rev = m.vault.snapshot.max_rev() + 1;
        let folder = |name: &str| FolderRec {
            name: Reg::user(name.to_owned(), rev, 0),
            parent: Reg::user(Parent::Root, rev, 0),
            state: FolderState::Live,
        };
        let (x, y) = (FolderId::generate(&*d.env), FolderId::generate(&*d.env));
        // The first change is never committed (its flow failed); the second is.
        let first = m.change_vault(Source::Local, |vd, txn| {
            vd.insert_folder(txn, x, &folder("X"));
        });
        assert!(first.is_some());
        let second = m
            .change_vault(Source::Local, |vd, txn| {
                vd.insert_folder(txn, y, &folder("Y"));
            })
            .unwrap();
        let refused = m.commit(vec![Row::Commit(second)]).await;
        (refused, m.track.unstored.len())
    });
    assert_eq!(refused.unwrap_err().code(), ErrorCode::Bug);
    // The vault document was loaded again: nothing is left in memory only.
    assert_eq!(left, 0);
    let b = note(&d, "b.md", "b\n");
    d.restart();
    assert_eq!(d.doc_text(b), "b\n");
    assert!(d.folders().is_empty());
}
