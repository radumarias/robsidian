//! Document sessions (P1-05a): two sessions on one note converge, an editor never gets its
//! own update back, updates the core makes reach every session with their origin, and a
//! reload or a lineage change sends a `Reset`.

use yrs::updates::decoder::Decode;
use yrs::{Doc, GetString, ReadTxn, StateVector, Text, TextRef, Transact, Update};

use super::{Backend, Device, env};
use crate::api::{DocEvent, DocSnapshot, ErrorCode, ErrorKind, FileId, LineageId, Origin};
use crate::model::TEXT_ROOT;
use crate::model::client::{fresh_client, new_doc};
use crate::vault::DocSession;
use crate::vault::model::NoteSignal;

/// An editor's side of a session: a document built from the snapshot, as `yjs` builds it.
pub(super) struct Editor {
    pub(super) session: DocSession,
    doc: Doc,
    text: TextRef,
    pub(super) lineage: LineageId,
}

impl Editor {
    pub(super) fn open(d: &Device, id: FileId) -> Self {
        let (session, snapshot) = d.run(d.vault.open_doc(id)).expect("open_doc");
        let (doc, text) = Self::build(d, &snapshot);
        Self {
            session,
            doc,
            text,
            lineage: snapshot.lineage,
        }
    }

    fn build(d: &Device, snapshot: &DocSnapshot) -> (Doc, TextRef) {
        let sv = StateVector::decode_v1(&snapshot.state_vector).expect("state vector");
        let doc = new_doc("editor", fresh_client(&*d.env, &sv));
        {
            let mut txn = doc.transact_mut_with("core");
            txn.apply_update(Update::decode_v1(&snapshot.update).expect("update"))
                .expect("apply");
        }
        let text = doc.get_or_insert_text(TEXT_ROOT);
        (doc, text)
    }

    pub(super) fn string(&self) -> String {
        self.text.get_string(&self.doc.transact())
    }

    /// Types `s` at `index` and returns the update the editor would send.
    pub(super) fn type_at(&self, index: u32, s: &str) -> Vec<u8> {
        let before = self.doc.transact().state_vector();
        {
            let mut txn = self.doc.transact_mut();
            self.text.insert(&mut txn, index, s);
        }
        self.doc.transact().encode_diff_v1(&before)
    }

    /// Replaces `len` characters at `index` with `s`, as an undo or a paste would, and
    /// returns the update the editor would send.
    pub(super) fn replace_at(&self, index: u32, len: u32, s: &str) -> Vec<u8> {
        let before = self.doc.transact().state_vector();
        {
            let mut txn = self.doc.transact_mut();
            self.text.remove_range(&mut txn, index, len);
            self.text.insert(&mut txn, index, s);
        }
        self.doc.transact().encode_diff_v1(&before)
    }

    pub(super) fn send(&self, d: &Device, update: Vec<u8>) -> crate::Result<()> {
        d.run(self.session.apply_update(self.lineage, update))
    }

    /// Applies an update the core sent, as `receive` does.
    pub(super) fn apply(&self, update: &[u8]) {
        let mut txn = self.doc.transact_mut_with("core");
        txn.apply_update(Update::decode_v1(update).expect("update"))
            .expect("apply");
    }

    /// Every event queued now.
    pub(super) fn events(&self, d: &Device) -> Vec<DocEvent> {
        d.settle();
        let stream = self.session.events();
        let mut out = Vec::new();
        while let Some(Some(event)) = d.env.run_until(stream.next(), 10) {
            out.push(event);
        }
        out
    }

    /// Applies what the core sent, as the web editor does: updates with the core's origin,
    /// a `Reset` by its lineage. Returns the origins of the updates.
    pub(super) fn receive(&mut self, d: &Device) -> Vec<Origin> {
        let mut origins = Vec::new();
        for event in self.events(d) {
            match event {
                DocEvent::Update { update, origin, .. } => {
                    let mut txn = self.doc.transact_mut_with("core");
                    txn.apply_update(Update::decode_v1(&update).expect("update"))
                        .expect("apply");
                    origins.push(origin);
                }
                DocEvent::Reset { snapshot } => self.reset(d, &snapshot),
            }
        }
        origins
    }

    /// Same lineage: apply the snapshot and send what the core lacks. Another lineage: a
    /// new document.
    fn reset(&mut self, d: &Device, snapshot: &DocSnapshot) {
        if snapshot.lineage == self.lineage {
            {
                let mut txn = self.doc.transact_mut_with("core");
                txn.apply_update(Update::decode_v1(&snapshot.update).expect("update"))
                    .expect("apply");
            }
            let sv = StateVector::decode_v1(&snapshot.state_vector).expect("state vector");
            let missing = self.doc.transact().encode_diff_v1(&sv);
            self.send(d, missing).expect("resync");
        } else {
            let (doc, text) = Self::build(d, snapshot);
            self.doc = doc;
            self.text = text;
            self.lineage = snapshot.lineage;
        }
    }
}

fn note(d: &Device, path: &str, text: &str) -> FileId {
    let id = d.create(path, text);
    d.settle();
    id
}

#[test]
fn two_sessions_on_one_note_converge() {
    let env = env(501);
    for backend in [Backend::Memory, Backend::Colocated] {
        let d = Device::new(&env, backend);
        let id = note(&d, "a.md", "a\n");
        let t1 = Editor::open(&d, id);
        let mut t2 = Editor::open(&d, id);
        assert_ne!(t1.session.id(), t2.session.id());
        assert_eq!(t1.lineage, t2.lineage);
        assert_eq!(t1.string(), "a\n");

        // Concurrent edits: each editor types before it has seen the other's.
        let u1 = t1.type_at(1, "x");
        let u2 = t2.type_at(2, "y\n");
        t1.send(&d, u1).unwrap();
        t2.send(&d, u2).unwrap();
        for i in 0..20 {
            let u = t1.type_at(0, &format!("{i}"));
            t1.send(&d, u).unwrap();
            let len = t2.text.len(&t2.doc.transact());
            let u = t2.type_at(len, "z");
            t2.send(&d, u).unwrap();
        }

        // Each gets only the other's updates, as one merged update per run of one origin.
        let e1 = t1.events(&d);
        assert_eq!(e1.len(), 1, "{e1:?}");
        for e in e1 {
            let DocEvent::Update {
                update,
                origin,
                file_id,
            } = e
            else {
                panic!("an update")
            };
            assert_eq!((origin, file_id), (Origin::Local, id));
            let mut txn = t1.doc.transact_mut_with("core");
            txn.apply_update(Update::decode_v1(&update).unwrap())
                .unwrap();
        }
        let o2 = t2.receive(&d);
        assert_eq!(o2, vec![Origin::Local]);

        let core = d.text(id);
        assert_eq!(t1.string(), core);
        assert_eq!(t2.string(), core);
        assert!(core.contains('x') && core.contains("y\n") && core.contains("zz"));
        // Nothing more is queued: neither editor got its own update back.
        assert_eq!(t1.events(&d), Vec::<DocEvent>::new());
        assert_eq!(t2.events(&d), Vec::<DocEvent>::new());

        // The file follows.
        d.settle();
        assert_eq!(d.file("a.md").unwrap(), core);
    }
}

#[test]
fn an_update_the_core_makes_reaches_every_session_with_its_origin() {
    let env = env(502);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    let mut t1 = Editor::open(&d, id);
    let mut t2 = Editor::open(&d, id);

    // An outside change to the file.
    d.env.advance(core::time::Duration::from_secs(1));
    d.write_outside("a.md", b"a\nfrom disk\n");
    d.run(d.vault.check_path(Device::path("a.md"))).unwrap();
    assert_eq!(t1.receive(&d), vec![Origin::Disk]);
    assert_eq!(t2.receive(&d), vec![Origin::Disk]);
    assert_eq!(t1.string(), "a\nfrom disk\n");

    // `write_file` onto the note: an edit made by the core with origin `Local`, which
    // neither session made, so both get it.
    d.run(d.vault.write_file(
        Device::path("a.md"),
        b"a\nfrom disk\nwritten\n".to_vec(),
        true,
        None,
    ))
    .unwrap();
    assert_eq!(t1.receive(&d), vec![Origin::Local]);
    assert_eq!(t2.receive(&d), vec![Origin::Local]);
    assert_eq!(t1.string(), "a\nfrom disk\nwritten\n");
    assert_eq!(t2.string(), t1.string());

    // An editor typing after that still merges.
    let u = t2.type_at(0, "# ");
    t2.send(&d, u).unwrap();
    t1.receive(&d);
    assert_eq!(t1.string(), "# a\nfrom disk\nwritten\n");
    assert_eq!(d.text(id), t1.string());
}

#[test]
fn a_failed_commit_sends_a_reset_with_the_same_lineage() {
    let env = env(503);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    let mut t1 = Editor::open(&d, id);
    let mut t2 = Editor::open(&d, id);
    let lineage = t1.lineage;

    d.state.fail_writes(1);
    let u = t1.type_at(1, "x");
    let err = t1.send(&d, u).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Storage);
    // The core dropped the update with its document; t1 still has it.
    assert_eq!(d.text(id), "a\n");
    let events = t1.events(&d);
    let [DocEvent::Reset { snapshot }] = events.as_slice() else {
        panic!("one reset: {events:?}")
    };
    assert_eq!(snapshot.lineage, lineage);
    assert_eq!(snapshot.session, t1.session.id());
    // Same lineage: t1 keeps its document and sends what the core lacks.
    t1.reset(&d, snapshot);
    assert_eq!(t1.lineage, lineage);
    assert_eq!(d.text(id), "ax\n");
    // t2 got a reset too, then t1's resync as an ordinary update.
    t2.receive(&d);
    assert_eq!(t2.string(), "ax\n");
    assert_eq!(t2.lineage, lineage);
}

#[test]
fn a_new_lineage_sends_a_reset_and_refuses_the_old_one() {
    let env = env(504);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    let mut t1 = Editor::open(&d, id);
    let old = t1.lineage;

    // The core replaces the note's local history, as a join's rules R1 to R3 will
    // (P1-02d): a new lineage, and the sessions are told.
    let new = d.run(async {
        let mut m = d.vault.inner().model.lock().await;
        let note = m.note(id).await.unwrap();
        note.lineage = LineageId::generate(&*d.env);
        let new = note.lineage;
        m.signal(id, &NoteSignal::Reloaded { lineage: new });
        new
    });
    assert_ne!(old, new);

    // An update sent against the old lineage is refused.
    let u = t1.type_at(0, "lost ");
    let err = t1.send(&d, u).unwrap_err();
    assert_eq!(
        (err.kind(), err.code()),
        (ErrorKind::Conflict, ErrorCode::LineageChanged)
    );
    assert_eq!(d.text(id), "a\n");

    // One `Reset` with the new lineage: the refusal does not send a second one.
    let events = t1.events(&d);
    let [DocEvent::Reset { snapshot }] = events.as_slice() else {
        panic!("one reset: {events:?}")
    };
    assert_eq!(snapshot.lineage, new);
    // Another lineage: the editor replaces its document, and its unsent text goes with it.
    t1.reset(&d, snapshot);
    assert_eq!(t1.lineage, new);
    assert_eq!(t1.string(), "a\n");
    let u = t1.type_at(1, "b");
    t1.send(&d, u).unwrap();
    assert_eq!(d.text(id), "ab\n");
}

#[test]
fn a_stale_lineage_alone_sends_a_reset() {
    let env = env(505);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    let mut t1 = Editor::open(&d, id);
    let real = t1.lineage;
    // The editor holds a lineage it was never told (an old epoch's, say).
    t1.lineage = LineageId::generate(&*d.env);
    let u = t1.type_at(0, "x");
    assert_eq!(
        t1.send(&d, u).unwrap_err().code(),
        ErrorCode::LineageChanged
    );
    // The session had told it `real`, so no `Reset` is needed and none is sent.
    assert_eq!(t1.events(&d), Vec::<DocEvent>::new());
    t1.lineage = real;
    t1.receive(&d);
    assert_eq!(d.text(id), "a\n");
}

#[test]
fn closing_ends_a_session_and_the_vault_ends_them_all() {
    let env = env(506);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    let t1 = Editor::open(&d, id);
    let t2 = Editor::open(&d, id);
    let t3 = Editor::open(&d, id);

    // An update queued for t1 is not delivered once t1 closes.
    let u = t2.type_at(0, "x");
    t2.send(&d, u).unwrap();
    let stream = t1.session.events();
    d.run(t1.session.close()).unwrap();
    assert_eq!(d.run(stream.next()), None);
    // The others go on.
    let u = t3.type_at(0, "y");
    t3.send(&d, u).unwrap();
    assert_eq!(t2.events(&d).len(), 1);
    let listeners = d.run(async {
        let m = d.vault.inner().model.lock().await;
        m.listeners
            .get(&id)
            .map_or(0, |l| l.iter().filter(|t| !t.is_closed()).count())
    });
    assert_eq!(listeners, 2);

    // Dropping a session ends it too.
    let stream2 = t2.session.events();
    drop(t2);
    assert_eq!(d.run(stream2.next()), None);

    // Closing the vault ends the rest.
    let stream3 = t3.session.events();
    d.run(d.vault.close()).unwrap();
    assert_eq!(d.run(stream3.next()), None);
    let u = t3.type_at(0, "z");
    assert!(matches!(t3.send(&d, u), Err(crate::Error::Closed)));
    assert!(matches!(
        d.run(d.vault.open_doc(id)),
        Err(crate::Error::Closed)
    ));
}

#[test]
fn sessions_refuse_what_is_not_an_editable_note() {
    let env = env(507);
    let d = Device::new(&env, Backend::Memory);
    let id = note(&d, "a.md", "a\n");
    d.write_outside("pic.png", &[0x89, b'P', b'N', b'G']);
    d.run(d.vault.check_path(Device::path("pic.png"))).unwrap();
    d.settle();
    let pic = d.id("pic.png");
    let err = d.run(d.vault.open_doc(pic)).err().unwrap();
    assert_eq!(err.code(), ErrorCode::NotANote);

    let t1 = Editor::open(&d, id);
    let err = t1.send(&d, vec![1, 2, 3]).unwrap_err();
    assert_eq!(err.code(), ErrorCode::UpdateMalformed);
    assert_eq!(d.text(id), "a\n");
}

#[test]
fn e41c_a_merged_notes_session_moves_to_the_keeper() {
    let (a, b, da, db) = super::path_map::daily_twins(Backend::Memory);
    let mut t = Editor::open(&b, db);
    let before = t.lineage;
    crate::vault::testkit::exchange(&a, &b);
    crate::vault::testkit::exchange(&a, &b);
    let events = t.events(&b);
    let Some(DocEvent::Reset { snapshot }) = events.last() else {
        panic!("a reset: {events:?}")
    };
    // The keeper's document, under the keeper's id and lineage.
    assert_eq!(snapshot.file_id, da);
    assert_ne!(snapshot.lineage, before);
    t.reset(&b, snapshot);
    assert_eq!(t.string(), super::path_map::MERGED);
    // Edits through the old id's session now reach the keeper.
    let u = t.type_at(0, "x");
    t.send(&b, u).unwrap();
    assert_eq!(b.text(da), format!("x{}", super::path_map::MERGED));
}

/// P1-16b (docs/design/performance.md, "State-vector growth"): how a note's state vector and
/// stored document grow over many sessions. Each session reloads the vault (a fresh core
/// client) and opens an editor that types one character (a fresh editor client); every
/// tenth session an outside edit is merged first, so the core's own client writes too. A
/// measurement: run alone, optimized
/// (`cargo test --release -p robsidian-core --lib -- --test-threads=1 state_vector_growth --nocapture`).
#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(debug_assertions, ignore = "a measurement: run alone with --release")]
fn state_vector_growth_over_many_sessions() {
    use std::time::Instant;

    const SESSIONS: usize = 2_000;

    let env = env(511);
    let mut d = Device::new(&env, Backend::Colocated);
    let id = note(&d, "Daily.md", "# Daily\n\n");
    let mut rows = Vec::new();
    for i in 1..=SESSIONS {
        d.restart();
        if i % 10 == 0 {
            let text = format!("{}outside {i}\n", d.file("Daily.md").expect("the file"));
            d.write_outside("Daily.md", text.as_bytes());
            d.run(d.vault.rescan()).expect("rescan");
            d.settle();
        }
        let start = Instant::now();
        let editor = Editor::open(&d, id);
        let open = start.elapsed();
        let len = editor.text.len(&editor.doc.transact());
        let u = editor.type_at(len, "x");
        let start = Instant::now();
        editor.send(&d, u).expect("send");
        let apply = start.elapsed();
        d.run(editor.session.close()).expect("close");
        d.settle();
        if [1, 10, 100, 500, 1_000, SESSIONS].contains(&i) {
            let (session, snapshot) = d.run(d.vault.open_doc(id)).expect("open_doc");
            d.run(session.close()).expect("close");
            let sv = StateVector::decode_v1(&snapshot.state_vector).expect("state vector");
            rows.push((
                i,
                sv.len(),
                snapshot.state_vector.len(),
                snapshot.update.len(),
                d.text(id).len(),
                open,
                apply,
            ));
        }
    }
    for (i, clients, sv, update, text, open, apply) in &rows {
        eprintln!(
            "state vector after {i} sessions: {clients} clients, {sv} bytes; document \
             {update} bytes for {text} bytes of text; open_doc {} us, apply_update {} us",
            open.as_micros(),
            apply.as_micros()
        );
    }
    let &(_, clients, sv, ..) = rows.last().expect("rows");
    // About ten bytes a client, one client per session that wrote.
    assert!(clients <= SESSIONS + SESSIONS / 10 + 2, "{clients} clients");
    assert!(sv <= 12 * clients + 16, "{sv} bytes for {clients} clients");
}

/// Polls every future until all are done; their outputs in order.
async fn join_all<F: core::future::Future + Unpin>(mut futures: Vec<F>) -> Vec<F::Output> {
    let mut out: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    core::future::poll_fn(|cx| {
        let mut pending = false;
        for (future, slot) in futures.iter_mut().zip(out.iter_mut()) {
            if slot.is_none() {
                match core::pin::Pin::new(future).poll(cx) {
                    core::task::Poll::Ready(value) => *slot = Some(value),
                    core::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            core::task::Poll::Pending
        } else {
            core::task::Poll::Ready(())
        }
    })
    .await;
    out.into_iter().map(|o| o.expect("done")).collect()
}

/// The editor sends each edit at once, without waiting for the reply before (P1-15a). The
/// updates that wait while one is applied are applied in the order sent, merged into one
/// commit, and each is answered.
#[test]
fn updates_sent_without_waiting_are_applied_in_order_in_one_group_commit() {
    let env = env(509);
    for backend in [Backend::Memory, Backend::Colocated] {
        let d = Device::new(&env, backend);
        let id = note(&d, "a.md", "");
        let t1 = Editor::open(&d, id);
        let mut t2 = Editor::open(&d, id);
        let tail_seq = |d: &Device| {
            d.run(d.state.read(|conn| {
                Ok::<i64, crate::Error>(conn.query_row(
                    "SELECT coalesce(max(seq), 0) FROM sqlite_sequence WHERE name = 'dm_tail'",
                    [],
                    |r| r.get(0),
                )?)
            }))
            .unwrap()
        };
        let before = tail_seq(&d);
        // Twenty keystrokes, each typed after the one before, all sent before any answer.
        let typed = "the quick brown fox!";
        let updates: Vec<Vec<u8>> = typed
            .chars()
            .enumerate()
            .map(|(i, c)| t1.type_at(u32::try_from(i).unwrap(), &c.to_string()))
            .collect();
        let sends: Vec<_> = updates
            .into_iter()
            .map(|u| Box::pin(t1.session.apply_update(t1.lineage, u)))
            .collect();
        let results = d.run(join_all(sends));
        assert!(results.iter().all(Result::is_ok), "{results:?}");
        assert_eq!(d.text(id), typed);
        // The first update alone, then the nineteen that waited for it in one commit.
        let commits = tail_seq(&d) - before;
        assert!(
            (1..=2).contains(&commits),
            "{commits} commits for {} updates",
            typed.len()
        );
        t2.receive(&d);
        assert_eq!(t2.string(), typed);

        // A stale lineage in the group fails alone; the others are applied.
        let good = t1.type_at(u32::try_from(typed.len()).unwrap(), ".");
        let stale = LineageId::generate(&*d.env);
        let sends = vec![
            Box::pin(t1.session.apply_update(t1.lineage, t1.type_at(0, ">"))),
            Box::pin(t1.session.apply_update(stale, vec![0, 0])),
            Box::pin(t1.session.apply_update(t1.lineage, good)),
        ];
        let results = d.run(join_all(sends));
        assert!(results[0].is_ok() && results[2].is_ok(), "{results:?}");
        assert_eq!(
            results[1].as_ref().unwrap_err().code(),
            ErrorCode::LineageChanged
        );
        assert_eq!(d.text(id), format!(">{typed}."));
    }
}
