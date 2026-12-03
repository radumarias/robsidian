//! The path map: E1 to E13 and E17.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::api::{ErrorKind, Event, Origin};
use crate::model::genesis::genesis_id;
use crate::model::vaultdoc::{Entry, Field, FileState, Mark, Parent, Remembered};
use crate::vault::replica::SyncItem;
use crate::vault::testkit::{assert_converged, exchange, send, try_send};

#[test]
fn e01_create_note_in_new_folder() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(1);
        let a = Device::new(&env, backend);
        let mut id = None;
        let events = a.events(|a| id = Some(a.create("Inbox/Idea.md", "# Idea\n")));
        let id = id.unwrap();
        assert_eq!(a.file("Inbox/Idea.md").as_deref(), Some("# Idea\n"));
        let (rec, folder) = a.run(async {
            let m = a.vault.inner().model.lock().await;
            let rec = m.vault.snapshot.files[&id].clone();
            let Parent::Folder(d) = rec.parent.value else {
                panic!("parent")
            };
            (rec, m.vault.snapshot.folders[&d].clone())
        });
        assert_eq!(rec.name.value, "Idea.md");
        assert_eq!((rec.name.rev, rec.name.base), (1, 0));
        assert_eq!(rec.state(), FileState::Live);
        assert_eq!(rec.genesis, genesis_id("# Idea\n"));
        assert_eq!(folder.name.value, "Inbox");
        assert_eq!((folder.name.rev, folder.parent.value), (1, Parent::Root));
        // One item, the genesis client at clocks 0 to 6.
        let sv = a.run(async {
            let mut m = a.vault.inner().model.lock().await;
            m.note_sv(id).await.unwrap()
        });
        let g = yrs::ClientID::new(genesis_id("# Idea\n").unwrap());
        assert_eq!(sv.get(&g), 7);
        assert_eq!(sv.len(), 1);
        let kinds: Vec<_> = events
            .iter()
            .filter(|e| !matches!(e, Event::FileChanged { .. } | Event::IndexUpdated { .. }))
            .cloned()
            .collect();
        assert!(
            matches!(
                &kinds[..],
                [Event::FolderCreated { path, origin: Origin::Local }, Event::EntryCreated { entry, origin: Origin::Local }]
                    if path.as_str() == "Inbox" && entry.path.as_str() == "Inbox/Idea.md"
            ),
            "{kinds:?}"
        );
    }
}

#[test]
fn e02_concurrent_renames_settle_on_one() {
    let env = env(2);
    let (a, b) = pair(&env, Backend::Memory);
    let id = a.create("Foo.md", "foo\n");
    exchange(&a, &b);
    assert_eq!(b.file("Foo.md").as_deref(), Some("foo\n"));
    a.run(
        a.vault
            .rename(id, Device::path("Bar.md"), RenameOptions::default()),
    )
    .unwrap();
    b.run(
        b.vault
            .rename(id, Device::path("Baz.md"), RenameOptions::default()),
    )
    .unwrap();
    exchange(&a, &b);
    assert_converged(&a, &b);
    let name = a.view()[&id].clone();
    assert!(name == "Bar.md" || name == "Baz.md");
    for d in [&a, &b] {
        assert_eq!(d.file(&name).as_deref(), Some("foo\n"));
        assert_eq!(d.tree().len(), 1, "{:?}", d.tree().keys());
    }
}

fn rec(d: &Device, id: crate::api::FileId) -> crate::model::vaultdoc::FileRec {
    d.run(async {
        let m = d.vault.inner().model.lock().await;
        m.vault.snapshot.files[&id].clone()
    })
}

fn folder_rec(
    d: &Device,
    path: &str,
) -> (crate::model::FolderId, crate::model::vaultdoc::FolderRec) {
    d.run(async {
        let m = d.vault.inner().model.lock().await;
        let id = m.vault.view.folder_at(&Device::path(path)).expect("folder");
        (id, m.vault.snapshot.folders[&id].clone())
    })
}

fn rename(d: &Device, id: crate::api::FileId, to: &str) {
    d.run(
        d.vault
            .rename(id, Device::path(to), RenameOptions::default()),
    )
    .unwrap();
}

fn rename_folder(d: &Device, from: &str, to: &str) {
    d.run(d.vault.rename_folder(
        Device::path(from),
        Device::path(to),
        RenameOptions::default(),
    ))
    .unwrap();
}

fn trash(d: &Device, id: crate::api::FileId) {
    d.run(d.vault.delete(id, crate::api::DeleteMode::Trash))
        .unwrap();
}

fn names(d: &Device) -> Vec<String> {
    d.tree().keys().cloned().collect()
}

#[test]
fn e03_rename_and_move_both_stick() {
    let env = env(3);
    let (a, b) = pair(&env, Backend::Memory);
    let id = a.create("Foo.md", "foo\n");
    a.run(a.vault.create_folder(Device::path("Archive")))
        .unwrap();
    exchange(&a, &b);
    rename(&a, id, "Qux.md");
    rename(&b, id, "Archive/Foo.md");
    exchange(&a, &b);
    assert_converged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(d.view()[&id], "Archive/Qux.md");
        assert_eq!(names(d), vec!["Archive/Qux.md"]);
    }
    let r = rec(&a, id);
    // Each register keeps its own write: A's name, B's parent.
    assert_eq!((r.name.rev, r.name.base), (3, 1));
    assert_eq!((r.parent.rev, r.parent.base), (3, 1));
}

#[test]
fn e04_two_notes_at_one_path() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(4);
        let (a, b) = pair(&env, backend);
        let fa = a.create("Plan.md", "# Plan\n");
        exchange(&a, &b);
        // B's highest rev is higher than A's when the two meet.
        rename(&b, fa, "Draft.md");
        rename(&b, fa, "Roadmap.md");
        let fr = a.create("Roadmap.md", "# Roadmap\n");
        let mut events_a = Vec::new();
        let events_b = b.events(|b| {
            events_a = a.events(|a| exchange(a, b));
        });
        for d in [&a, &b] {
            assert_eq!(d.view()[&fr], "Roadmap.md");
            assert_eq!(d.view()[&fa], "Roadmap 1.md");
        }
        exchange(&a, &b);
        assert_converged(&a, &b);
        let r = rec(&a, fa);
        assert_eq!(r.name.value, "Roadmap 1.md");
        assert_eq!((r.name.rev, r.name.base), (4, 3));
        assert_eq!(r.name.by, crate::model::vaultdoc::By::Repair);
        for d in [&a, &b] {
            assert_eq!(d.file("Roadmap.md").as_deref(), Some("# Roadmap\n"));
            assert_eq!(d.file("Roadmap 1.md").as_deref(), Some("# Plan\n"));
            assert_eq!(names(d).len(), 2);
        }
        for events in [&events_a, &events_b] {
            assert!(
                events.iter().any(|e| matches!(e,
                Event::EntryRenamed { entry, origin: Origin::Sync, .. }
                    if entry.id == fa && entry.path.as_str() == "Roadmap 1.md")),
                "{events:?}"
            );
            assert!(events.iter().any(|e| matches!(e,
                Event::Warning { error } if error.fields().code == crate::api::ErrorCode::CollisionRenamed)),
                "{events:?}");
        }
    }
}

const T: &str = "# 2026-12-02\n\n## Log\n\n## Tasks\n";
pub(super) const MERGED: &str = "# 2026-12-02\n\n## Log\n- call Ana\n\n## Tasks\n- [ ] buy milk\n";

/// E5's start: `f:da` on A with a smaller `rev` than `f:db` on B, both edited.
pub(super) fn daily_twins(
    backend: Backend,
) -> (Device, Device, crate::api::FileId, crate::api::FileId) {
    let env = env(5);
    let (a, b) = pair(&env, backend);
    b.run(b.vault.create_folder(Device::path("Daily"))).unwrap();
    exchange(&a, &b);
    rename_folder(&b, "Daily", "Tmp");
    rename_folder(&b, "Tmp", "Daily");
    let da = a.create("Daily/2026-12-02.md", T);
    let db = b.create("Daily/2026-12-02.md", T);
    a.insert(da, 21, "- call Ana\n");
    b.append(db, "- [ ] buy milk\n");
    a.settle();
    assert!(rec(&a, da).name.rev < rec(&b, db).name.rev);
    (a, b, da, db)
}

#[test]
fn e05_daily_note_twins_merge() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let (a, b, da, db) = daily_twins(backend);
        let events = b.events(|b| exchange(&a, b));
        assert!(
            events.contains(&Event::FileIdReplaced { old: db, new: da }),
            "{events:?}"
        );
        exchange(&a, &b);
        assert_converged(&a, &b);
        for d in [&a, &b] {
            assert_eq!(d.text(da), MERGED);
            assert_eq!(d.file("Daily/2026-12-02.md").as_deref(), Some(MERGED));
            assert_eq!(names(d), vec!["Daily/2026-12-02.md"]);
            assert_eq!(rec(d, db).state(), FileState::Live);
            assert_eq!(
                rec(d, db).marks,
                std::collections::BTreeMap::from([(
                    da,
                    Mark::new(rec(d, db).rev(), rec(d, da).rev())
                )])
            );
        }
        // Applying the merge again changes nothing.
        exchange(&a, &b);
        assert_eq!(a.text(da), MERGED);
        assert_eq!(b.file("Daily/2026-12-02.md").as_deref(), Some(MERGED));
    }
}

#[test]
fn e05_merge_waits_for_the_keepers_document() {
    let (a, b, da, db) = daily_twins(Backend::Memory);
    crate::vault::testkit::exchange_vault_only(&a, &b);
    // The keeper has the path; B's file stays, B's edits go to f:db.
    assert_eq!(
        b.view().get(&da).map(String::as_str),
        Some("Daily/2026-12-02.md")
    );
    assert!(!b.view().contains_key(&db));
    assert_eq!(names(&b), vec!["Daily/2026-12-02.md"]);
    assert_eq!(b.text(da), format!("{T}- [ ] buy milk\n"));
    b.append(da, "- [ ] eggs\n");
    b.settle();
    assert_eq!(b.text(db), format!("{T}- [ ] buy milk\n- [ ] eggs\n"));
    assert_eq!(names(&b), vec!["Daily/2026-12-02.md"]);
    assert_eq!(
        b.file("Daily/2026-12-02.md").as_deref(),
        Some(format!("{T}- [ ] buy milk\n- [ ] eggs\n").as_str())
    );
    // A writes no file for f:db while it waits.
    assert_eq!(names(&a), vec!["Daily/2026-12-02.md"]);
    assert_eq!(
        a.file("Daily/2026-12-02.md").as_deref(),
        Some(format!("{}- call Ana\n\n## Tasks\n", &T[..21]).as_str())
    );
    // The documents arrive: as in the merge.
    exchange(&a, &b);
    exchange(&a, &b);
    assert_converged(&a, &b);
    let want = format!("{MERGED}- [ ] eggs\n");
    for d in [&a, &b] {
        assert_eq!(
            d.file("Daily/2026-12-02.md").as_deref(),
            Some(want.as_str())
        );
        assert_eq!(names(d), vec!["Daily/2026-12-02.md"]);
    }
}

#[test]
fn e06_delete_wins_over_rename() {
    let env = env(6);
    let (a, b) = pair(&env, Backend::Memory);
    let id = a.create("Old.md", "Draft\n");
    exchange(&a, &b);
    rename(&a, id, "New.md");
    trash(&b, id);
    assert_eq!(names(&b), vec![".trash/Old.md"]);
    let events = a.events(|a| exchange(a, &b));
    assert!(
        events.iter().any(|e| matches!(e,
        Event::EntryDeleted { id: d, origin: Origin::Sync, .. } if *d == id)),
        "{events:?}"
    );
    exchange(&a, &b);
    assert_converged(&a, &b);
    let r = rec(&a, id);
    assert_eq!(r.name.value, "New.md");
    assert!(matches!(r.state(), FileState::Trashed(_)));
    assert_eq!(names(&a), vec![".trash/New.md"]);
    assert_eq!(names(&b), vec![".trash/Old.md"]);
    // A restore brings it back as New.md, its file out of the trash.
    a.run(a.vault.restore(id)).unwrap();
    a.settle();
    assert_eq!(names(&a), vec!["New.md"]);
    exchange(&a, &b);
    assert_converged(&a, &b);
    assert_eq!(b.file("New.md").as_deref(), Some("Draft\n"));
    assert_eq!(names(&b), vec!["New.md"]);
}

#[test]
fn e07_edit_brings_a_deleted_note_back() {
    let env = env(7);
    let (a, b) = pair(&env, Backend::Memory);
    let id = a.create("Draft.md", "Draft\n");
    exchange(&a, &b);
    trash(&b, id);
    a.append(id, "more\n");
    a.settle();
    let events = a.events(|a| crate::vault::testkit::send(&b, a, false));
    assert!(
        events.iter().any(|e| matches!(e,
        Event::Warning { error } if error.fields().code == crate::api::ErrorCode::Resurrected)),
        "{events:?}"
    );
    a.settle();
    assert_eq!(rec(&a, id).state(), FileState::Live);
    exchange(&a, &b);
    exchange(&a, &b);
    assert_converged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(d.text(id), "Draft\nmore\n");
        assert_eq!(d.file("Draft.md").as_deref(), Some("Draft\nmore\n"));
        assert_eq!(names(d), vec!["Draft.md"]);
    }
}

fn work(env: &Arc<ManualEnv>) -> (Device, Device, crate::api::FileId) {
    let (a, b) = pair(env, Backend::Memory);
    let id = a.create("Work/a.md", "a\n");
    exchange(&a, &b);
    (a, b, id)
}

#[test]
fn e08_folder_rename_while_creating_inside() {
    let env = env(8);
    let (a, b, _) = work(&env);
    rename_folder(&a, "Work", "Job");
    b.create("Work/meeting.md", "m\n");
    exchange(&a, &b);
    assert_converged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(names(d), vec!["Job/a.md", "Job/meeting.md"]);
        assert_eq!(d.folders(), ["Job".to_owned()].into());
    }
}

#[test]
fn e09_folder_rename_and_file_rename() {
    let env = env(9);
    let (a, b, id) = work(&env);
    rename_folder(&a, "Work", "Job");
    rename(&b, id, "Work/b.md");
    exchange(&a, &b);
    assert_converged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(names(d), vec!["Job/b.md"]);
    }
}

#[test]
fn e10_folder_cycle_is_broken() {
    let env = env(10);
    let (a, b) = pair(&env, Backend::Memory);
    a.create("X/x.md", "x\n");
    a.create("Y/y.md", "y\n");
    exchange(&a, &b);
    b.run(b.vault.create_folder(Device::path("Z"))).unwrap();
    rename_folder(&a, "Y", "X/Y");
    rename_folder(&b, "X", "Y/X");
    assert_eq!(names(&b), vec!["Y/X/x.md", "Y/y.md"]);
    exchange(&a, &b);
    exchange(&a, &b);
    assert_converged(&a, &b);
    let (x, xr) = folder_rec(&a, "X");
    assert_eq!(xr.parent.value, Parent::Root);
    assert_eq!(xr.parent.by, crate::model::vaultdoc::By::Repair);
    // B's move (rev 4) is the greatest: the repair is `["", 5, 4, repair]`.
    assert_eq!((xr.parent.rev, xr.parent.base), (5, 4));
    let _ = x;
    for d in [&a, &b] {
        assert_eq!(names(d), vec!["X/Y/y.md", "X/x.md"]);
        assert!(d.folders().contains("X/Y"));
    }
}

#[test]
fn e11_twin_folders_merge() {
    let env = env(11);
    let (a, b) = pair(&env, Backend::Memory);
    let fa = a.create("Projects/a.md", "a\n");
    let fb = b.create("Projects/b.md", "b\n");
    exchange(&a, &b);
    exchange(&a, &b);
    assert_converged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(names(d), vec!["Projects/a.md", "Projects/b.md"]);
        assert_eq!(d.folders(), ["Projects".to_owned()].into());
    }
    // f:b's parent register is untouched, and a later move of it stands.
    let before = rec(&b, fb).parent.clone();
    assert_eq!(
        (before.rev, before.base, before.by),
        (1, 0, crate::model::vaultdoc::By::User)
    );
    rename(&b, fb, "b.md");
    exchange(&a, &b);
    exchange(&a, &b);
    assert_converged(&a, &b);
    assert_eq!(a.view()[&fb], "b.md");
    assert_eq!(a.view()[&fa], "Projects/a.md");
}

#[test]
fn e12_folder_delete_while_creating_inside() {
    let env = env(12);
    let (a, b, _) = work(&env);
    a.run(
        a.vault
            .delete_folder(Device::path("Work"), crate::api::DeleteMode::Trash),
    )
    .unwrap();
    assert_eq!(names(&a), vec![".trash/a.md"]);
    b.create("Work/new.md", "n\n");
    let events = a.events(|a| exchange(a, &b));
    assert!(
        events.iter().any(|e| matches!(e,
        Event::FolderCreated { path, origin: Origin::Sync } if path.as_str() == "Work")),
        "{events:?}"
    );
    exchange(&a, &b);
    assert_converged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(names(d), vec![".trash/a.md", "Work/new.md"]);
    }
}

#[test]
fn e13_case_clash_only_on_case_insensitive_storage() {
    let env = env(13);
    let linux = Device::new(&env, Backend::Memory);
    linux.write_outside("Foo.md", b"upper\n");
    linux.write_outside("foo.md", b"lower\n");
    linux.run(linux.vault.rescan()).unwrap();
    linux.settle();
    // (a) Both imported unchanged; no repair.
    let view = linux.view();
    assert_eq!(view.len(), 2);
    let f1 = linux.id("Foo.md");
    let f2 = linux.id("foo.md");
    assert_eq!(rec(&linux, f1).name.rev, rec(&linux, f2).name.rev);
    let mac = Device::with(
        &env,
        Backend::Memory,
        crate::storage::MemoryOptions {
            case_sensitive: false,
            normalization_sensitive: false,
            ..Default::default()
        },
        VaultOptions::default(),
    );
    linux.run(linux.vault.attach_as_creator()).unwrap();
    mac.run(mac.vault.attach_as_creator()).unwrap();
    exchange(&linux, &mac);
    exchange(&linux, &mac);
    // (b) The keeper is the smaller id; the other takes the first name free by key.
    let (keeper, loser) = if f1 < f2 { (f1, f2) } else { (f2, f1) };
    let loser_name = if loser == f1 { "Foo 1.md" } else { "foo 1.md" };
    let r = rec(&mac, loser);
    assert_eq!(r.name.value, loser_name);
    assert_eq!((r.name.rev, r.name.base), (2, 1));
    assert_converged(&linux, &mac);
    for d in [&linux, &mac] {
        assert_eq!(d.view()[&loser], loser_name);
        assert_eq!(
            d.text(keeper),
            if keeper == f1 { "upper\n" } else { "lower\n" }
        );
        assert_eq!(names(d).len(), 2);
        assert!(names(d).contains(&loser_name.to_owned()));
    }
}

#[test]
fn e17_old_id_reads_the_keeper() {
    let (a, b, da, db) = daily_twins(Backend::Memory);
    exchange(&a, &b);
    exchange(&a, &b);
    for d in [&a, &b] {
        assert_eq!(d.text(db), MERGED);
        let entry = d.run(d.vault.entry(db)).unwrap();
        assert_eq!(entry.id, da);
        assert_eq!(entry.path.as_str(), "Daily/2026-12-02.md");
    }
}

// P1-02p: a `name` or `parent` that a write replaced, read before that write arrives.

/// Sends `to` the vault update `from` makes against its own state vector: no structs, and
/// `from`'s whole delete set. The registers its writes replaced read as absent on `to`.
fn delete_set_alone(from: &Device, to: &Device) -> crate::error::Result<()> {
    let since = from.run(from.vault.replica_state())?;
    let mut items = from.run(from.vault.export_since(since))?;
    items.retain(|i| matches!(i, SyncItem::Vault(_)));
    let res = to.run(to.vault.apply_remote(items));
    to.settle();
    res
}

/// The registers `d` remembers; private state keeps the same.
fn remembered(d: &Device) -> BTreeSet<(Entry, Field)> {
    let (memory, stored) = d.remembered();
    assert_eq!(memory, stored, "private state keeps what memory remembers");
    memory.into_keys().collect()
}

/// P1-02p's Done when. A renames folder `x` to `y`; B gets A's delete set alone, so the
/// folder's `name` reads as absent there. Before P1-02p the folder, and with it both files
/// under it, were left out of B's snapshot while the files stayed (checked). Now they keep
/// their paths, a create of `x/n.md` is refused and a `write_file` of it goes to the note,
/// and the same after a restart. When the rename arrives, the folder moves with both files
/// and nothing is remembered.
#[test]
fn absent_folder_name_keeps_its_files() {
    let env = env(240);
    let (a, mut b) = pair(&env, Backend::Memory);
    let n = a.create("x/n.md", "n\n");
    let png = a
        .run(
            a.vault
                .write_file(Device::path("x/p.png"), vec![1, 2, 3], false, None),
        )
        .unwrap()
        .id;
    exchange(&a, &b);
    let (folder, _) = folder_rec(&b, "x");
    // B shows the attachment with no file: no fetch gets its bytes in these tests.
    assert_eq!(names(&b), vec!["x/n.md"]);
    rename_folder(&a, "x", "y");
    delete_set_alone(&a, &b).unwrap();
    let want = BTreeMap::from([(n, "x/n.md".to_owned()), (png, "x/p.png".to_owned())]);
    for restarted in [false, true] {
        if restarted {
            b.restart();
        }
        assert_eq!(b.view(), want, "restarted {restarted}");
        assert_eq!(b.folders(), BTreeSet::from(["x".to_owned()]));
        assert_eq!(names(&b), vec!["x/n.md"]);
        assert_eq!(
            remembered(&b),
            BTreeSet::from([(Entry::Folder(folder), Field::Name)])
        );
        let err = b
            .run(b.vault.create_note(Device::path("x/n.md"), "new\n".into()))
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        let written = b
            .run(
                b.vault
                    .write_file(Device::path("x/n.md"), b"n\nB\n".to_vec(), true, None),
            )
            .unwrap();
        assert_eq!(written.id, n);
        assert_eq!(b.file("x/n.md").as_deref(), Some("n\nB\n"));
    }
    send(&a, &b, false);
    let want = BTreeMap::from([(n, "y/n.md".to_owned()), (png, "y/p.png".to_owned())]);
    assert_eq!(b.view(), want);
    assert!(remembered(&b).is_empty());
    exchange(&a, &b);
    assert_converged(&a, &b);
    assert_eq!(a.file("y/n.md").as_deref(), Some("n\nB\n"));
    assert_eq!(names(&b), vec!["y/n.md"]);
}

/// P1-02p: the other registers, each read as absent on B from A's delete set alone: a
/// note's `name` (a rename), a note's `parent` (a move into a folder), and a folder's
/// `parent` (a move into another). The entry keeps its path, also after a restart, until
/// the write arrives.
#[test]
fn absent_name_or_parent_keeps_an_entry_at_its_path() {
    for write in 0..3 {
        let env = env(241 + write);
        let (a, mut b) = pair(&env, Backend::Memory);
        let n = a.create("n.md", "n\n");
        a.create("f/o.md", "o\n");
        a.create("g/q.md", "q\n");
        exchange(&a, &b);
        let key = match write {
            0 => {
                rename(&a, n, "m.md");
                (Entry::File(n), Field::Name)
            }
            1 => {
                rename(&a, n, "f/n.md");
                (Entry::File(n), Field::Parent)
            }
            _ => {
                let (g, _) = folder_rec(&a, "g");
                rename_folder(&a, "g", "f/g");
                (Entry::Folder(g), Field::Parent)
            }
        };
        let (view, tree) = (b.view(), b.tree());
        delete_set_alone(&a, &b).unwrap();
        for restarted in [false, true] {
            if restarted {
                b.restart();
            }
            assert_eq!(b.view(), view, "write {write}, restarted {restarted}");
            assert_eq!(b.tree(), tree, "write {write}, restarted {restarted}");
            assert_eq!(remembered(&b), BTreeSet::from([key]), "write {write}");
        }
        exchange(&a, &b);
        assert_eq!(b.view(), a.view(), "write {write}");
        assert!(remembered(&b).is_empty(), "write {write}");
        assert_converged(&a, &b);
    }
}

/// P1-02p: a remembered register reads as touched, so its entry is not merged with a twin.
/// A creates `a.md`, sends it to B and renames it `b.md`; B gets the delete set alone. C,
/// which never saw A's note, creates `a.md` from the same text and sends it to B. On B the
/// two clash at `a.md` and one is renamed; neither is merged into the other. With the
/// remembered `base` left at 0, B decided a merge (checked: the debug assertion that a mark
/// is written only for untouched entries fails). Once everything is exchanged: no mark,
/// each note's own text in it alone, nothing remembered, and the devices agree.
#[test]
fn a_remembered_note_is_not_merged_with_its_twin() {
    let env = env(244);
    let (a, b) = pair(&env, Backend::Memory);
    let c = Device::new(&env, Backend::Memory);
    c.run(c.vault.attach_as_creator()).unwrap();
    let an = a.create("a.md", "T\n");
    a.append(an, "A1\n");
    a.settle();
    exchange(&a, &b);
    rename(&a, an, "b.md");
    delete_set_alone(&a, &b).unwrap();
    let cn = c.create("a.md", "T\n");
    c.append(cn, "C1\n");
    c.settle();
    send(&c, &b, false);
    let check = |d: &Device| {
        let (snap, view) = d.snapshot();
        assert!(snap.files.values().all(|r| r.marks.is_empty()), "no mark");
        assert!(view.files.contains_key(&an) && view.files.contains_key(&cn));
        assert_ne!(view.files[&an], view.files[&cn]);
        let (ta, tc) = (d.text(an), d.text(cn));
        assert!(ta.contains("A1") && !ta.contains("C1"), "{ta:?}");
        assert!(tc.contains("C1") && !tc.contains("A1"), "{tc:?}");
    };
    check(&b);
    for _ in 0..2 {
        exchange(&a, &b);
        exchange(&b, &c);
        exchange(&a, &c);
    }
    for d in [&a, &b, &c] {
        check(d);
        assert!(remembered(d).is_empty());
    }
    assert_converged(&a, &b);
    assert_converged(&b, &c);
}

/// The advisor's B2 on P1-02p: a failed state write with no restart, both ways. The commit
/// of the delete set fails: the vault document and the remembered registers are loaded
/// again from state, with the key present and nothing remembered; applying it again
/// remembers the register. Then the commit of the write that replaced it fails: the read
/// had emptied the registers in memory, and the reload brings them back from state with
/// the document, so the note still shows at its old path.
#[test]
fn a_failed_commit_reloads_the_remembered_registers() {
    let env = env(245);
    let (a, b) = pair(&env, Backend::Memory);
    let n = a.create("a.md", "a\n");
    exchange(&a, &b);
    rename(&a, n, "b.md");
    let name = |d: &Device| {
        let r = rec(d, n);
        (r.name.value, r.name.base)
    };
    b.state.fail_writes(1);
    assert!(delete_set_alone(&a, &b).is_err());
    assert_eq!(
        name(&b),
        ("a.md".to_owned(), 0),
        "the key holds its value again"
    );
    assert!(remembered(&b).is_empty());
    delete_set_alone(&a, &b).unwrap();
    assert_eq!(name(&b), ("a.md".to_owned(), 1), "remembered");
    let key = BTreeSet::from([(Entry::File(n), Field::Name)]);
    assert_eq!(remembered(&b), key);

    b.state.fail_writes(1);
    assert!(try_send(&a, &b, false).is_err());
    assert_eq!(name(&b), ("a.md".to_owned(), 1), "remembered again");
    assert_eq!(remembered(&b), key);
    b.run(b.vault.rescan()).unwrap();
    b.settle();
    assert_eq!(b.view(), BTreeMap::from([(n, "a.md".to_owned())]));
    assert_eq!(names(&b), vec!["a.md"]);
    send(&a, &b, false);
    assert_eq!(b.view(), BTreeMap::from([(n, "b.md".to_owned())]));
    assert!(remembered(&b).is_empty());
}

/// The advisor's N2 on P1-02p: two vault items in one `apply_remote` call, the delete set
/// alone and then the write that replaced the register. Each commit carries the registers
/// it changed and the last one wins: nothing is remembered, in memory or in state.
#[test]
fn two_vault_items_in_one_call_leave_nothing_remembered() {
    let env = env(246);
    let (a, b) = pair(&env, Backend::Memory);
    let n = a.create("a.md", "a\n");
    exchange(&a, &b);
    rename(&a, n, "b.md");
    let vault = |items: Vec<SyncItem>| -> Vec<SyncItem> {
        items
            .into_iter()
            .filter(|i| matches!(i, SyncItem::Vault(_)))
            .collect()
    };
    let own = a.run(a.vault.replica_state()).unwrap();
    let mut items = vault(a.run(a.vault.export_since(own)).unwrap());
    let since = b.run(b.vault.replica_state()).unwrap();
    items.extend(vault(a.run(a.vault.export_since(since)).unwrap()));
    assert_eq!(items.len(), 2);
    b.run(b.vault.apply_remote(items)).unwrap();
    b.settle();
    assert_eq!(b.view(), BTreeMap::from([(n, "b.md".to_owned())]));
    assert_eq!(b.remembered(), (Remembered::new(), Remembered::new()));
}

/// The advisor's N3 on P1-02p: an update of a client that arrives before the one before
/// it. yrs 0.28 integrates a struct sent out of order at once, with a skip for the hole,
/// when the items it depends on are here: after a vault write X that the rename does not
/// touch (A creates `p.md`), the rename arrives whole and nothing is remembered, and `p.md`
/// arrives with the next send, so the hole is still asked for. It holds a
/// struct as pending only when an item it depends on is missing: with X an earlier rename
/// of the same note (`a.md` to `c.md`), the second rename's struct waits for X's item, and
/// the delete set deletes `a.md` at once. The note keeps `a.md` on B, also after a restart
/// (the update is stored as received, pending struct and all), and moves to `b.md` when X
/// arrives, with nothing remembered.
#[test]
fn a_pending_rename_keeps_a_note_at_its_path() {
    for related in [false, true] {
        let env = env(247);
        let (a, mut b) = pair(&env, Backend::Memory);
        let n = a.create("a.md", "a\n");
        exchange(&a, &b);
        let p = if related {
            rename(&a, n, "c.md");
            None
        } else {
            Some(a.create("p.md", "p\n"))
        };
        let after_x = a.run(a.vault.replica_state()).unwrap();
        rename(&a, n, "b.md");
        let mut items = a.run(a.vault.export_since(after_x)).unwrap();
        items.retain(|i| matches!(i, SyncItem::Vault(_)));
        b.run(b.vault.apply_remote(items)).unwrap();
        b.settle();
        if let Some(p) = p {
            assert_eq!(b.view(), BTreeMap::from([(n, "b.md".to_owned())]));
            assert!(remembered(&b).is_empty());
            // The hole behind the skip is still asked for: `p.md` arrives with the next
            // send, and the devices agree.
            send(&a, &b, false);
            let both = BTreeMap::from([(n, "b.md".to_owned()), (p, "p.md".to_owned())]);
            assert_eq!(b.view(), both);
            assert_eq!(a.view(), both);
            assert_eq!(names(&b), vec!["b.md", "p.md"]);
            assert!(remembered(&b).is_empty());
            continue;
        }
        for restarted in [false, true] {
            if restarted {
                b.restart();
            }
            assert_eq!(b.view(), BTreeMap::from([(n, "a.md".to_owned())]));
            assert_eq!(names(&b), vec!["a.md"]);
            assert_eq!(
                remembered(&b),
                BTreeSet::from([(Entry::File(n), Field::Name)])
            );
        }
        send(&a, &b, false);
        assert_eq!(b.view(), BTreeMap::from([(n, "b.md".to_owned())]));
        assert_eq!(names(&b), vec!["b.md"]);
        assert!(remembered(&b).is_empty());
    }
}

/// P1-02p: a crash sweep over B's apply of the delete set alone. After each crash point and
/// a restart, B holds the old document with nothing remembered (and applies it again) or
/// the new one with the register remembered, never the new one without it: the note keeps
/// its path either way.
#[test]
fn remembered_registers_survive_a_crash() {
    super::extra::crash_sweep_by(
        || {
            let env = env(248);
            let (a, b) = pair(&env, Backend::Memory);
            let n = a.create("a.md", "a\n");
            exchange(&a, &b);
            rename(&a, n, "b.md");
            (a, b)
        },
        |s| &mut s.1,
        |s| {
            let _ = delete_set_alone(&s.0, &s.1);
        },
        |_| {},
        &[],
        |d| (super::extra::outcome(d), remembered(d)),
    );
}

/// The advisor's F1 on P1-02p: a stored row of remembered registers with an entry that
/// does not decode. Open leaves that entry out, warns once, and writes the row again
/// without it, so the next open does not warn. On B the row also holds a register that
/// decodes, which stays; on A the row is not a map at all, and is removed.
#[test]
fn undecodable_remembered_registers_are_rewritten_at_open() {
    fn put_row(d: &Device, bytes: Vec<u8>) {
        d.run(d.state.write(move |tx| -> crate::error::Result<()> {
            tx.execute(
                "INSERT OR REPLACE INTO dm_meta (key, value) VALUES ('remembered', ?1)",
                [bytes],
            )?;
            Ok(())
        }))
        .unwrap();
    }
    fn warned(d: &Device) -> bool {
        d.run(async { d.vault.inner().model.lock().await.track.remembered_warned })
    }
    let env = env(249);
    let (mut a, mut b) = pair(&env, Backend::Memory);
    let n = a.create("a.md", "a\n");
    exchange(&a, &b);
    rename(&a, n, "b.md");
    delete_set_alone(&a, &b).unwrap();
    let kept = BTreeSet::from([(Entry::File(n), Field::Name)]);
    assert_eq!(remembered(&b), kept);
    let (memory, _) = b.remembered();
    let mut entries: std::collections::HashMap<String, yrs::Any> = memory
        .into_values()
        .map(|any| (format!("file:{n}:name"), any))
        .collect();
    entries.insert("file:junk:name".to_owned(), yrs::Any::Null);
    let mut bytes = Vec::new();
    yrs::Any::Map(std::sync::Arc::new(entries)).encode(&mut bytes);
    put_row(&b, bytes);
    put_row(&a, vec![0xFF]);
    for (d, kept) in [(&mut b, kept), (&mut a, BTreeSet::new())] {
        d.restart();
        assert!(warned(d));
        assert_eq!(remembered(d), kept);
        d.restart();
        assert!(!warned(d));
        assert_eq!(remembered(d), kept);
    }
    assert_eq!(b.view(), BTreeMap::from([(n, "a.md".to_owned())]));
    let row = a.run(a.state.read(crate::vault::persist::load_remembered));
    assert_eq!(row.unwrap(), Vec::<u8>::new());
}
