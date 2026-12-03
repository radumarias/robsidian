//! The path map: E1 to E13 and E17.

use super::*;
use crate::api::{Event, Origin};
use crate::model::genesis::genesis_id;
use crate::model::vaultdoc::{FileState, Mark, Parent};
use crate::vault::testkit::{assert_converged, exchange};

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
