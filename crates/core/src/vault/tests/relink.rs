//! Link rewriting on rename and move (P1-08a): E36, E7a, folder moves, sessions,
//! suspended notes, a note whose document has not arrived, and a crash sweep.

use super::extra::{crash_sweep_by, outcome};
use super::*;
use crate::api::{DeleteMode, ErrorCode, ErrorKind, Event, FileId, Origin};
use crate::model::vaultdoc::{FileState, rewrites_of};
use crate::vault::model::NoteSignal;
use crate::vault::testkit::{exchange, exchange_vault_only};

const LINKS: RenameOptions = RenameOptions { update_links: true };

fn rename(d: &Device, id: FileId, to: &str) {
    d.run(d.vault.rename(id, Device::path(to), LINKS)).unwrap();
    d.settle();
}

fn warned(events: &[Event], code: ErrorCode) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::Warning { error } if error.fields().code == code))
}

#[test]
fn e36_a_rename_rewrites_links() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(360);
        let d = Device::new(&env, backend);
        let foo = d.create("Foo.md", "foo\n");
        let x = d.create("X.md", "See [[Foo]].\n");
        let y = d.create("Y.md", "No link.\n");
        d.settle();
        let rx = d.run(d.vault.listen(x));
        rename(&d, foo, "Bar.md");
        assert_eq!(d.text(x), "See [[Bar]].\n");
        assert_eq!(d.file("X.md").as_deref(), Some("See [[Bar]].\n"));
        assert_eq!(d.text(y), "No link.\n");
        // The register lists the rewrite: the core's client, three new characters.
        let (rw, client) = d.run(async {
            let mut m = d.vault.inner().model.lock().await;
            let rec = m.vault.snapshot.files[&foo].clone();
            let client = m.note(x).await.unwrap().doc.client_id();
            (rewrites_of(rec.name.rw.as_ref().unwrap()), client)
        });
        let (c, from, to) = rw[&x];
        assert_eq!(c, client.get());
        assert_eq!(to - from, 3);
        assert_eq!(rw.len(), 1);
        // Sessions on X hear one update, from the core (no session made it).
        let mut updates = Vec::new();
        while let Ok(signal) = rx.try_recv() {
            updates.push(signal);
        }
        assert!(
            matches!(
                &updates[..],
                [NoteSignal::Update {
                    origin: Origin::Local,
                    by: None,
                    ..
                }]
            ),
            "{updates:?}"
        );
    }
}

#[test]
fn without_update_links_nothing_is_rewritten() {
    let env = env(361);
    let d = Device::new(&env, Backend::Memory);
    let foo = d.create("Foo.md", "foo\n");
    let x = d.create("X.md", "See [[Foo]].\n");
    d.run(
        d.vault
            .rename(foo, Device::path("Bar.md"), RenameOptions::default()),
    )
    .unwrap();
    d.settle();
    assert_eq!(d.text(x), "See [[Foo]].\n");
    let rec =
        d.run(async { d.vault.inner().model.lock().await.vault.snapshot.files[&foo].clone() });
    assert!(rec.name.rw.is_none());
}

#[test]
fn a_folder_move_rewrites_links_into_it_and_out_of_it() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(362);
        let d = Device::new(&env, backend);
        d.create(
            "Work/Plan.md",
            "Back to [index](../Index.md) and [[Other]].\n",
        );
        d.create("Work/Deep/Other.md", "[[Plan]]\n");
        let index = d.create(
            "Index.md",
            "[[Work/Plan]] [p](Work/Plan.md) [[Deep/Other|o]] [[Plan]] ![[Work/pic.png]]\n",
        );
        d.run(
            d.vault
                .write_file(Device::path("Work/pic.png"), vec![1, 2, 3], false, None),
        )
        .unwrap();
        d.settle();
        d.run(
            d.vault
                .rename_folder(Device::path("Work"), Device::path("Archive/Job"), LINKS),
        )
        .unwrap();
        d.settle();
        assert_eq!(
            d.text(index),
            "[[Job/Plan]] [p](Job/Plan.md) [[Deep/Other|o]] [[Plan]] ![[Job/pic.png]]\n"
        );
        let plan = d.id("Archive/Job/Plan.md");
        assert_eq!(
            d.text(plan),
            "Back to [index](../../Index.md) and [[Other]].\n"
        );
        assert_eq!(d.text(d.id("Archive/Job/Deep/Other.md")), "[[Plan]]\n");
        // The folder's register lists the two notes rewritten.
        let rw = d.run(async {
            let m = d.vault.inner().model.lock().await;
            let rec = m
                .vault
                .snapshot
                .folders
                .values()
                .find(|f| f.name.value == "Job")
                .unwrap()
                .clone();
            rewrites_of(rec.name.rw.as_ref().unwrap())
        });
        assert_eq!(rw.keys().copied().collect::<Vec<_>>().len(), 2);
        assert!(rw.contains_key(&index) && rw.contains_key(&plan));
    }
}

#[test]
fn a_suspended_note_is_skipped_with_a_warning() {
    let env = env(363);
    let d = Device::new(&env, Backend::Memory);
    let foo = d.create("Foo.md", "foo\n");
    let x = d.create("X.md", "[[Foo]]\n");
    let z = d.create("Z.md", "[[Foo]]\n");
    d.settle();
    d.write_outside("X.md", b"\xff[[Foo]]\n");
    d.run(d.vault.check_path(Device::path("X.md"))).unwrap();
    d.settle();
    assert!(d.run(async { d.vault.inner().model.lock().await.files[&x].suspended }));
    let events = d.events(|d| rename(d, foo, "Bar.md"));
    assert!(warned(&events, ErrorCode::NotEditable), "{events:?}");
    assert_eq!(d.bytes("X.md").unwrap(), b"\xff[[Foo]]\n");
    assert_eq!(d.text(z), "[[Bar]]\n");
    assert_eq!(d.view()[&foo], "Bar.md");
}

#[test]
fn a_rename_waits_for_every_notes_document() {
    let env = env(364);
    let (a, b) = pair(&env, Backend::Memory);
    let foo = a.create("Foo.md", "foo\n");
    a.create("X.md", "[[Foo]]\n");
    a.settle();
    exchange_vault_only(&a, &b);
    let err = b
        .run(b.vault.rename(foo, Device::path("Bar.md"), LINKS))
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Busy);
    exchange(&a, &b);
    rename(&b, foo, "Bar.md");
    assert_eq!(b.text(b.id("X.md")), "[[Bar]]\n");
}

#[test]
fn e7a_a_link_rewrite_and_a_delete_at_once() {
    let env = env(365);
    let (a, b) = pair(&env, Backend::Memory);
    let foo = a.create("Foo.md", "foo\n");
    let x = a.create("X.md", "See [[Foo]].\n");
    exchange(&a, &b);
    b.run(b.vault.delete(x, DeleteMode::Trash)).unwrap();
    b.settle();
    rename(&a, foo, "Bar.md");
    let events = a.events(|a| {
        exchange(a, &b);
        exchange(a, &b);
    });
    assert!(!warned(&events, ErrorCode::Resurrected), "{events:?}");
    for d in [&a, &b] {
        d.settle();
        let rec =
            d.run(async { d.vault.inner().model.lock().await.vault.snapshot.files[&x].clone() });
        assert!(
            matches!(rec.state(), FileState::Trashed(_)),
            "{:?}",
            rec.state()
        );
        assert!(!d.view().contains_key(&x));
        assert_eq!(d.view()[&foo], "Bar.md");
    }
}

#[test]
fn a_received_rename_rewrites_nothing() {
    // L2: only the device where the user renamed rewrites; the other only receives.
    let env = env(366);
    let (a, b) = pair(&env, Backend::Memory);
    let foo = a.create("Foo.md", "foo\n");
    let x = a.create("X.md", "[[Foo]]\n");
    exchange(&a, &b);
    rename(&a, foo, "Bar.md");
    exchange(&a, &b);
    b.settle();
    assert_eq!(b.text(x), "[[Bar]]\n");
    exchange(&a, &b);
    for d in [&a, &b] {
        assert_eq!(d.text(x), "[[Bar]]\n");
    }
}

#[test]
fn crash_sweep_rename_with_links() {
    crash_sweep_by(
        || {
            let d = Device::new(&env(367), Backend::Memory);
            d.create("Foo.md", "foo\n");
            d.create("X.md", "See [[Foo]] and [[Foo#h]].\n");
            d.create("Sub/Y.md", "[y](../Foo.md)\n");
            d
        },
        |d| d,
        |d| {
            let id = d.id("Foo.md");
            let _ = d.run(d.vault.rename(id, Device::path("Sub/Bar.md"), LINKS));
        },
        |_| {},
        &["Bar]]", "Bar#h", "Bar.md)"],
        |d| {
            // The rename and the rewrites go together: never one without the other.
            let out = outcome(d);
            if let Some(id) = out
                .0
                .iter()
                .find(|(_, p)| p.ends_with("Bar.md"))
                .map(|(id, _)| *id)
            {
                assert_eq!(d.view()[&id], "Sub/Bar.md");
                assert_eq!(d.text(d.id("X.md")), "See [[Bar]] and [[Bar#h]].\n");
            }
            out
        },
    );
}
