//! The advisor's further tests (the plan's points 1 to 17).

use core::future::Future;
use core::task::{Context, Waker};
use std::collections::BTreeMap;

use super::*;
use crate::api::{DeleteMode, ErrorCode, ErrorKind, Event, FileId};
use crate::model::date::conflict_suffix;
use crate::vault::model::NoteSignal;
use crate::vault::persist::Source;
use crate::vault::replica::SyncItem;
use crate::vault::testkit::{exchange, exchange_vault_only, send, try_send};

fn note(d: &Device, path: &str, text: &str) -> FileId {
    let id = d.create(path, text);
    d.settle();
    id
}

fn check(d: &Device, path: &str) {
    d.run(d.vault.check_path(Device::path(path))).unwrap();
}

fn names(d: &Device) -> Vec<String> {
    d.tree().keys().cloned().collect()
}

fn warned(events: &[Event], code: ErrorCode) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::Warning { error } if error.fields().code == code))
}

// Point 1.

#[test]
fn cancel_dropped_caller_finishes_the_flow() {
    let env = env(101);
    let d = Device::new(&env, Backend::Memory);
    let mut call = Box::pin(d.vault.create_note(Device::path("a.md"), "a\n".into()));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(call.as_mut().poll(&mut cx).is_pending());
    drop(call);
    d.settle();
    let id = d.id("a.md");
    assert_eq!(d.text(id), "a\n");
    assert_eq!(d.file("a.md").as_deref(), Some("a\n"));
}

// Point 5: the first text, on every path that leaves the genesis, in a provisional vault.

#[test]
fn first_text_on_local_edit() {
    let env = env(105);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    assert_eq!(d.first_text(id), None);
    d.append(id, "b\n");
    assert_eq!(d.first_text(id).as_deref(), Some("a\n"));
    d.append(id, "c\n");
    assert_eq!(d.first_text(id).as_deref(), Some("a\n"));
    // Attaching drops it.
    d.run(d.vault.attach_as_creator()).unwrap();
    assert_eq!(d.first_text(id), None);
}

#[test]
fn first_text_on_outside_change() {
    let env = env(105);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    d.write_outside("a.md", b"a\nb\n");
    check(&d, "a.md");
    assert_eq!(d.first_text(id).as_deref(), Some("a\n"));
}

#[test]
fn first_text_on_write_file() {
    let env = env(105);
    let d = Device::new(&env, Backend::Colocated);
    let id = note(&d, "a.md", "a\n");
    d.run(
        d.vault
            .write_file(Device::path("a.md"), b"z\n".to_vec(), true, None),
    )
    .unwrap();
    assert_eq!(d.first_text(id).as_deref(), Some("a\n"));
}

#[test]
fn first_text_on_received_update() {
    let env = env(105);
    let a = Device::new(&env, Backend::Memory);
    let b = Device::new(&env, Backend::Memory);
    let id = note(&a, "a.md", "a\n");
    send(&a, &b, false);
    assert_eq!(b.first_text(id), None);
    a.append(id, "b\n");
    send(&a, &b, false);
    assert_eq!(b.first_text(id).as_deref(), Some("a\n"));
}

#[test]
fn first_text_on_twin_merge() {
    // The keeper is the entry with the lower rev: a folder made first raises the other
    // device's, so each case is fixed.
    for a_keeps in [true, false] {
        let env = env(105);
        let a = Device::new(&env, Backend::Memory);
        let b = Device::new(&env, Backend::Memory);
        let loser_side = if a_keeps { &b } else { &a };
        loser_side
            .run(loser_side.vault.create_folder(Device::path("Other")))
            .unwrap();
        let da = note(&a, "d.md", "T\n");
        let db = note(&b, "d.md", "T\n");
        b.append(db, "b\n");
        b.settle();
        // A's note is at its genesis until B's edits are merged into it (or into B's).
        send(&b, &a, false);
        let keeper = a.run(async { a.vault.inner().model.lock().await.vault.view.resolve(da) });
        assert_eq!(keeper, if a_keeps { da } else { db });
        assert_eq!(a.doc_text(keeper), "T\nb\n");
        assert_eq!(a.text(keeper), "T\nb\n");
        if a_keeps {
            // B's edit took A's own note from its genesis: A's first text.
            assert_eq!(a.first_text(da).as_deref(), Some("T\n"));
        } else {
            // B's note came to A already edited: it never held its genesis on A.
            assert_eq!(a.first_text(db), None);
            assert_eq!(a.first_text(da), None);
        }
    }
}

#[test]
fn first_text_on_recovery() {
    let env = env(105);
    let a = Device::new(&env, Backend::Memory);
    let mut b = Device::new(&env, Backend::Memory);
    let id = note(&a, "a.md", "a\n");
    // B writes the received note's new file and dies before recording it; another editor
    // then changes the file.
    // The received update's commit, the op-log row, the file write: then the crash.
    b.crash_after(3);
    let _ = try_send(&a, &b, false);
    b.revive();
    assert_eq!(b.file("a.md").as_deref(), Some("a\n"));
    b.write_outside("a.md", b"a\nc\n");
    b.restart();
    // The recovery merged the file: the model holds it before any read merges again.
    assert_eq!(b.doc_text(id), "a\nc\n");
    assert_eq!(b.text(id), "a\nc\n");
    assert_eq!(b.first_text(id).as_deref(), Some("a\n"));
}

// Point 6.

#[test]
fn flush_suspended_when_file_turns_non_utf8() {
    let env = env(106);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "x.md", "a\n");
    d.append(id, "b\n");
    d.write_outside("x.md", b"\xff\xfe");
    let files = d.memory.as_ref().unwrap();
    files.clear_ops();
    let events = d.events(Device::settle);
    assert!(warned(&events, ErrorCode::NotEditable), "{events:?}");
    assert_eq!(d.bytes("x.md").unwrap(), b"\xff\xfe");
    assert!(
        files
            .ops()
            .iter()
            .all(|op| op.op != crate::storage::OpKind::Write)
    );
    assert!(d.run(async { d.vault.inner().model.lock().await.files[&id].suspended }));
    // Read-only now; the text is still there.
    assert_eq!(d.text(id), "a\nb\n");
    let err = d.run(
        d.vault
            .write_file(Device::path("x.md"), b"q\n".to_vec(), true, None),
    );
    assert_eq!(err.unwrap_err().code(), ErrorCode::NotEditable);
    // The file changes again, to text: merged, and the flush resumes.
    d.write_outside("x.md", b"a\nb\nc\n");
    check(&d, "x.md");
    d.settle();
    assert_eq!(d.text(id), "a\nb\nc\n");
    assert!(!d.run(async { d.vault.inner().model.lock().await.files[&id].suspended }));
}

/// Known limit 7: after a merge by hunks that leaves in-app edits pending, a second
/// outside change that arrives before the core's write, and whose merge conflicts,
/// becomes a conflict copy.
fn conflict_copy_start(d: &Device) -> FileId {
    let id = note(d, "x.md", "a\nb\nc\n");
    d.edit(id, |t, txn| {
        use yrs::Text;
        t.remove_range(txn, 0, 1);
        t.insert(txn, 0, "A");
    });
    d.write_outside("x.md", b"a\nb\nC\n");
    // The merge by hunks, without the write that follows it.
    let outcome = d.run(async {
        let cx = d.vault.inner();
        let mut m = cx.model.lock().await;
        crate::vault::outside::merge_file(cx, &mut m, id, Source::Disk, false)
            .await
            .unwrap()
    });
    assert_eq!(
        outcome,
        crate::vault::outside::Outcome::Merged { write: true }
    );
    assert_eq!(d.text(id), "A\nb\nC\n");
    id
}

#[test]
fn known_limit_7() {
    let env = env(107);
    let d = Device::new(&env, Backend::Memory);
    let id = conflict_copy_start(&d);
    let copy = format!("x {}.md", conflict_suffix(crate::env::Env::now(&*env)));
    let events = d.events(|d| {
        d.write_outside("x.md", b"A\nb\nZ\n");
        check(d, "x.md");
    });
    assert!(warned(&events, ErrorCode::ConflictCopy), "{events:?}");
    assert_eq!(d.text(id), "A\nb\nC\n");
    assert_eq!(d.file(&copy).as_deref(), Some("A\nb\nZ\n"));
    assert_eq!(d.file("x.md").as_deref(), Some("A\nb\nC\n"));
}

#[test]
fn conflict_copy_updates_disk_record_once() {
    let env = env(107);
    let d = Device::new(&env, Backend::Memory);
    let id = conflict_copy_start(&d);
    d.write_outside("x.md", b"A\nb\nZ\n");
    check(&d, "x.md");
    d.settle();
    // The record took the file's stat with the copy, so the write did not merge again.
    let before = names(&d);
    assert_eq!(before.len(), 2, "{before:?}");
    // The same conflict again, with the same bytes: no second copy.
    d.edit(id, |t, txn| {
        use yrs::Text;
        t.remove_range(txn, 2, 1);
        t.insert(txn, 2, "b");
    });
    let id2 = id;
    d.write_outside("x.md", b"A\nb\nC2\n");
    let _ = d.run(async {
        let cx = d.vault.inner();
        let mut m = cx.model.lock().await;
        crate::vault::outside::merge_file(cx, &mut m, id2, Source::Disk, false).await
    });
    d.write_outside("x.md", b"A\nb\nZ\n");
    check(&d, "x.md");
    d.settle();
    let after = names(&d);
    assert_eq!(
        after.iter().filter(|n| n.contains("conflict")).count(),
        1,
        "{after:?}"
    );
}

// Point 10.

#[test]
fn move_onto_an_untracked_file_imports_it() {
    let env = env(110);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "mine\n");
    d.write_outside("b.md", b"theirs\n");
    let events = d.events(|d| {
        d.run(
            d.vault
                .rename(id, Device::path("b.md"), RenameOptions::default()),
        )
        .unwrap();
    });
    assert!(
        events.iter().any(|e| matches!(e, Event::Warning { error }
            if error.fields().code == ErrorCode::File)),
        "{events:?}"
    );
    assert_eq!(d.view()[&id], "b.md");
    assert_eq!(d.file("b.md").as_deref(), Some("mine\n"));
    assert_eq!(d.file("b 1.md").as_deref(), Some("theirs\n"));
    assert_eq!(names(&d), vec!["b 1.md", "b.md"]);
}

// Point 11: crash sweeps. For each `n`, the run crashes after `n` changing calls, the
// device restarts and settles, and the result is the uncrashed run's.

/// What a device ends with: the view and every file.
pub(super) fn outcome(d: &Device) -> Outcome {
    (d.view(), d.tree())
}

/// Runs `op` on a fresh setup with a crash after `n` changing calls of the device, then
/// restarts it. A call that failed before it took effect is made again, as the user
/// would. Returns whether the crash point was reached.
fn crash_run<S, O: PartialEq>(
    setup: &impl Fn() -> S,
    device: &impl Fn(&mut S) -> &mut Device,
    op: &impl Fn(&S),
    after: &impl Fn(&S),
    look: &impl Fn(&Device) -> O,
    n: Option<usize>,
    before: Option<&O>,
) -> (S, bool) {
    let mut s = setup();
    if let Some(n) = n {
        device(&mut s).crash_after(n);
    }
    op(&s);
    let crashed = device(&mut s).crash.crashed();
    restarted(&mut s, device, after);
    // A crash before the op took effect: the user does it again.
    if before.is_some_and(|b| look(device(&mut s)) == *b) {
        op(&s);
        restarted(&mut s, device, after);
    }
    (s, crashed)
}

/// Every run restarts, crashed or not, so the reference takes the same path (and an op
/// that closes the vault leaves one to look at).
fn restarted<S>(s: &mut S, device: &impl Fn(&mut S) -> &mut Device, after: &impl Fn(&S)) {
    let d = device(s);
    d.revive();
    d.restart();
    d.settle();
    after(s);
}

pub(super) type Outcome = (BTreeMap<FileId, String>, BTreeMap<String, Vec<u8>>);

fn crash_sweep<S>(
    setup: impl Fn() -> S,
    device: impl Fn(&mut S) -> &mut Device,
    op: impl Fn(&S),
    after: impl Fn(&S),
    markers: &[&str],
) {
    crash_sweep_by(setup, device, op, after, markers, outcome);
}

/// The sweep, comparing what `look` sees of the device after each crash with what it
/// sees after the run with no crash. Each marker shows at most once in every note, in
/// the model's text and in the text a read gives.
pub(super) fn crash_sweep_by<S, O: PartialEq + core::fmt::Debug>(
    setup: impl Fn() -> S,
    device: impl Fn(&mut S) -> &mut Device,
    op: impl Fn(&S),
    after: impl Fn(&S),
    markers: &[&str],
    look: impl Fn(&Device) -> O,
) {
    let mut start = setup();
    device(&mut start).settle();
    let before = look(device(&mut start));
    let (mut reference, _) = crash_run(&setup, &device, &op, &after, &look, None, None);
    let want = look(device(&mut reference));
    for n in 0..200 {
        let (mut s, crashed) =
            crash_run(&setup, &device, &op, &after, &look, Some(n), Some(&before));
        let d = device(&mut s);
        assert_eq!(look(d), want, "after a crash at {n}");
        assert_eq!(d.op_rows(), 0, "op-log rows left after a crash at {n}");
        for (id, path) in &d.view() {
            if path.to_ascii_lowercase().ends_with(".md") {
                for text in [d.doc_text(*id), d.text(*id)] {
                    for marker in markers {
                        assert!(
                            text.matches(marker).count() <= 1,
                            "{marker} twice at {n}: {text:?}"
                        );
                    }
                }
            }
        }
        if !crashed {
            return;
        }
    }
    panic!("the sweep never finished");
}

#[test]
fn crash_sweep_flush() {
    crash_sweep(
        || {
            let d = Device::new(&env(111), Backend::Memory);
            let id = note(&d, "x.md", "a\n");
            d.append(id, "MARK1\n");
            d
        },
        |d| d,
        |d| {
            let _ = d.run(d.vault.close());
        },
        |_| {},
        &["MARK1"],
    );
}

#[test]
fn crash_sweep_outside_merge() {
    crash_sweep(
        || {
            let d = Device::new(&env(112), Backend::Memory);
            let id = note(&d, "x.md", "Hello world\nSecond line\n");
            d.insert(id, 6, "dear ");
            d.write_outside("x.md", b"Hello World!\nSecond line\n");
            d
        },
        |d| d,
        |d| {
            let _ = d.run(d.vault.check_path(Device::path("x.md")));
        },
        |_| {},
        &["dear", "!"],
    );
}

#[test]
fn crash_sweep_rename() {
    crash_sweep(
        || {
            let d = Device::new(&env(113), Backend::Memory);
            note(&d, "a.md", "a\n");
            d
        },
        |d| d,
        |d| {
            let id = d.id("a.md");
            let _ = d.run(
                d.vault
                    .rename(id, Device::path("Sub/b.md"), RenameOptions::default()),
            );
        },
        |_| {},
        &[],
    );
}

#[test]
fn crash_sweep_trash() {
    crash_sweep(
        || {
            let d = Device::new(&env(114), Backend::Memory);
            let id = note(&d, "a.md", "a\n");
            d.append(id, "MARK\n");
            d
        },
        |d| d,
        |d| {
            let id = d.id("a.md");
            let _ = d.run(d.vault.delete(id, DeleteMode::Trash));
        },
        |_| {},
        &["MARK"],
    );
}

#[test]
fn crash_sweep_folder_rename() {
    crash_sweep(
        || {
            let d = Device::new(&env(115), Backend::Memory);
            note(&d, "Work/a.md", "a\n");
            note(&d, "Work/Sub/b.md", "b\n");
            d
        },
        |d| d,
        |d| {
            let _ = d.run(d.vault.rename_folder(
                Device::path("Work"),
                Device::path("Job"),
                RenameOptions::default(),
            ));
        },
        |_| {},
        &[],
    );
}

#[test]
fn crash_sweep_swap() {
    crash_sweep(
        || {
            let env = env(116);
            let (a, b) = pair(&env, Backend::Memory);
            let x = note(&a, "x.md", "x\n");
            let y = note(&a, "y.md", "y\n");
            exchange(&a, &b);
            for (id, to) in [(x, "z.md"), (y, "x.md"), (x, "y.md")] {
                a.run(
                    a.vault
                        .rename(id, Device::path(to), RenameOptions::default()),
                )
                .unwrap();
            }
            (a, b)
        },
        |s| &mut s.1,
        |s| {
            let _ = try_send(&s.0, &s.1, false);
        },
        |s| send(&s.0, &s.1, false),
        &[],
    );
}

#[test]
fn crash_sweep_twin_merge() {
    crash_sweep(
        || {
            let env = env(117);
            let (a, b) = pair(&env, Backend::Memory);
            let da = note(&a, "d.md", "T\n");
            let db = note(&b, "d.md", "T\n");
            a.append(da, "A1\n");
            b.append(db, "B1\n");
            a.settle();
            b.settle();
            send(&a, &b, true);
            (a, b)
        },
        |s| &mut s.1,
        |s| {
            let _ = try_send(&s.0, &s.1, false);
        },
        |s| send(&s.0, &s.1, false),
        &["A1", "B1"],
    );
}

// Point 13.

#[test]
fn restore_moves_the_trashed_file_back() {
    let env = env(113);
    let d = Device::new(&env, Backend::Memory);
    d.write_outside("a.md", b"\xEF\xBB\xBFa\r\nb\r\n");
    d.run(d.vault.rescan()).unwrap();
    let id = d.id("a.md");
    d.run(d.vault.delete(id, DeleteMode::Trash)).unwrap();
    assert_eq!(names(&d), vec![".trash/a.md"]);
    d.run(d.vault.restore(id)).unwrap();
    d.settle();
    assert_eq!(names(&d), vec!["a.md"]);
    assert_eq!(d.bytes("a.md").unwrap(), b"\xEF\xBB\xBFa\r\nb\r\n");
    d.append(id, "c\n");
    d.settle();
    assert_eq!(d.bytes("a.md").unwrap(), b"\xEF\xBB\xBFa\r\nb\r\nc\r\n");
}

#[test]
fn delete_flushes_a_dirty_note_first() {
    let env = env(113);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    d.append(id, "b\n");
    d.run(d.vault.delete(id, DeleteMode::Trash)).unwrap();
    assert_eq!(d.file(".trash/a.md").as_deref(), Some("a\nb\n"));
}

// Point 14.

#[test]
fn out_of_order_note_updates_survive_a_restart() {
    let env = env(114);
    let (a, mut b) = pair(&env, Backend::Memory);
    let id = note(&a, "a.md", "a\n");
    exchange(&a, &b);
    let listener = a.run(a.vault.listen(id));
    for s in ["1", "2", "3"] {
        a.append(id, s);
    }
    let updates: Vec<Vec<u8>> = core::iter::from_fn(|| listener.try_recv().ok())
        .filter_map(|s| match s {
            NoteSignal::Update { update, .. } => Some(update),
            NoteSignal::Reloaded { .. } | NoteSignal::Retarget => None,
        })
        .collect();
    assert_eq!(updates.len(), 3);
    // The third arrives first: held pending, kept in state.
    b.run(
        b.vault
            .apply_remote(vec![SyncItem::Note(id, updates[2].clone())]),
    )
    .unwrap();
    b.settle();
    assert_eq!(b.text(id), "a\n");
    b.restart();
    // The replica does not claim what it cannot use yet.
    let state = b.run(b.vault.replica_state()).unwrap();
    let items = a.run(a.vault.export_since(state)).unwrap();
    assert!(
        items
            .iter()
            .any(|i| matches!(i, SyncItem::Note(n, u) if *n == id && u.len() > 2))
    );
    b.run(b.vault.apply_remote(vec![
        SyncItem::Note(id, updates[0].clone()),
        SyncItem::Note(id, updates[1].clone()),
    ]))
    .unwrap();
    b.settle();
    assert_eq!(b.text(id), "a\n123");
    assert_eq!(b.file("a.md").as_deref(), Some("a\n123"));
}

#[test]
fn delete_without_the_document_is_retryable() {
    let env = env(114);
    let (a, b) = pair(&env, Backend::Memory);
    let id = note(&a, "a.md", "a\n");
    exchange_vault_only(&a, &b);
    let err = b.run(b.vault.delete(id, DeleteMode::Trash)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Busy);
    assert!(err.is_retryable());
    exchange(&a, &b);
    b.run(b.vault.delete(id, DeleteMode::Trash)).unwrap();
}

// Point 15.

#[test]
fn e05_a_side_writes_no_file_while_waiting() {
    let env = env(115);
    let (a, b) = pair(&env, Backend::Memory);
    a.run(a.vault.create_folder(Device::path("Daily"))).unwrap();
    exchange(&a, &b);
    // A's note has the greater rev: A holds the loser and waits for B's document.
    a.run(a.vault.create_folder(Device::path("Other"))).unwrap();
    let db = note(&b, "Daily/d.md", "T\n");
    let da = note(&a, "Daily/d.md", "T\n");
    a.append(da, "A\n");
    exchange_vault_only(&a, &b);
    let view = a.view();
    assert_eq!(view.get(&db).map(String::as_str), Some("Daily/d.md"));
    assert!(!view.contains_key(&da));
    // A writes nothing for f:db: its own file stays, with its own text.
    assert_eq!(names(&a), vec!["Daily/d.md"]);
    assert_eq!(a.file("Daily/d.md").as_deref(), Some("T\nA\n"));
    assert_eq!(a.text(db), "T\nA\n");
}

#[test]
fn e05_late_loser_edit_reaches_the_keeper() {
    let env = env(115);
    let (a, b) = pair(&env, Backend::Memory);
    b.run(b.vault.create_folder(Device::path("Other"))).unwrap();
    let da = note(&a, "d.md", "T\n");
    let db = note(&b, "d.md", "T\n");
    // A merges B's note into its own.
    send(&b, &a, false);
    assert_eq!(
        a.run(async { a.vault.inner().model.lock().await.vault.view.resolve(db) }),
        da
    );
    // B, which has not heard of the merge, edits its own note late.
    b.append(db, "late\n");
    b.settle();
    send(&b, &a, false);
    assert_eq!(a.text(da), "T\nlate\n");
    assert_eq!(a.file("d.md").as_deref(), Some("T\nlate\n"));
    exchange(&a, &b);
    exchange(&a, &b);
    crate::vault::testkit::assert_converged(&a, &b);
}

#[test]
fn merge_by_hunks_on_one_device() {
    let env = env(115);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "x.md", "a\nb\nc\n");
    d.edit(id, |t, txn| {
        use yrs::Text;
        t.remove_range(txn, 0, 1);
        t.insert(txn, 0, "A");
    });
    d.write_outside("x.md", b"a\nb\nC\n");
    check(&d, "x.md");
    assert_eq!(d.text(id), "A\nb\nC\n");
    assert_eq!(d.file("x.md").as_deref(), Some("A\nb\nC\n"));
}

#[test]
fn note_turns_non_utf8() {
    let env = env(115);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "x.md", "a\n");
    let events = d.events(|d| {
        d.write_outside("x.md", b"\xff");
        check(d, "x.md");
    });
    assert!(warned(&events, ErrorCode::NotEditable));
    let err = d
        .run(d.vault.apply_local_update(id, Vec::new()))
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::NotEditable);
    assert_eq!(d.bytes("x.md").unwrap(), b"\xff");
}

#[test]
fn mass_delete_guard_holds() {
    let env = env(115);
    let d = Device::new(&env, Backend::Memory);
    for i in 0..60 {
        d.write_outside(&format!("n{i:02}.md"), b"x\n");
    }
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    assert_eq!(d.view().len(), 60);
    // A few go: trashed.
    d.remove_outside("n00.md");
    d.remove_outside("n01.md");
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    assert_eq!(d.view().len(), 58);
    // All the rest go at once: held, nothing written, a warning.
    for i in 2..60 {
        d.remove_outside(&format!("n{i:02}.md"));
    }
    let events = d.events(|d| d.run(d.vault.rescan()).unwrap());
    assert!(warned(&events, ErrorCode::MassDeleteHeld), "{events:?}");
    assert_eq!(d.view().len(), 58);
    assert_eq!(names(&d), Vec::<String>::new());
    // They come back: reattached.
    for i in 2..60 {
        d.write_outside(&format!("n{i:02}.md"), b"x\n");
    }
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    assert_eq!(d.view().len(), 58);
    let id = d.id("n05.md");
    assert_eq!(
        d.run(async { d.vault.inner().model.lock().await.files[&id].path.clone() })
            .map(|p| p.as_str().to_owned())
            .as_deref(),
        Some("n05.md")
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn migration_from_a_version_1_image() {
    let dir = std::env::temp_dir().join(format!("robsidian-v1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/state-v1.sqlite3"
    );
    std::fs::copy(fixture, dir.join("state.sqlite3")).unwrap();
    let env = env(115);
    let version = |state: &crate::storage::StateStore| -> i64 {
        crate::vault::testkit::run(
            &env,
            state.read(|conn| {
                conn.query_row("PRAGMA user_version", [], |r| r.get(0))
                    .map_err(crate::error::Error::from)
            }),
        )
        .unwrap()
    };
    let state = crate::vault::testkit::run(
        &env,
        crate::storage::StateStore::open_file(dir.clone(), env.clone()),
    )
    .unwrap();
    assert_eq!(version(&state), 1);
    let files =
        crate::storage::MemoryStorage::new(env.clone(), crate::storage::MemoryOptions::default());
    let config = crate::vault::VaultConfig::new(Arc::new(files), state.clone(), env.clone());
    let vault = crate::vault::testkit::run(&env, crate::vault::Vault::open(config)).unwrap();
    crate::vault::testkit::settle(&env);
    assert_eq!(version(&state), 4);
    let entry =
        crate::vault::testkit::run(&env, vault.create_note(Device::path("a.md"), "a\n".into()))
            .unwrap();
    assert_eq!(entry.path.as_str(), "a.md");
    crate::vault::testkit::run(&env, vault.close()).unwrap();
    state.close().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

// Point 17.

#[test]
fn failed_commit_sends_a_reload() {
    let env = env(117);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    let lineage = d.run(async {
        let mut m = d.vault.inner().model.lock().await;
        m.note(id).await.unwrap().lineage
    });
    let listener = d.run(d.vault.listen(id));
    d.state.fail_writes(1);
    let update = {
        let doc = crate::model::client::new_doc("x", yrs::ClientID::new(77));
        let sv = d.run(async {
            let mut m = d.vault.inner().model.lock().await;
            let full = crate::model::client::full_state(&m.note(id).await.unwrap().doc);
            crate::model::client::apply(&doc, &full, "x").unwrap();
            yrs::ReadTxn::state_vector(&yrs::Transact::transact(&doc))
        });
        let text = doc.get_or_insert_text(crate::model::TEXT_ROOT);
        {
            use yrs::Text;
            let mut txn = yrs::Transact::transact_mut(&doc);
            text.insert(&mut txn, 0, "lost ");
        }
        yrs::ReadTxn::encode_diff_v1(&yrs::Transact::transact(&doc), &sv)
    };
    assert!(d.run(d.vault.apply_local_update(id, update)).is_err());
    assert_eq!(
        listener.try_recv().unwrap(),
        NoteSignal::Reloaded { lineage }
    );
    assert_eq!(d.text(id), "a\n");
}

// Nit 20.

#[test]
fn import_overflow_sends_lagged() {
    let env = env(120);
    let d = Device::new(&env, Backend::Memory);
    let n = crate::vault::SUBSCRIPTION_QUEUE + 50;
    for i in 0..n {
        d.write_outside(&format!("n{i:04}.md"), b"x\n");
    }
    let sub = d.vault.subscribe();
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    let drain = || {
        let mut out = Vec::new();
        while let Some(Some(event)) = env.run_until(sub.next(), 1) {
            out.push(event);
        }
        out
    };
    assert_eq!(drain().len(), crate::vault::SUBSCRIPTION_QUEUE);
    // The next event that fits is preceded by `Lagged`.
    note(&d, "late.md", "x\n");
    let next = drain();
    assert!(
        matches!(next.first(), Some(Event::Lagged { missed }) if *missed > 0),
        "{next:?}"
    );
    assert_eq!(d.view().len(), n + 1);
}

// Persistence rule 3.

fn tail_rows(d: &Device, doc: &str) -> i64 {
    let doc = doc.to_owned();
    d.run(d.state.read(move |conn| -> crate::error::Result<i64> {
        Ok(
            conn.query_row("SELECT COUNT(*) FROM dm_tail WHERE doc = ?1", [&doc], |r| {
                r.get(0)
            })?,
        )
    }))
    .unwrap()
}

#[test]
fn tail_compacts_past_500_rows() {
    let env = env(121);
    let mut d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "start\n");
    let mut want = String::from("start\n");
    for i in 0..510 {
        let s = format!("{i} ");
        d.append(id, &s);
        want.push_str(&s);
    }
    // Compacted once at row 501 into one row; nine more since.
    assert_eq!(tail_rows(&d, &id.to_string()), 10);
    // The vault document's tail folds into its base.
    for i in 0..505 {
        d.create(&format!("n{i:03}.md"), "");
    }
    assert!(tail_rows(&d, "vault") < 10);
    d.restart();
    assert_eq!(d.text(id), want);
    assert_eq!(d.view().len(), 506);
    d.settle();
    assert_eq!(
        String::from_utf8(d.bytes("a.md").unwrap()).unwrap(),
        want,
        "the flush after compaction"
    );
    assert_eq!(tail_rows(&d, &id.to_string()), 0);
}
