//! P1-02l: every delete kept. Known limit 21's three cases on three devices, for
//! attachments, and the same two for notes (change 8 of the note's P1-02l section).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use super::attachments::{COPY, H0, H1, H2, blob, delete, plot_on, send_as_if, set, write};
use super::join::paths;
use super::*;
use crate::api::{DeleteMode, FileId};
use crate::model::Hash;
use crate::model::vaultdoc::{DelKey, Delete};
use crate::vault::replica::SyncItem;
use crate::vault::testkit::{exchange, send, try_send};

/// The client id of `d`'s vault document: the key of the deletes it writes. Of two writes
/// of one register made at once, the larger client id's is kept, so this says which of two
/// devices the old `state` register let win.
fn client(d: &Device) -> u64 {
    d.run(async {
        d.vault
            .inner()
            .model
            .lock()
            .await
            .vault
            .doc
            .client_id()
            .get()
    })
}

fn deletes(d: &Device, id: FileId) -> BTreeMap<DelKey, Delete> {
    d.snapshot().0.files[&id].deletes.clone()
}

/// The vault-document updates `d`'s own transactions write while `f` runs, each as its
/// commit sends it.
fn own_commits(d: &Device, f: impl FnOnce()) -> Vec<SyncItem> {
    let doc = d.run(async { d.vault.inner().model.lock().await.vault.doc.clone() });
    let got = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&got);
    doc.observe_update_v1("own commits", move |_, e: &yrs::UpdateEvent| {
        sink.lock().unwrap().push(e.update.clone());
    })
    .unwrap();
    f();
    doc.unobserve_update_v1("own commits").unwrap();
    let updates = core::mem::take(&mut *got.lock().unwrap());
    updates.into_iter().map(SyncItem::Vault).collect()
}

/// Every pair exchanges, twice, in `order` or the reverse.
fn exchange_all(all: &[Device], reverse: bool) {
    let mut pairs = vec![(0, 1), (0, 2), (1, 2)];
    if reverse {
        pairs.reverse();
    }
    for _ in 0..2 {
        for (x, y) in &pairs {
            exchange(&all[*x], &all[*y]);
        }
    }
}

/// The row's "Done when", first half (Known limit 21, first case). A writes `H1`; B, which
/// has only `H0`, deletes `plot.png` (to the trash or for good); C gets `H1` and deletes it
/// for good. Delivered in both orders, with seeds that put B's and C's client ids both ways
/// round (which of the two the old register kept): hidden on all three, deleted for good;
/// B's delete settled and taken away, C's stands. Before P1-02l, when B's delete won the
/// register the entry came back with its bytes in no file.
#[test]
fn kl21_two_deletes_each_winner() {
    for mode in [DeleteMode::Permanent, DeleteMode::Trash] {
        let mut seen = BTreeSet::new();
        for seed in 0x21_00..0x21_20 {
            let reverse = seed % 2 == 1;
            let (all, p) = plot_on(seed, 3, "plot.png");
            let (a, b, c) = (&all[0], &all[1], &all[2]);
            write(a, "plot.png", H1);
            delete(b, p, mode);
            send(a, c, false);
            delete(c, p, DeleteMode::Permanent);
            let c_key = DelKey::Client(client(c));
            let b_won = client(b) > client(c);
            exchange_all(&all, reverse);
            let what = format!("{mode:?}, seed {seed:#x}, B's register {b_won}");
            for d in &all {
                assert_eq!(paths(d), set(&[]), "{what}");
                let dels = deletes(d, p);
                assert_eq!(dels.keys().copied().collect::<Vec<_>>(), [c_key], "{what}");
                assert_eq!(dels[&c_key].gone, Hash::of(H1).0.to_vec(), "{what}");
                let (_, view) = d.snapshot();
                assert_eq!(view.dead.get(&p), Some(&DeleteMode::Permanent), "{what}");
                assert!(view.revived.is_empty(), "{what}");
            }
            seen.insert((b_won, reverse));
        }
        assert_eq!(
            seen.len(),
            4,
            "{mode:?}: both winners, both orders: {seen:?}"
        );
    }
}

/// The row's "Done when", second half (Known limit 21, second case). A writes `H1`; B
/// deletes `H0`; C gets both, its view brings the entry back and its repair takes B's
/// delete away (the resurrection, written). A gets B's delete (not C's write), sees the
/// entry back, and deletes it: its delete names `H1`. With both client-id orders (which of
/// C's `live` and A's delete the old register kept): hidden on all three, A's delete stands.
#[test]
fn kl21_a_delete_racing_a_written_resurrection() {
    let mut seen = BTreeSet::new();
    for seed in 0x21_40..0x21_60 {
        let (all, p) = plot_on(seed, 3, "plot.png");
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        write(a, "plot.png", H1);
        delete(b, p, DeleteMode::Permanent);
        send(a, c, false);
        send(b, c, false);
        let what = format!("seed {seed:#x}");
        assert_eq!(paths(c), set(&["plot.png"]), "{what}");
        assert!(deletes(c, p).is_empty(), "{what}: C wrote the resurrection");
        try_send(b, a, false).unwrap();
        assert!(a.snapshot().1.revived.contains(&p), "{what}");
        delete(a, p, DeleteMode::Permanent);
        let a_key = DelKey::Client(client(a));
        let c_won = client(c) > client(a);
        exchange_all(&all, seed % 2 == 1);
        for d in &all {
            assert_eq!(paths(d), set(&[]), "{what}");
            let dels = deletes(d, p);
            assert_eq!(dels.keys().copied().collect::<Vec<_>>(), [a_key], "{what}");
        }
        seen.insert(c_won);
    }
    assert_eq!(seen.len(), 2, "both winners");
}

/// Known limit 21, third case. A writes `H1`, which reaches C; B, which has only `H0`,
/// deletes it; C, which has not seen the delete, writes `H0` again: a version of its own,
/// `(H0, [H1, H0])`, which B's delete (`(H0, [])`) does not name. With C's resurrection
/// written before its change back, and after it: live with `H0` on all three, no delete
/// left. Before P1-02l, the entry ended deleted when the change back arrived first.
#[test]
fn kl21_a_change_back_racing_a_delete() {
    for resurrected_first in [false, true] {
        for seed in 0x21_80..0x21_84 {
            let (all, p) = plot_on(seed, 3, "plot.png");
            let (a, b, c) = (&all[0], &all[1], &all[2]);
            write(a, "plot.png", H1);
            send(a, c, false);
            delete(b, p, DeleteMode::Permanent);
            if resurrected_first {
                send(b, c, false);
                assert!(deletes(c, p).is_empty());
            }
            write(c, "plot.png", H0);
            exchange_all(&all, seed % 2 == 1);
            let what = format!("resurrected first {resurrected_first}, seed {seed:#x}");
            for d in &all {
                assert_eq!(paths(d), set(&["plot.png"]), "{what}");
                assert!(deletes(d, p).is_empty(), "{what}");
                assert_eq!(blob(d, p).0, Hash::of(H0), "{what}");
            }
            assert_eq!(c.bytes("plot.png").as_deref(), Some(H0), "{what}");
        }
    }
}

/// The advisor's B1, the third case the other way round: A writes `H1` (v1), which reaches
/// C, then `H0` again (v2), which reaches B only; B deletes v2 for good, having seen every
/// change. C gets B's delete before v2: it shows the entry (the delete does not apply to
/// v1) and takes nothing away (v1 does not descend from v2). When v2 arrives the delete
/// applies: hidden on all three. With P1-02h's "`gone` in `seen`", C took the delete away.
#[test]
fn kl21_a_delete_of_a_change_back_arriving_first_stands() {
    for seed in 0x21_90..0x21_94 {
        let (all, p) = plot_on(seed, 3, "plot.png");
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        write(a, "plot.png", H1);
        send(a, c, false);
        write(a, "plot.png", H0);
        send(a, b, false);
        // B's commit alone, as a relay of each device's own commits delivers it: a state
        // diff would carry A's delete set too, which takes v1 away on C.
        let commits = own_commits(b, || delete(b, p, DeleteMode::Permanent));
        c.run(c.vault.apply_remote(commits)).unwrap();
        c.settle();
        let what = format!("seed {seed:#x}");
        assert_eq!(blob(c, p).0, Hash::of(H1), "{what}");
        assert_eq!(paths(c), set(&["plot.png"]), "{what}");
        assert_eq!(deletes(c, p).len(), 1, "{what}: not taken away");
        exchange_all(&all, seed % 2 == 1);
        for d in &all {
            assert_eq!(paths(d), set(&[]), "{what}");
            assert_eq!(deletes(d, p).len(), 1, "{what}");
        }
    }
}

/// Change 4: a delete takes away only the deletes it covers. C holds its own `H2` and B's
/// delete of A's `H1`, which has not arrived (E34d); C's user deletes `H2`. B's delete stays.
/// When `H1` wins the register B's delete applies, when `H2` wins C's does: hidden on all
/// three either way.
#[test]
fn a_delete_over_one_waiting_for_its_change_keeps_it() {
    let mut seen = [false, false];
    for seed in 0x21_a0..0x21_c0 {
        let (all, p) = plot_on(seed, 3, "plot.png");
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        write(a, "plot.png", H1);
        write(c, "plot.png", H2);
        send(a, b, false);
        delete(b, p, DeleteMode::Permanent);
        send_as_if(b, a, c);
        c.settle();
        let what = format!("seed {seed:#x}");
        assert_eq!(paths(c), set(&["plot.png"]), "{what}");
        delete(c, p, DeleteMode::Permanent);
        assert_eq!(deletes(c, p).len(), 2, "{what}: B's delete kept");
        exchange_all(&all, seed % 2 == 1);
        let a_won = blob(c, p).0 == Hash::of(H1);
        seen[usize::from(a_won)] = true;
        // C's own `H2` went with its delete. A's `H1` went with B's delete, which named it,
        // when that reached A first; else, when `H2` wins, it lost to a write that had not
        // seen it and is A's copy (E34b).
        for d in &all {
            assert!(!d.view().contains_key(&p), "{what}");
            assert!(paths(d).is_subset(&set(&[COPY])), "{what}");
        }
        if paths(a).contains(COPY) {
            assert_eq!(a.bytes(COPY).as_deref(), Some(H1), "{what}");
        }
        if seen == [true, true] {
            break;
        }
    }
    assert_eq!(seen, [true, true], "both winners");
}

/// Change 7: a trash and a delete for good made at once give a delete for good on both
/// devices.
#[test]
fn a_trash_and_a_delete_for_good_at_once() {
    for seed in 0x21_d0..0x21_d4 {
        let (all, p) = plot_on(seed, 2, "plot.png");
        delete(&all[0], p, DeleteMode::Trash);
        delete(&all[1], p, DeleteMode::Permanent);
        exchange(&all[0], &all[1]);
        for d in &all {
            assert_eq!(paths(d), set(&[]));
            assert_eq!(deletes(d, p).len(), 2);
            assert_eq!(
                d.snapshot().1.dead.get(&p),
                Some(&DeleteMode::Permanent),
                "seed {seed:#x}"
            );
        }
    }
}

/// Change 6: a restore takes away the deletes it saw, not one made at once. B trashes
/// `plot.png`; A gets that and restores it while C, which saw neither, trashes it too: C's
/// delete stands.
#[test]
fn a_restore_racing_a_delete() {
    for seed in 0x21_e0..0x21_e4 {
        let (all, p) = plot_on(seed, 3, "plot.png");
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        delete(b, p, DeleteMode::Trash);
        send(b, a, false);
        a.run(a.vault.restore(p)).unwrap();
        assert_eq!(paths(a), set(&["plot.png"]));
        delete(c, p, DeleteMode::Trash);
        let c_key = DelKey::Client(client(c));
        exchange_all(&all, seed % 2 == 1);
        for d in &all {
            assert_eq!(paths(d), set(&[]), "seed {seed:#x}");
            assert_eq!(
                deletes(d, p).keys().copied().collect::<Vec<_>>(),
                [c_key],
                "seed {seed:#x}"
            );
        }
    }
}

/// Three attached devices that hold `n.md` with `text` under one id.
fn note_on(seed: u64, text: &str) -> (Vec<Device>, FileId) {
    let env = super::join::env_at(seed);
    let all: Vec<Device> = (0..3).map(|_| Device::new(&env, Backend::Memory)).collect();
    let id = all[0].create("n.md", text);
    all[0].run(all[0].vault.attach_as_creator()).unwrap();
    for d in &all[1..] {
        d.join(&all[0]);
    }
    exchange_all(&all, false);
    for d in &all {
        assert_eq!(d.id("n.md"), id);
    }
    (all, id)
}

/// Change 8, the first case for a note: A edits `n.md`; B deletes it before the edit
/// reaches it; C gets the edit and deletes it. Both client-id orders: hidden on all three,
/// B's delete answered and taken away, C's stands. Before P1-02l, when B's delete won the
/// register, a device holding the edit brought the note back.
#[test]
fn two_note_deletes_one_before_an_edit() {
    let mut seen = BTreeSet::new();
    for seed in 0x21_f0..0x22_10 {
        let (all, n) = note_on(seed, "a\n");
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        a.append(n, "b\n");
        a.settle();
        delete(b, n, DeleteMode::Permanent);
        send(a, c, false);
        delete(c, n, DeleteMode::Permanent);
        let c_key = DelKey::Client(client(c));
        seen.insert(client(b) > client(c));
        exchange_all(&all, seed % 2 == 1);
        let what = format!("seed {seed:#x}");
        for d in &all {
            assert!(!d.view().contains_key(&n), "{what}");
            assert_eq!(
                deletes(d, n).keys().copied().collect::<Vec<_>>(),
                [c_key],
                "{what}"
            );
        }
        if seen.len() == 2 {
            break;
        }
    }
    assert_eq!(seen.len(), 2, "both winners");
}

/// Change 8, the second case for a note: A edits `n.md`; B deletes it; C gets both and
/// writes the resurrection; A gets B's delete, sees the note back, and deletes it. Hidden
/// on all three, A's delete stands.
#[test]
fn a_note_delete_racing_its_resurrection() {
    let mut seen = BTreeSet::new();
    for seed in 0x22_20..0x22_40 {
        let (all, n) = note_on(seed, "a\n");
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        a.append(n, "b\n");
        a.settle();
        delete(b, n, DeleteMode::Permanent);
        send(a, c, false);
        send(b, c, false);
        let what = format!("seed {seed:#x}");
        assert!(c.view().contains_key(&n), "{what}");
        assert!(deletes(c, n).is_empty(), "{what}: C wrote the resurrection");
        try_send(b, a, false).unwrap();
        assert!(a.view().contains_key(&n), "{what}");
        delete(a, n, DeleteMode::Permanent);
        let a_key = DelKey::Client(client(a));
        seen.insert(client(c) > client(a));
        exchange_all(&all, seed % 2 == 1);
        for d in &all {
            assert!(!d.view().contains_key(&n), "{what}");
            assert_eq!(
                deletes(d, n).keys().copied().collect::<Vec<_>>(),
                [a_key],
                "{what}"
            );
        }
        if seen.len() == 2 {
            break;
        }
    }
    assert_eq!(seen.len(), 2, "both winners");
}
