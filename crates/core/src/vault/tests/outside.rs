//! Outside changes and file writes: E18 to E26a.

use super::*;
use crate::api::{ErrorCode, Event, FileId, Origin};
use crate::model::Hash;
use crate::model::envelope;
use crate::model::genesis::genesis_id;
use crate::model::vaultdoc::FileState;
use crate::vault::model::NoteSignal;
use crate::vault::replica::SyncItem;
use crate::vault::testkit::exchange;

/// A note at `path` holding `text`, written and recorded, not dirty.
fn note(d: &Device, path: &str, text: &str) -> FileId {
    let id = d.create(path, text);
    d.settle();
    assert_eq!(d.file(path).as_deref(), Some(text));
    id
}

/// The outside change at `path` is looked at now (the watcher's seam).
fn check(d: &Device, path: &str) {
    d.run(d.vault.check_path(Device::path(path))).unwrap();
}

fn dirty(d: &Device, id: FileId) -> bool {
    d.run(async { d.vault.inner().model.lock().await.dirty.contains(&id) })
}

fn base_text(d: &Device, id: FileId) -> String {
    d.run(async {
        let mut m = d.vault.inner().model.lock().await;
        m.base_text(id).await.unwrap()
    })
}

#[test]
fn e18_outside_change_nothing_pending() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(18);
        let d = Device::new(&env, backend);
        let id = note(&d, "tea.md", "Tea 🍵 time\n");
        let listener = d.run(d.vault.listen(id));
        let events = d.events(|d| {
            d.write_outside("tea.md", "Tea 🍵🍪 time\nok\n".as_bytes());
            check(d, "tea.md");
        });
        assert_eq!(d.text(id), "Tea 🍵🍪 time\nok\n");
        assert!(events.contains(&Event::FileChanged {
            id,
            origin: Origin::Disk
        }));
        // One transaction with origin disk, and a new base.
        let signals: Vec<_> = core::iter::from_fn(|| listener.try_recv().ok()).collect();
        assert_eq!(signals.len(), 1);
        assert!(matches!(
            &signals[0],
            NoteSignal::Update {
                origin: Origin::Disk,
                ..
            }
        ));
        assert!(!dirty(&d, id));
        assert_eq!(base_text(&d, id), "Tea 🍵🍪 time\nok\n");
        assert_eq!(d.file("tea.md").as_deref(), Some("Tea 🍵🍪 time\nok\n"));
    }
}

/// E19's start: base `Hello world\nSecond line\n`, `dear ` inserted at 6 and not
/// written.
fn e19_start(backend: Backend) -> (Device, FileId) {
    let env = env(19);
    let d = Device::new(&env, backend);
    let id = note(&d, "x.md", "Hello world\nSecond line\n");
    d.insert(id, 6, "dear ");
    assert!(dirty(&d, id));
    assert_eq!(
        d.file("x.md").as_deref(),
        Some("Hello world\nSecond line\n")
    );
    (d, id)
}

#[test]
fn e19_outside_change_with_pending_edits() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let (d, id) = e19_start(backend);
        d.write_outside("x.md", b"Hello World!\nSecond line\n");
        check(&d, "x.md");
        let want = "Hello dear World!\nSecond line\n";
        assert_eq!(d.text(id), want);
        // Written at once.
        assert_eq!(d.file("x.md").as_deref(), Some(want));
        d.settle();
        assert!(!dirty(&d, id));
        assert_eq!(d.file("x.md").as_deref(), Some(want));
    }
}

#[test]
fn e19a_merge_and_record_commit_together() {
    let want = "Hello dear World!\nSecond line\n";
    // A failed step-7 commit stores nothing; the next open merges once.
    let (mut d, id) = e19_start(Backend::Memory);
    d.write_outside("x.md", b"Hello World!\nSecond line\n");
    d.state.fail_writes(1);
    assert!(d.run(d.vault.check_path(Device::path("x.md"))).is_err());
    d.restart();
    assert_eq!(d.doc_text(id), want);
    assert_eq!(d.text(id), want);
    assert_eq!(d.file("x.md").as_deref(), Some(want));
    // A crash after the commit and before the write ends with the same text, once.
    let (mut d, id) = e19_start(Backend::Memory);
    d.write_outside("x.md", b"Hello World!\nSecond line\n");
    d.crash_after(1);
    let _ = d.run(d.vault.check_path(Device::path("x.md")));
    d.restart();
    assert_eq!(d.doc_text(id), want);
    assert_eq!(d.text(id), want);
    assert_eq!(d.file("x.md").as_deref(), Some(want));
    assert!(!d.doc_text(id).contains("WWorld"));
    assert!(!d.text(id).contains("WWorld"));
}

#[test]
fn e20_outside_change_and_edit_at_one_place() {
    let env = env(20);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "x.md", "Hello\n");
    d.insert(id, 5, " there");
    d.write_outside("x.md", b"Hello!\n");
    check(&d, "x.md");
    let text = d.text(id);
    assert!(
        text == "Hello there!\n" || text == "Hello! there\n",
        "{text:?}"
    );
    assert_eq!(text.matches(" there").count(), 1);
    assert_eq!(text.matches('!').count(), 1);
}

#[test]
fn e21a_crlf_kept_on_append() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(21);
        let d = Device::new(&env, backend);
        d.write_outside("a.md", b"a\r\nb\r\n");
        d.run(d.vault.rescan()).unwrap();
        let id = d.id("a.md");
        assert_eq!(d.text(id), "a\nb\n");
        d.append(id, "c\n");
        d.settle();
        assert_eq!(d.bytes("a.md").unwrap(), b"a\r\nb\r\nc\r\n");
    }
}

#[test]
fn e21b_replaced_line_keeps_its_ending() {
    let env = env(21);
    let d = Device::new(&env, Backend::Memory);
    d.write_outside("b.md", b"a\r\nb\nc\r\n");
    d.run(d.vault.rescan()).unwrap();
    let id = d.id("b.md");
    assert_eq!(d.text(id), "a\nb\nc\n");
    d.edit(id, |t, txn| {
        use yrs::Text;
        t.remove_range(txn, 2, 1);
        t.insert(txn, 2, "B");
    });
    d.settle();
    assert_eq!(d.bytes("b.md").unwrap(), b"a\r\nB\nc\r\n");
}

#[test]
fn e21b_appended_crlf_line() {
    let env = env(21);
    let d = Device::new(&env, Backend::Memory);
    d.write_outside("b.md", b"a\r\nb\nc\r\n");
    d.run(d.vault.rescan()).unwrap();
    let id = d.id("b.md");
    d.append(id, "d\n");
    d.settle();
    assert_eq!(d.bytes("b.md").unwrap(), b"a\r\nb\nc\r\nd\r\n");
}

#[test]
fn e21c_bom_kept() {
    let env = env(21);
    let d = Device::new(&env, Backend::Memory);
    d.write_outside("c.md", b"\xEF\xBB\xBF# T\n");
    d.run(d.vault.rescan()).unwrap();
    let id = d.id("c.md");
    assert_eq!(d.text(id), "# T\n");
    d.append(id, "x\n");
    d.settle();
    assert_eq!(d.bytes("c.md").unwrap(), b"\xEF\xBB\xBF# T\nx\n");
}

#[test]
fn e21d_no_final_newline_added() {
    let env = env(21);
    let d = Device::new(&env, Backend::Memory);
    d.write_outside("d.md", b"a\nb");
    d.run(d.vault.rescan()).unwrap();
    let id = d.id("d.md");
    assert_eq!(d.text(id), "a\nb");
    d.append(id, "c");
    d.settle();
    assert_eq!(d.bytes("d.md").unwrap(), b"a\nbc");
}

#[test]
fn e21e_endings_only_change_is_no_edit() {
    let env = env(21);
    let d = Device::new(&env, Backend::Memory);
    d.write_outside("a.md", b"a\r\nb\r\n");
    d.run(d.vault.rescan()).unwrap();
    let id = d.id("a.md");
    let listener = d.run(d.vault.listen(id));
    let files = d.memory.as_ref().unwrap();
    d.write_outside("a.md", b"a\nb\n");
    files.clear_ops();
    check(&d, "a.md");
    d.settle();
    assert!(listener.try_recv().is_err(), "no edit");
    assert!(
        files
            .ops()
            .iter()
            .all(|op| op.op != crate::storage::OpKind::Write),
        "no write: {:?}",
        files.ops()
    );
    // The envelope is LF now: an append writes LF.
    d.append(id, "c\n");
    d.settle();
    assert_eq!(d.bytes("a.md").unwrap(), b"a\nb\nc\n");
}

/// The case of strict run 16164 on one device (P1-02j). An outside change of the line
/// endings alone, to CRLF, makes no edit and no write, and so does the same file saved again
/// (step 1, the stat only); the next write keeps CRLF, after a restart too. An edit that
/// leaves the file with no line break writes it without one, and its envelope is `\n` then
/// (a file with no line break records `\n`): a line break added later is written `\n`.
#[test]
fn e21f_crlf_kept_until_no_line_break_is_left() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(21);
        let mut d = Device::new(&env, backend);
        let id = note(&d, "c.md", "N1w\n");
        d.write_outside("c.md", b"N1w\r\n");
        check(&d, "c.md");
        d.write_outside("c.md", b"N1w\r\n");
        check(&d, "c.md");
        d.settle();
        assert_eq!(d.text(id), "N1w\n");
        assert_eq!(d.bytes("c.md").unwrap(), b"N1w\r\n", "no write");
        d.restart();
        d.append(id, "B6e\n");
        d.settle();
        assert_eq!(d.bytes("c.md").unwrap(), b"N1w\r\nB6e\r\n");
        d.edit(id, |t, txn| {
            use yrs::Text;
            t.remove_range(txn, 3, 5);
        });
        d.settle();
        assert_eq!(d.bytes("c.md").unwrap(), b"N1w");
        d.append(id, "\n");
        d.settle();
        assert_eq!(d.bytes("c.md").unwrap(), b"N1w\n");
    }
}

/// The note's disk record holds the hash of its file's bytes and the envelope they decode
/// with (P1-02q).
fn assert_record_is_the_files(d: &Device, id: FileId, path: &str) {
    let bytes = d.bytes(path).unwrap();
    let envelope::Decoded::Text { envelope, .. } = envelope::decode(&bytes) else {
        panic!("not UTF-8");
    };
    let record = d.run(async { d.vault.inner().model.lock().await.files[&id].clone() });
    assert_eq!(record.hash, Hash::of(&bytes));
    assert_eq!(record.envelope, Some(envelope));
}

/// An in-app edit not written yet, and an outside change to the same line of `path`:
/// `line` becomes `mine` in the app and `theirs` outside. The merge by hunks conflicts, so
/// step 6 makes the scratch merge: both survive, in Yjs's order, and no conflict copy is
/// made. Returns the note's text.
fn conflicting_outside_change(
    d: &Device,
    id: FileId,
    path: &str,
    line: &str,
    mine: &str,
    theirs: &str,
) -> String {
    let text = d.text(id);
    let at = text.find(line).unwrap();
    d.edit(id, |t, txn| {
        use yrs::Text;
        let at = u32::try_from(at).unwrap();
        t.remove_range(txn, at, u32::try_from(line.len()).unwrap());
        t.insert(txn, at, mine);
    });
    assert!(dirty(d, id));
    let bytes = d.bytes(path).unwrap();
    let at = bytes.windows(line.len()).position(|w| w == line.as_bytes());
    let at = at.unwrap();
    let mut outside = bytes[..at].to_vec();
    outside.extend_from_slice(theirs.as_bytes());
    outside.extend_from_slice(&bytes[at + line.len()..]);
    let events = d.events(|d| {
        d.write_outside(path, &outside);
        check(d, path);
    });
    assert!(
        !events.iter().any(|e| matches!(e,
            Event::Warning { error } if error.fields().code == ErrorCode::ConflictCopy)),
        "{events:?}"
    );
    assert_eq!(d.tree().into_keys().collect::<Vec<_>>(), vec![path]);
    let merged = d.text(id);
    let both = [format!("{mine}{theirs}"), format!("{theirs}{mine}")];
    assert!(
        both.iter().any(|b| merged == text.replacen(line, b, 1)),
        "{merged:?}"
    );
    // The scratch merge writes the file at once.
    let envelope::Decoded::Text { text: written, .. } = envelope::decode(&d.bytes(path).unwrap())
    else {
        panic!("not UTF-8");
    };
    assert_eq!(written, merged);
    assert_record_is_the_files(d, id, path);
    merged
}

/// Known limit 26, fixed by P1-02q. A note with mixed line endings gets an in-app edit
/// that adds a line above its exception, and is written: the exception moves from the
/// second break to the third. A second in-app edit is not written yet, and an outside
/// change conflicts with it. The disk record keeps the envelope of the bytes written, so
/// the base still has the record's hash and step 6 makes the scratch merge. Before
/// P1-02q the record kept the envelope of the file before the write, and the outside
/// change became a conflict copy. Then the same with a line removed above the exception.
#[test]
fn known_limit_26_record_keeps_envelope_of_bytes_written() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(26);
        let mut d = Device::new(&env, backend);
        d.write_outside("x.md", b"a\r\nb\nc\r\n");
        d.run(d.vault.rescan()).unwrap();
        let id = d.id("x.md");
        assert_record_is_the_files(&d, id, "x.md");
        // A line added above the exception, and written.
        d.insert(id, 0, "z\n");
        d.settle();
        assert_eq!(d.bytes("x.md").unwrap(), b"z\r\na\r\nb\nc\r\n");
        assert_record_is_the_files(&d, id, "x.md");
        conflicting_outside_change(&d, id, "x.md", "c", "C", "Q");
        d.settle();
        assert!(!dirty(&d, id));
        assert_record_is_the_files(&d, id, "x.md");
        // A line removed above the exception, and written.
        d.edit(id, |t, txn| {
            use yrs::Text;
            t.remove_range(txn, 0, 2);
        });
        d.settle();
        let bytes = d.bytes("x.md").unwrap();
        assert!(bytes.starts_with(b"a\r\nb\n"), "{bytes:?}");
        assert_record_is_the_files(&d, id, "x.md");
        conflicting_outside_change(&d, id, "x.md", "a", "A", "W");
        d.settle();
        assert!(!dirty(&d, id));
        assert_record_is_the_files(&d, id, "x.md");
        // The record is stored as it is held.
        d.restart();
        assert_record_is_the_files(&d, id, "x.md");
    }
}

#[test]
fn e22_non_utf8_held_as_bytes_then_replaced() {
    let env = env(22);
    let d = Device::new(&env, Backend::Memory);
    let latin1 = b"caf\xE9\n";
    let events = d.events(|d| {
        d.write_outside("old.md", latin1);
        d.run(d.vault.rescan()).unwrap();
    });
    // (a) Held as bytes: no genesis, a blob, read-only, a warning.
    let old = d.id("old.md");
    let rec =
        d.run(async { d.vault.inner().model.lock().await.vault.snapshot.files[&old].clone() });
    assert_eq!(rec.genesis, None);
    let blob = rec.blob.clone().unwrap();
    assert_eq!(
        (blob.hash, blob.size, blob.seen.len()),
        (Hash::of(latin1), 5, 0)
    );
    assert!(events.iter().any(|e| matches!(e,
        Event::Warning { error } if error.fields().code == ErrorCode::NotEditable)));
    let err = d.run(d.vault.read_text(old)).unwrap_err();
    assert_eq!(err.code(), ErrorCode::NotEditable);
    assert_eq!(d.bytes("old.md").unwrap(), latin1);
    // (b) Saved as UTF-8: the old entry is trashed, a new note takes the path.
    d.write_outside("old.md", "café\n".as_bytes());
    check(&d, "old.md");
    d.settle();
    let new = d.id("old.md");
    assert_ne!(new, old);
    let (old_rec, new_rec) = d.run(async {
        let m = d.vault.inner().model.lock().await;
        (
            m.vault.snapshot.files[&old].clone(),
            m.vault.snapshot.files[&new].clone(),
        )
    });
    assert_eq!(
        old_rec.state(),
        FileState::Trashed(Hash::of(latin1).0.to_vec())
    );
    assert_eq!(new_rec.genesis, genesis_id("café\n"));
    assert_eq!(d.text(new), "café\n");
    assert_eq!(d.file("old.md").as_deref(), Some("café\n"));
}

#[test]
fn e23_write_file_onto_a_note_merges() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let (d, id) = e19_start(backend);
        let lineage = d.run(async {
            let mut m = d.vault.inner().model.lock().await;
            m.note(id).await.unwrap().lineage
        });
        let listener = d.run(d.vault.listen(id));
        let entry = d
            .run(d.vault.write_file(
                Device::path("x.md"),
                b"Hello World!\nSecond line\n".to_vec(),
                true,
                None,
            ))
            .unwrap();
        assert_eq!(entry.id, id);
        let want = "Hello dear World!\nSecond line\n";
        assert_eq!(d.text(id), want);
        assert_eq!(d.file("x.md").as_deref(), Some(want));
        let signals: Vec<_> = core::iter::from_fn(|| listener.try_recv().ok()).collect();
        assert!(signals.iter().all(|s| matches!(
            s,
            NoteSignal::Update {
                origin: Origin::Local,
                ..
            }
        )));
        let after = d.run(async {
            let mut m = d.vault.inner().model.lock().await;
            m.note(id).await.unwrap().lineage
        });
        assert_eq!(lineage, after);
    }
}

#[test]
fn e24_own_write_echo_is_ignored() {
    let env = env(24);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "x.md", "v2\n");
    // Same stat: nothing.
    let events = d.events(|d| check(d, "x.md"));
    assert!(events.is_empty(), "{events:?}");
    // Other stat, same bytes: the stat is recorded, no edit, no event.
    let listener = d.run(d.vault.listen(id));
    let events = d.events(|d| {
        d.write_outside("x.md", b"v2\n");
        check(d, "x.md");
    });
    assert!(events.is_empty(), "{events:?}");
    assert!(listener.try_recv().is_err());
    let stat = d
        .run(d.files().stat(&Device::path("x.md")))
        .unwrap()
        .unwrap();
    let recorded = d.run(async { d.vault.inner().model.lock().await.files[&id].stat.clone() });
    assert!(recorded.unchanged(&stat));
}

/// E25's start: base and file `a\n`, document `a\nb\n`, dirty.
fn e25_start() -> (Device, FileId) {
    let env = env(25);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "x.md", "a\n");
    d.append(id, "b\n");
    assert!(dirty(&d, id));
    (d, id)
}

/// Flushes with a crash after `n` changing calls (the op-log row and the candidate are
/// the first, the file write the second, step 3 the third).
fn flush_crashing(d: &Device, n: usize) {
    d.crash_after(n);
    let _ = d.run(d.vault.close());
    // The "dead" process stays dead; the stores are readable again for the checks.
    d.revive();
}

#[test]
fn e25a_crash_before_record() {
    let (mut d, id) = e25_start();
    flush_crashing(&d, 2);
    assert_eq!(d.bytes("x.md").unwrap(), b"a\nb\n");
    assert_eq!(d.op_rows(), 1);
    d.restart();
    assert_eq!(d.op_rows(), 0);
    assert_eq!(d.doc_text(id), "a\nb\n");
    assert_eq!(d.text(id), "a\nb\n");
    assert!(!dirty(&d, id));
    assert_eq!(base_text(&d, id), "a\nb\n");
    assert_eq!(d.file("x.md").as_deref(), Some("a\nb\n"));
}

#[test]
fn e25b_crash_before_write() {
    let (mut d, id) = e25_start();
    flush_crashing(&d, 1);
    assert_eq!(d.bytes("x.md").unwrap(), b"a\n");
    assert_eq!(d.op_rows(), 1);
    d.restart();
    assert_eq!(d.op_rows(), 0);
    assert_eq!(d.doc_text(id), "a\nb\n");
    assert_eq!(d.text(id), "a\nb\n");
    assert_eq!(d.file("x.md").as_deref(), Some("a\nb\n"));
    assert!(!dirty(&d, id));
}

/// After the write, another editor changes the file, then the process dies.
fn e25_outside_after_write(edit: &[u8]) -> (Device, FileId) {
    let (mut d, id) = e25_start();
    flush_crashing(&d, 2);
    d.write_outside("x.md", edit);
    d.restart();
    (d, id)
}

#[test]
fn e25c_outside_edit_after_write_uses_candidate() {
    let (d, id) = e25_outside_after_write(b"a\nbc\n");
    assert_eq!(d.doc_text(id), "a\nbc\n");
    assert_eq!(d.text(id), "a\nbc\n");
    assert_eq!(d.file("x.md").as_deref(), Some("a\nbc\n"));
    assert_eq!(d.op_rows(), 0);
}

#[test]
fn e25d_tie_goes_to_candidate() {
    let (d, id) = e25_outside_after_write(b"a\nB\n");
    assert_eq!(d.doc_text(id), "a\nB\n");
    assert_eq!(d.text(id), "a\nB\n");
    assert_eq!(d.file("x.md").as_deref(), Some("a\nB\n"));
}

#[test]
fn e26_restart_replays_base_and_tail() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(26);
        let mut d = Device::new(&env, backend);
        let id = note(&d, "x.md", "x\n");
        d.insert(id, 1, "y");
        d.insert(id, 2, "z");
        assert_eq!(d.file("x.md").as_deref(), Some("x\n"));
        d.restart();
        assert_eq!(d.text(id), "xyz\n");
        assert_eq!(d.file("x.md").as_deref(), Some("xyz\n"));
        assert!(!dirty(&d, id));
        assert_eq!(base_text(&d, id), "xyz\n");
    }
}

/// A fetch hook that hands over another replica's updates.
struct Canned(Vec<SyncItem>);

impl crate::vault::RemoteFetch for Canned {
    fn fetch(&self, _id: FileId) -> crate::env::BoxFuture<'static, Vec<SyncItem>> {
        let items = self.0.clone();
        Box::pin(async move { items })
    }
}

/// E26a's start: A and B attached and synced on `Milk\n`; A merges `Milk\nEggs\n` from
/// Obsidian, and `then` runs on A before B fetches.
fn e26a(b_file: &[u8], then: impl FnOnce(&Device, FileId)) -> (Device, Device, FileId) {
    let env = env(26);
    let (a, b) = pair(&env, Backend::Memory);
    let id = note(&a, "list.md", "Milk\n");
    exchange(&a, &b);
    assert_eq!(b.file("list.md").as_deref(), Some("Milk\n"));
    a.write_outside("list.md", b"Milk\nEggs\n");
    check(&a, "list.md");
    then(&a, id);
    a.settle();
    let since = b.run(b.vault.replica_state()).unwrap();
    let items = a.run(a.vault.export_since(since)).unwrap();
    let notes: Vec<SyncItem> = items
        .into_iter()
        .filter(|i| matches!(i, SyncItem::Note(n, _) if *n == id))
        .collect();
    b.vault.set_fetch(Some(Arc::new(Canned(notes))));
    b.write_outside("list.md", b_file);
    (a, b, id)
}

#[test]
fn e26a_a_fetch_makes_it_equal() {
    let (_a, b, id) = e26a(b"Milk\nEggs\n", |_, _| {});
    let listener = b.run(b.vault.listen(id));
    check(&b, "list.md");
    b.settle();
    assert_eq!(b.text(id), "Milk\nEggs\n");
    // Only the received update; no edit of B's own.
    let signals: Vec<_> = core::iter::from_fn(|| listener.try_recv().ok()).collect();
    assert!(
        signals.iter().all(|s| matches!(
            s,
            NoteSignal::Update {
                origin: Origin::Sync,
                ..
            }
        )),
        "{signals:?}"
    );
    assert!(!dirty(&b, id));
    assert_eq!(b.file("list.md").as_deref(), Some("Milk\nEggs\n"));
}

#[test]
fn e26a_b_fetch_holds_more() {
    let (_a, b, id) = e26a(b"Milk\nEggs\n", |a, id| a.append(id, "Bread\n"));
    check(&b, "list.md");
    b.settle();
    assert_eq!(b.text(id), "Milk\nEggs\nBread\n");
    assert_eq!(b.file("list.md").as_deref(), Some("Milk\nEggs\nBread\n"));
}

#[test]
fn e26a_c_file_holds_more() {
    let (_a, b, id) = e26a(b"Milk\nEggs\nJam\n", |_, _| {});
    check(&b, "list.md");
    b.settle();
    assert_eq!(b.text(id), "Milk\nEggs\nJam\n");
    assert_eq!(b.file("list.md").as_deref(), Some("Milk\nEggs\nJam\n"));
}
