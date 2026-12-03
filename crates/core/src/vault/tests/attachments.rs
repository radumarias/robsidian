//! Attachments (P1-02d): E34's conflict copy, made only by the device whose change lost,
//! E35's merge, and a twin member whose bytes changed before its device saw the merge.
//! P1-02h: an attachment changed and deleted at once, the change wins (E34a to E34d).
//! P1-02m: a note whose file is not UTF-8 any more, deleted for good elsewhere (E22a).

use std::collections::BTreeSet;

use super::join::{env_at, paths, warnings};
use super::*;
use crate::api::{DeleteMode, ErrorCode, Event, FileId};
use crate::model::Hash;
use crate::model::vaultdoc::FileState;
use crate::vault::testkit::{assert_converged, exchange, send, try_send};

pub(super) const H0: &[u8] = b"\x89plot 0";
pub(super) const H1: &[u8] = b"\x89plot 1";
pub(super) const H2: &[u8] = b"\x89plot 2";
const H3: &[u8] = b"\x89plot 3";

pub(super) const COPY: &str = "plot (conflict 2026-12-02).png";

pub(super) fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// Exchanges until both are at rest and returns each one's events meanwhile.
fn exchanged(a: &Device, b: &Device) -> (Vec<Event>, Vec<Event>) {
    let mut eb = Vec::new();
    let ea = a.events(|a| {
        eb = b.events(|b| {
            for _ in 0..3 {
                exchange(a, b);
            }
        });
    });
    assert_converged(a, b);
    (ea, eb)
}

/// Two attached devices that hold `plot.png` with the bytes `H0` under one id (the
/// attachment matched by hash when B joined).
fn plot(seed: u64) -> (Device, Device, FileId) {
    let (mut all, p) = plot_on(seed, 2, "plot.png");
    let b = all.pop().unwrap();
    (all.pop().unwrap(), b, p)
}

/// `n` attached devices that hold `path` with the bytes `H0` under one id.
pub(super) fn plot_on(seed: u64, n: usize, path: &str) -> (Vec<Device>, FileId) {
    let env = env_at(seed);
    let all: Vec<Device> = (0..n).map(|_| Device::new(&env, Backend::Memory)).collect();
    for d in &all {
        d.import(path, H0);
    }
    all[0].run(all[0].vault.attach_as_creator()).unwrap();
    for d in &all[1..] {
        d.join(&all[0]);
    }
    let p = all[0].id(path);
    for d in &all {
        assert_eq!(d.id(path), p);
    }
    (all, p)
}

/// `write_file` over `path` in the app.
pub(super) fn write(d: &Device, path: &str, bytes: &[u8]) {
    d.run(
        d.vault
            .write_file(Device::path(path), bytes.to_vec(), true, None),
    )
    .unwrap();
}

pub(super) fn delete(d: &Device, id: FileId, mode: DeleteMode) {
    d.run(d.vault.delete(id, mode)).unwrap();
}

fn state(d: &Device, id: FileId) -> FileState {
    d.snapshot().0.files[&id].state()
}

pub(super) fn blob(d: &Device, id: FileId) -> (Hash, Vec<Hash>) {
    let b = d.snapshot().0.files[&id].blob.clone().unwrap();
    (b.hash, b.seen)
}

fn gone(bytes: &[u8]) -> Vec<u8> {
    Hash::of(bytes).0.to_vec()
}

/// Applies to `to` what `from` holds that `like` lacks: an update whose sender had seen
/// `like`'s state, so that it leaves out what `like` holds.
pub(super) fn send_as_if(from: &Device, like: &Device, to: &Device) {
    let since = like.run(like.vault.replica_state()).unwrap();
    let items = from.run(from.vault.export_since(since)).unwrap();
    to.run(to.vault.apply_remote(items)).unwrap();
}

/// E34: A and B change `plot.png` at once. The register settles on one; the device whose
/// bytes lost sees that the winner had not seen them and keeps them as
/// `plot (conflict 2026-12-02).png`, with one `conflictCopy` warning. The other device
/// does nothing.
#[test]
fn e34_only_the_device_whose_change_lost_makes_a_copy() {
    let (a, b, p) = plot(0x0D34);
    a.import("plot.png", H1);
    b.import("plot.png", H2);
    let (ea, eb) = exchanged(&a, &b);
    let blob = a.snapshot().0.files[&p].blob.clone().unwrap();
    assert_eq!(blob.seen, [Hash::of(H0)]);
    let (winner, loser, won, lost, ew, el) = if blob.hash == Hash::of(H2) {
        (&b, &a, H2, H1, &eb, &ea)
    } else {
        assert_eq!(blob.hash, Hash::of(H1));
        (&a, &b, H1, H2, &ea, &eb)
    };
    for d in [&a, &b] {
        assert_eq!(paths(d), set(&["plot.png", COPY]));
    }
    assert_eq!(loser.bytes(COPY).as_deref(), Some(lost));
    // The winner's bytes reach the loser with P4-09's fetch.
    assert_eq!(loser.bytes("plot.png"), None);
    assert_eq!(winner.bytes("plot.png").as_deref(), Some(won));
    assert_eq!(winner.bytes(COPY), None);
    let copy = loser.id(COPY);
    let copied = winner.snapshot().0.files[&copy].blob.clone().unwrap();
    assert_eq!(copied.hash, Hash::of(lost));
    assert_eq!(warnings(el, ErrorCode::ConflictCopy), 1, "{el:?}");
    assert_eq!(warnings(ew, ErrorCode::ConflictCopy), 0, "{ew:?}");
}

/// E34's second half: B saw A's `H1` before it saved twice, so `H1` is in the winner's
/// `seen` and A makes no copy.
#[test]
fn e34_a_change_that_saw_the_other_makes_no_copy() {
    let (a, b, p) = plot(0x0D35);
    a.import("plot.png", H1);
    send(&a, &b, true);
    b.import("plot.png", H2);
    b.import("plot.png", H3);
    let (ea, eb) = exchanged(&a, &b);
    let blob = a.snapshot().0.files[&p].blob.clone().unwrap();
    assert_eq!(blob.hash, Hash::of(H3));
    assert_eq!(blob.seen, [Hash::of(H2), Hash::of(H1), Hash::of(H0)]);
    for (d, events) in [(&a, &ea), (&b, &eb)] {
        assert_eq!(paths(d), set(&["plot.png"]));
        assert_eq!(warnings(events, ErrorCode::ConflictCopy), 0, "{events:?}");
    }
    assert_eq!(b.bytes("plot.png").as_deref(), Some(H3));
}

/// P1-02d's row: an attachment twin whose bytes its device changed after the merge,
/// before it saw the merge, is hidden with its member; that device keeps its bytes as a
/// copy, as in E34.
#[test]
fn a_members_changed_bytes_become_a_copy() {
    let env = env_at(0x0D36);
    let (a, b) = pair(&env, Backend::Memory);
    a.import("img.png", H1);
    // B's `img.png` gets the larger `rev`: it is the member.
    b.create("y.md", "y\n");
    b.import("img.png", H1);
    let (keeper, member) = (a.id("img.png"), b.id("img.png"));
    send(&b, &a, false);
    assert!(a.snapshot().0.files[&member].marks.contains_key(&keeper));
    b.import("img.png", H2);
    let (_, eb) = exchanged(&a, &b);
    let copy = "img (conflict 2026-12-02).png";
    for d in [&a, &b] {
        assert_eq!(paths(d), set(&["img.png", "y.md", copy]));
    }
    assert_eq!(b.bytes(copy).as_deref(), Some(H2));
    assert_eq!(a.bytes("img.png").as_deref(), Some(H1));
    assert_eq!(warnings(&eb, ErrorCode::ConflictCopy), 1, "{eb:?}");
}

/// E35: the same bytes added on two devices merge (a mark on the later entry); different
/// bytes clash, and the later entry becomes `img 1.png`.
#[test]
fn e35_the_same_attachment_added_on_two_devices() {
    for same in [true, false] {
        let env = env_at(0x0D37);
        let (a, b) = pair(&env, Backend::Memory);
        a.import("img.png", H1);
        b.create("y.md", "y\n");
        b.import("img.png", if same { H1 } else { H2 });
        let (fa, fb) = (a.id("img.png"), b.id("img.png"));
        exchanged(&a, &b);
        if same {
            assert!(a.snapshot().0.files[&fb].marks.contains_key(&fa));
            for d in [&a, &b] {
                assert_eq!(paths(d), set(&["img.png", "y.md"]));
                assert_eq!(d.bytes("img.png").as_deref(), Some(H1));
            }
        } else {
            for d in [&a, &b] {
                assert_eq!(paths(d), set(&["img.png", "img 1.png", "y.md"]));
                assert_eq!(d.view()[&fb], "img 1.png");
            }
            assert_eq!(b.bytes("img 1.png").as_deref(), Some(H2));
            assert_eq!(a.bytes("img.png").as_deref(), Some(H1));
        }
    }
}

/// E34a, the row's "Done when": B deletes `plot.png` (for good, then to the trash) while A
/// saves `H1`. The change wins: `plot.png` shows on both with `H1`, `state ["live"]` is
/// written back (`H0`, which the delete named, is in `seen`), and A keeps its file. B has
/// none until P4-09 fetches `H1`, or, after a delete to the trash, its own `H0` back from
/// `.trash/`. A device whose view brings the entry back warns `resurrected` once; with both
/// updates delivered before either repair task runs, that is both. Before P1-02h, A found
/// its record unchanged, confirmed the delete and removed `H1`, the only copy.
#[test]
fn e34a_a_permanent_delete_racing_a_change_keeps_the_changed_bytes() {
    for mode in [DeleteMode::Permanent, DeleteMode::Trash] {
        for order in 0..3 {
            let (a, b, p) = plot(0x0D3A);
            write(&a, "plot.png", H1);
            delete(&b, p, mode);
            let mut eb = Vec::new();
            let ea = a.events(|a| {
                eb = b.events(|b| match order {
                    // Both hear of the other before either repair task runs.
                    0 => {
                        try_send(a, b, false).unwrap();
                        try_send(b, a, false).unwrap();
                    }
                    // A first: it writes `live` before B hears of the change.
                    1 => send(b, a, false),
                    _ => send(a, b, false),
                });
            });
            let (ea2, eb2) = exchanged(&a, &b);
            let what = format!("{mode:?}, order {order}");
            for d in [&a, &b] {
                assert_eq!(paths(d), set(&["plot.png"]), "{what}");
                assert_eq!(state(d, p), FileState::Live, "{what}");
                assert_eq!(blob(d, p), (Hash::of(H1), vec![Hash::of(H0)]), "{what}");
            }
            assert_eq!(a.bytes("plot.png").as_deref(), Some(H1), "{what}");
            let kept = (mode == DeleteMode::Trash).then_some(H0);
            assert_eq!(b.bytes("plot.png").as_deref(), kept, "{what}");
            assert_eq!(b.bytes(".trash/plot.png"), None, "{what}");
            let warned = |e: &[Event], e2: &[Event]| {
                warnings(e, ErrorCode::Resurrected) + warnings(e2, ErrorCode::Resurrected)
            };
            let want = match order {
                0 => (1, 1),
                1 => (1, 0),
                _ => (0, 1),
            };
            assert_eq!((warned(&ea, &ea2), warned(&eb, &eb2)), want, "{what}");
            for e in [&ea, &eb, &ea2, &eb2] {
                assert_eq!(warnings(e, ErrorCode::ConflictCopy), 0, "{what}");
            }
        }
    }
}

/// E34a with A's change made outside the app and not scanned when B's delete arrives: A
/// merges it before it would remove the file, which writes the `blob` with `live`, and the
/// entry comes back with `H1`.
#[test]
fn e34a_an_outside_change_not_merged_brings_it_back() {
    let (a, b, p) = plot(0x0D3B);
    a.write_outside("plot.png", H1);
    delete(&b, p, DeleteMode::Permanent);
    exchanged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(paths(d), set(&["plot.png"]));
        assert_eq!(state(d, p), FileState::Live);
        assert_eq!(blob(d, p).0, Hash::of(H1));
    }
    assert_eq!(a.bytes("plot.png").as_deref(), Some(H1));
}

/// E34a's last sentence: B had `H1` before deleting, so `gone` is `H1` and the delete
/// stands. A removes its file, which B's delete saw; nobody warns.
#[test]
fn e34a_a_delete_that_saw_the_change_stands() {
    let (a, b, p) = plot(0x0D3C);
    write(&a, "plot.png", H1);
    send(&a, &b, false);
    delete(&b, p, DeleteMode::Permanent);
    let (ea, eb) = exchanged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(paths(d), set(&[]));
        assert_eq!(state(d, p), FileState::Deleted(gone(H1)));
    }
    assert_eq!(a.bytes("plot.png"), None);
    for e in [&ea, &eb] {
        assert_eq!(warnings(e, ErrorCode::Resurrected), 0, "{e:?}");
    }
}

/// The advisor's B3: B's delete reaches A, whose view brings the entry back; before the
/// repair task writes `live`, A saves `H0` again (an undo). The write carries `state
/// ["live"]` with `blob [H0, .., [H1, H0]]`: without it the hash would be `gone` again,
/// and the entry and A's only file would go.
#[test]
fn e34a_an_undo_before_the_live_write_keeps_the_entry() {
    let (a, b, p) = plot(0x0D3D);
    write(&a, "plot.png", H1);
    delete(&b, p, DeleteMode::Permanent);
    try_send(&b, &a, false).unwrap();
    assert!(a.snapshot().1.revived.contains(&p));
    assert_eq!(state(&a, p), FileState::Deleted(gone(H0)));
    write(&a, "plot.png", H0);
    assert_eq!(state(&a, p), FileState::Live);
    exchanged(&a, &b);
    for d in [&a, &b] {
        assert_eq!(paths(d), set(&["plot.png"]));
        assert_eq!(state(d, p), FileState::Live);
        assert_eq!(blob(d, p), (Hash::of(H0), vec![Hash::of(H1), Hash::of(H0)]));
    }
    assert_eq!(a.bytes("plot.png").as_deref(), Some(H0));
}

/// The advisor's B1: B moves `plot.png` into a folder C made and deletes it; A, which
/// changed it, gets B's move and delete but not C's folder. The entry is brought back
/// and shows nowhere on A until the folder arrives: A keeps its file meanwhile, and once
/// the folder comes, the file moves to `Pics/plot.png`.
#[test]
fn e34a_a_change_whose_folder_has_not_arrived_keeps_its_file() {
    let (all, p) = plot_on(0x0D3E, 3, "plot.png");
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    c.run(c.vault.create_folder(Device::path("Pics"))).unwrap();
    send(c, b, false);
    b.run(
        b.vault
            .rename(p, Device::path("Pics/plot.png"), RenameOptions::default()),
    )
    .unwrap();
    delete(b, p, DeleteMode::Permanent);
    write(a, "plot.png", H1);
    send_as_if(b, c, a);
    let view = a.snapshot().1;
    assert!(!view.files.contains_key(&p));
    assert!(view.revived.contains(&p));
    assert_eq!(a.bytes("plot.png").as_deref(), Some(H1));
    a.settle();
    assert_eq!(a.bytes("plot.png").as_deref(), Some(H1));
    for _ in 0..2 {
        for (x, y) in [(a, b), (b, c), (a, c)] {
            exchange(x, y);
        }
    }
    for d in &all {
        assert_eq!(paths(d), set(&["Pics/plot.png"]));
        assert_eq!(state(d, p), FileState::Live);
    }
    assert_eq!(a.bytes("Pics/plot.png").as_deref(), Some(H1));
}

/// E34d and the advisor's N1: B deletes `plot.png` after it had A's `H1` (`gone` is
/// `H1`); C, which saved `H2` meanwhile, gets the delete before A's change. Its `blob` is
/// `H2`, not `gone`, so C shows the entry, but `H1` is not in its `seen`, so C writes
/// nothing. When A's change arrives and wins the register, the hash is `gone` and the
/// delete stands: C keeps `H2` as a copy (E34b). Had C written `live`, B's delete, which
/// saw `H1`, would be undone everywhere. When C's `H2` wins, the entry stays shown, with
/// nothing written, and A's `H1` becomes A's copy (E34).
#[test]
fn e34d_a_delete_that_arrives_before_the_change_it_saw() {
    let mut seen = [false, false];
    for seed in 0x0D60..0x0D80 {
        let (all, p) = plot_on(seed, 3, "plot.png");
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        write(a, "plot.png", H1);
        write(c, "plot.png", H2);
        send(a, b, false);
        delete(b, p, DeleteMode::Permanent);
        let ec = c.events(|c| send_as_if(b, a, c));
        let what = format!("seed {seed:#x}");
        assert_eq!(paths(c), set(&["plot.png"]), "{what}");
        assert_eq!(state(c, p), FileState::Deleted(gone(H1)), "{what}");
        assert!(c.snapshot().1.revived.contains(&p), "{what}");
        assert_eq!(c.bytes("plot.png").as_deref(), Some(H2), "{what}");
        assert_eq!(warnings(&ec, ErrorCode::Resurrected), 1, "{what}: {ec:?}");
        for _ in 0..2 {
            for (x, y) in [(a, c), (a, b), (b, c)] {
                exchange(x, y);
            }
        }
        let a_won = blob(c, p).0 == Hash::of(H1);
        seen[usize::from(a_won)] = true;
        for d in &all {
            assert_eq!(state(d, p), FileState::Deleted(gone(H1)), "{what}");
            let want: &[&str] = if a_won { &[COPY] } else { &["plot.png", COPY] };
            assert_eq!(paths(d), set(want), "{what}");
        }
        if a_won {
            assert_eq!(c.bytes(COPY).as_deref(), Some(H2), "{what}");
        } else {
            assert_eq!(c.bytes("plot.png").as_deref(), Some(H2), "{what}");
            assert_eq!(a.bytes(COPY).as_deref(), Some(H1), "{what}");
        }
        if seen == [true, true] {
            break;
        }
    }
    assert_eq!(seen, [true, true], "both winners");
}

/// E34b: A writes `H1`; B writes `H2` and deletes `plot.png` (`mode`), each before it
/// hears of the other. Returns the devices, the entry, and whether B's `blob` won.
fn e34b(seed: u64, mode: DeleteMode) -> (Device, Device, FileId, bool, Vec<Event>, Vec<Event>) {
    let (a, b, p) = plot(seed);
    write(&a, "plot.png", H1);
    write(&b, "plot.png", H2);
    delete(&b, p, mode);
    let (ea, eb) = exchanged(&a, &b);
    let b_won = blob(&a, p).0 == Hash::of(H2);
    (a, b, p, b_won, ea, eb)
}

/// A seed for [`e34b`] on which B's `blob` wins (the order of concurrent writes follows
/// the client ids the seed gives).
const B_WINS: u64 = 0x0D50;

/// E34b, both winners, both modes (the advisor's B2 and N3). If B's `blob` wins, `gone`
/// is its hash and the entry stays deleted; A's `H1` lost the register to a write that had
/// not seen it, so A keeps it as `plot (conflict 2026-12-02).png` instead of removing or
/// trashing it. If A's wins, the entry is back with `H1`, shown but not written (`H2` is
/// not in `seen`); after a delete to the trash, B's own `H2` comes back from `.trash/` and,
/// having lost the register, becomes B's copy. Before P1-02h, A's `H1` went either way.
#[test]
fn e34b_a_change_that_lost_to_the_deleted_change_keeps_its_bytes() {
    for mode in [DeleteMode::Permanent, DeleteMode::Trash] {
        let mut seen = [false, false];
        for seed in B_WINS..B_WINS + 32 {
            let (a, b, p, b_won, ea, eb) = e34b(seed, mode);
            seen[usize::from(b_won)] = true;
            let what = format!("{mode:?}, seed {seed:#x}");
            let gone_h2 = gone(H2);
            if b_won {
                for d in [&a, &b] {
                    assert_eq!(paths(d), set(&[COPY]), "{what}");
                    assert!(
                        matches!(state(d, p), FileState::Deleted(g) | FileState::Trashed(g) if g == gone_h2),
                        "{what}"
                    );
                }
                assert_eq!(a.bytes(COPY).as_deref(), Some(H1), "{what}");
                assert_eq!(a.bytes("plot.png"), None, "{what}");
                assert_eq!(warnings(&ea, ErrorCode::ConflictCopy), 1, "{what}");
                assert_eq!(warnings(&eb, ErrorCode::ConflictCopy), 0, "{what}");
                let trashed = (mode == DeleteMode::Trash).then_some(H2);
                assert_eq!(b.bytes(".trash/plot.png").as_deref(), trashed, "{what}");
            } else {
                let want: &[&str] = match mode {
                    DeleteMode::Permanent => &["plot.png"],
                    _ => &["plot.png", COPY],
                };
                for d in [&a, &b] {
                    assert_eq!(paths(d), set(want), "{what}");
                    assert!(
                        matches!(state(d, p), FileState::Deleted(g) | FileState::Trashed(g) if g == gone_h2),
                        "{what}: shown, not written back"
                    );
                }
                assert_eq!(a.bytes("plot.png").as_deref(), Some(H1), "{what}");
                if mode == DeleteMode::Trash {
                    assert_eq!(b.bytes(COPY).as_deref(), Some(H2), "{what}");
                    assert_eq!(warnings(&eb, ErrorCode::ConflictCopy), 1, "{what}");
                }
            }
            if seed == B_WINS {
                assert!(b_won, "{what}: B_WINS no longer makes B's write win");
            }
            if seen == [true, true] {
                break;
            }
        }
        assert_eq!(seen, [true, true], "{mode:?}: both winners");
    }
}

/// The advisor's N3: on a seed where A's `blob` wins E34b with a delete to the trash, B's
/// view brings the entry back and B takes its own `H2` back from `.trash/`. In the same
/// step, E34's check sees that `H2` lost the register, and B keeps it as a copy, not at
/// the entry's path.
#[test]
fn bytes_taken_back_from_the_trash_are_checked_at_once() {
    for seed in B_WINS..B_WINS + 32 {
        let (a, b, p) = plot(seed);
        write(&a, "plot.png", H1);
        write(&b, "plot.png", H2);
        delete(&b, p, DeleteMode::Trash);
        try_send(&a, &b, false).unwrap();
        if blob(&b, p).0 != Hash::of(H1) {
            continue;
        }
        assert_eq!(b.bytes(COPY).as_deref(), Some(H2));
        assert_eq!(b.bytes("plot.png"), None);
        assert_eq!(b.bytes(".trash/plot.png"), None);
        return;
    }
    panic!("no seed made A's write win");
}

/// E34b in a folder B deletes for good with its contents, on a seed where B's write
/// wins: A's copy goes in the folder the entry's `parent` names, and the folder shows
/// again on both (E12).
#[test]
fn a_copy_of_a_deleted_entry_brings_its_folder_back() {
    let mut found = false;
    for seed in B_WINS..B_WINS + 32 {
        let (all, p) = plot_on(seed, 2, "x/plot.png");
        let (a, b) = (&all[0], &all[1]);
        write(a, "x/plot.png", H1);
        write(b, "x/plot.png", H2);
        b.run(
            b.vault
                .delete_folder(Device::path("x"), DeleteMode::Permanent),
        )
        .unwrap();
        exchanged(a, b);
        if blob(a, p).0 != Hash::of(H2) {
            continue;
        }
        let copy = format!("x/{COPY}");
        for d in [a, b] {
            assert_eq!(paths(d), set(&[copy.as_str()]));
            assert_eq!(d.folders(), set(&["x"]));
        }
        assert_eq!(a.bytes(&copy).as_deref(), Some(H1));
        found = true;
        break;
    }
    assert!(found, "no seed made B's write win");
}

/// E34c: E35's merge written by A; A deletes the keeper for good; B changes its member to
/// `H2` before it hears of either. The member's bytes are neither the keeper's hash nor in
/// its `seen`: B keeps them as `img (conflict 2026-12-02).png`, at the root where the
/// keeper's `parent` points, instead of removing them. Before P1-02h the copy needed the
/// keeper's path in the view, and B removed `H2`.
#[test]
fn e34c_a_twin_members_bytes_survive_its_keepers_delete() {
    let env = env_at(0x0D44);
    let (a, b) = pair(&env, Backend::Memory);
    a.import("img.png", H1);
    b.create("y.md", "y\n");
    b.import("img.png", H1);
    let (keeper, member) = (a.id("img.png"), b.id("img.png"));
    send(&b, &a, false);
    assert!(a.snapshot().0.files[&member].marks.contains_key(&keeper));
    delete(&a, keeper, DeleteMode::Permanent);
    b.import("img.png", H2);
    let (_, eb) = exchanged(&a, &b);
    let copy = "img (conflict 2026-12-02).png";
    for d in [&a, &b] {
        assert_eq!(paths(d), set(&["y.md", copy]));
        assert_eq!(state(d, keeper), FileState::Deleted(gone(H1)));
    }
    assert_eq!(b.bytes(copy).as_deref(), Some(H2));
    assert_eq!(b.bytes("img.png"), None);
    assert_eq!(a.bytes("img.png"), None);
    assert_eq!(warnings(&eb, ErrorCode::ConflictCopy), 1, "{eb:?}");
}

/// P1-02n, once Known limit 20: A and B add `img.png` with the same bytes. B, hearing of
/// A's first, merges the two in its view and its file stands for A's entry, the keeper
/// (E5); before B writes the mark, A trashes (or deletes for good) its entry, which it
/// never saw merged. The group dissolves on B and B's entry shows again: it takes its
/// file back, which stays at `img.png` and does not go to `.trash/` with the keeper (nor
/// is removed with it). A's own file goes to its trash, or for good.
#[test]
fn a_twin_takes_its_file_back_from_a_keeper_trashed_before_the_mark() {
    for mode in [DeleteMode::Trash, DeleteMode::Permanent] {
        let env = env_at(0x0D4E);
        let (a, b) = pair(&env, Backend::Memory);
        a.import("img.png", H1);
        b.create("y.md", "y\n");
        b.import("img.png", H1);
        let (keeper, member) = (a.id("img.png"), b.id("img.png"));
        try_send(&a, &b, false).unwrap();
        let (snapshot, view) = b.snapshot();
        assert_eq!(view.merged_into.get(&member), Some(&keeper), "{mode:?}");
        assert!(snapshot.files[&member].marks.is_empty(), "{mode:?}");
        assert_eq!(b.bytes("img.png").as_deref(), Some(H1), "{mode:?}");
        delete(&a, keeper, mode);
        try_send(&a, &b, false).unwrap();
        assert!(b.snapshot().0.files[&member].marks.is_empty(), "{mode:?}");
        let probes = crate::vault::testkit::probes();
        assert!(
            probes
                .get("member takes its file back from a trashed or deleted keeper")
                .is_some_and(|n| *n > 0),
            "{mode:?}"
        );
        exchanged(&a, &b);
        for d in [&a, &b] {
            assert_eq!(paths(d), set(&["img.png", "y.md"]), "{mode:?}");
            assert_eq!(d.view()[&member], "img.png", "{mode:?}");
        }
        assert_eq!(b.bytes("img.png").as_deref(), Some(H1), "{mode:?}");
        assert_eq!(b.bytes(".trash/img.png"), None, "{mode:?}");
        let trashed = (mode == DeleteMode::Trash).then_some(H1);
        assert_eq!(a.bytes(".trash/img.png").as_deref(), trashed, "{mode:?}");
    }
}

/// The advisor's N2: A deletes `plot.png` in the app while its file holds `H1` from
/// outside, not scanned yet. The change is merged first, so `gone` is `H1`: the delete
/// stands and does not bounce back with a `resurrected` warning.
#[test]
fn a_delete_over_an_outside_change_not_scanned_stands() {
    for mode in [DeleteMode::Permanent, DeleteMode::Trash] {
        let (a, b, p) = plot(0x0D41);
        a.write_outside("plot.png", H1);
        let ea = a.events(|a| delete(a, p, mode));
        assert_eq!(warnings(&ea, ErrorCode::Resurrected), 0, "{ea:?}");
        let want = match mode {
            DeleteMode::Permanent => FileState::Deleted(gone(H1)),
            _ => FileState::Trashed(gone(H1)),
        };
        assert_eq!(state(&a, p), want);
        assert_eq!(a.bytes("plot.png"), None);
        let trashed = (mode == DeleteMode::Trash).then_some(H1);
        assert_eq!(a.bytes(".trash/plot.png").as_deref(), trashed);
        exchanged(&a, &b);
        assert_eq!(paths(&b), set(&[]));
    }
}

/// `gone` is the version the deleting device's `blob` register names, also when its bytes
/// are stale (no fetch yet): B holds the register's `H1` and the file's `H0`. Its delete
/// in the app, and its outside delete found by a scan, name `H1` and stand. Before
/// P1-02h, the scan wrote the record's `H0`, and the entry came back at once.
#[test]
fn a_stale_device_deletes_the_version_its_register_names() {
    for outside in [false, true] {
        let (a, b, p) = plot(0x0D42);
        // A second file, so that the scan's guard does not hold a delete of every file.
        a.create("y.md", "y\n");
        write(&a, "plot.png", H1);
        send(&a, &b, false);
        assert_eq!(b.bytes("plot.png").as_deref(), Some(H0));
        if outside {
            b.remove_outside("plot.png");
            b.run(b.vault.rescan()).unwrap();
            b.settle();
        } else {
            delete(&b, p, DeleteMode::Permanent);
        }
        let want = if outside {
            FileState::Trashed(gone(H1))
        } else {
            FileState::Deleted(gone(H1))
        };
        assert_eq!(state(&b, p), want);
        assert_eq!(paths(&b), set(&["y.md"]));
        exchanged(&a, &b);
        for d in [&a, &b] {
            assert_eq!(paths(d), set(&["y.md"]));
            assert_eq!(state(d, p), want);
        }
        assert_eq!(a.bytes("plot.png"), None);
        let trashed = outside.then_some(H1);
        assert_eq!(a.bytes(".trash/plot.png").as_deref(), trashed);
    }
}

/// E22 (b) on a stale device: B holds the register's `N1` for a note held as bytes and the
/// file's `N0`; its file is saved as UTF-8 outside. The old entry is trashed with `gone`
/// `N1`, the register's, and stays trashed; the new note keeps `old.md`. With E22 (b)
/// racing A's change instead, the old entry comes back as the older entry and keeps the
/// path; the new note is renamed `old 1.md`, with a `collisionRenamed` warning, and no
/// bytes are lost (the advisor's Q6).
#[test]
fn e22b_over_stale_bytes_and_racing_a_change() {
    const N0: &[u8] = b"\xffnote 0";
    const N1: &[u8] = b"\xffnote 1";
    for racing in [false, true] {
        let (all, p) = plot_on(0x0D45, 2, "old.md");
        let (a, b) = (&all[0], &all[1]);
        // `plot_on` imports `H0`, which is not UTF-8: the note is held as bytes.
        write(a, "old.md", N1);
        if !racing {
            send(a, b, true);
        }
        b.write_outside("old.md", b"text\n");
        b.run(b.vault.rescan()).unwrap();
        b.settle();
        let n = b.id("old.md");
        assert_ne!(n, p);
        let register = if racing { H0 } else { N1 };
        assert_eq!(state(b, p), FileState::Trashed(gone(register)));
        // `exchanged` compares the notes' texts, and a note held as bytes has none.
        let mut eb = Vec::new();
        let ea = a.events(|a| {
            eb = b.events(|b| {
                for _ in 0..3 {
                    exchange(a, b);
                }
            });
        });
        assert_eq!(a.view(), b.view());
        let renamed = |e: &[Event]| warnings(e, ErrorCode::CollisionRenamed);
        if racing {
            for d in [a, b] {
                assert_eq!(paths(d), set(&["old.md", "old 1.md"]));
                assert_eq!(d.view()[&p], "old.md");
                assert_eq!(d.view()[&n], "old 1.md");
            }
            assert_eq!(a.bytes("old.md").as_deref(), Some(N1));
            assert_eq!(b.file("old 1.md").as_deref(), Some("text\n"));
            assert!(renamed(&ea) + renamed(&eb) >= 1, "{ea:?} {eb:?}");
        } else {
            for d in [a, b] {
                assert_eq!(paths(d), set(&["old.md"]));
                assert_eq!(d.view()[&n], "old.md");
                assert_eq!(state(d, p), FileState::Trashed(gone(N1)));
            }
            for e in [&ea, &eb] {
                assert_eq!(warnings(e, ErrorCode::Resurrected), 0, "{e:?}");
            }
            assert_eq!(a.bytes(".trash/old.md").as_deref(), Some(N1));
        }
        let _ = N0;
    }
}

/// E34a crashed at every changing call of A while it applies B's delete: after each crash
/// and a restart, A shows `plot.png` with `H1`, and no op-log row is left.
#[test]
fn crash_sweep_delete_racing_an_attachment_change() {
    super::extra::crash_sweep_by(
        || {
            let (a, b, p) = plot(0x0D46);
            write(&a, "plot.png", H1);
            delete(&b, p, DeleteMode::Permanent);
            let since = a.run(a.vault.replica_state()).unwrap();
            let items = b.run(b.vault.export_since(since)).unwrap();
            (a, b, items)
        },
        |s| &mut s.0,
        |s| {
            let _ = s.0.run(s.0.vault.apply_remote(s.2.clone()));
        },
        |_| {},
        &[],
        |d| (paths(d), d.bytes("plot.png")),
    );
}

/// E34b crashed at every changing call of A while it applies B's write and delete, on a
/// seed where B's write wins: A's `H1` is always in a file, at the end in the copy.
#[test]
fn crash_sweep_copy_of_a_deleted_entry() {
    super::extra::crash_sweep_by(
        || {
            let (a, b, p) = plot(B_WINS);
            write(&a, "plot.png", H1);
            write(&b, "plot.png", H2);
            delete(&b, p, DeleteMode::Permanent);
            let since = a.run(a.vault.replica_state()).unwrap();
            let items = b.run(b.vault.export_since(since)).unwrap();
            (a, b, items)
        },
        |s| &mut s.0,
        |s| {
            let _ = s.0.run(s.0.vault.apply_remote(s.2.clone()));
        },
        |_| {},
        &[],
        |d| {
            let files: BTreeSet<Vec<u8>> = d.tree().into_values().collect();
            assert!(files.contains(H1), "H1 is in no file");
            (paths(d), d.bytes(COPY))
        },
    );
}

/// `café\n` in Latin-1: bytes that are not UTF-8.
const LATIN: &[u8] = b"caf\xe9\n";

const NOTE_COPY: &str = "x (conflict 2026-12-02).md";

/// Two attached devices that hold the note `path` under one id, A's file since changed
/// outside the app to bytes that are not UTF-8: A's record is suspended.
fn suspended(seed: u64, path: &str) -> (Device, Device, FileId) {
    let env = env_at(seed);
    let (a, b) = (
        Device::new(&env, Backend::Memory),
        Device::new(&env, Backend::Memory),
    );
    a.import(path, b"a\n");
    b.import(path, b"a\n");
    a.run(a.vault.attach_as_creator()).unwrap();
    b.join(&a);
    let x = a.id(path);
    assert_eq!(b.id(path), x);
    a.write_outside(path, LATIN);
    let events = a.events(|a| {
        a.run(a.vault.check_path(Device::path(path))).unwrap();
        a.settle();
    });
    assert_eq!(warnings(&events, ErrorCode::NotEditable), 1, "{events:?}");
    assert!(a.run(async { a.vault.inner().model.lock().await.files[&x].suspended }));
    (a, b, x)
}

/// E22a, the row's "Done when": B deletes `x.md` for good, a delete of the note's text,
/// while A's file holds bytes that are not UTF-8 and were never in the note's document.
/// A keeps them as `x (conflict 2026-12-02).md`, a note held as bytes, with one
/// `conflictCopy` warning; B has the entry and no file until P4-09 fetches the bytes.
/// With a delete to the trash, A's bytes go to its `.trash/` as before. Before P1-02m, A
/// found its record unchanged and removed the file, the only copy of those bytes.
#[test]
fn e22a_a_remote_permanent_delete_keeps_a_suspended_notes_bytes() {
    for mode in [DeleteMode::Permanent, DeleteMode::Trash] {
        let (a, b, x) = suspended(0x0D22, "x.md");
        delete(&b, x, mode);
        let (ea, eb) = exchanged(&a, &b);
        let what = format!("{mode:?}");
        assert!(
            matches!(state(&a, x), FileState::Deleted(_) | FileState::Trashed(_)),
            "{what}"
        );
        assert_eq!(a.bytes("x.md"), None, "{what}");
        assert_eq!(warnings(&eb, ErrorCode::ConflictCopy), 0, "{what}");
        if mode == DeleteMode::Trash {
            for d in [&a, &b] {
                assert_eq!(paths(d), set(&[]), "{what}");
            }
            assert_eq!(a.bytes(".trash/x.md").as_deref(), Some(LATIN), "{what}");
            assert_eq!(warnings(&ea, ErrorCode::ConflictCopy), 0, "{what}");
            continue;
        }
        for d in [&a, &b] {
            assert_eq!(paths(d), set(&[NOTE_COPY]), "{what}");
        }
        assert_eq!(a.bytes(NOTE_COPY).as_deref(), Some(LATIN));
        assert_eq!(b.bytes(NOTE_COPY), None);
        assert_eq!(warnings(&ea, ErrorCode::ConflictCopy), 1, "{ea:?}");
        let copy = a.id(NOTE_COPY);
        let rec = a.snapshot().0.files[&copy].clone();
        assert_eq!(rec.kind, crate::api::FileKind::Note);
        assert_eq!(rec.genesis, None);
        assert_eq!(blob(&a, copy), (Hash::of(LATIN), vec![]));
        // A note held as bytes now, not a suspended note: its record says so.
        let record = a.run(async { a.vault.inner().model.lock().await.files[&copy].clone() });
        assert!(!record.suspended && record.envelope.is_none());
        let err = a.run(
            a.vault
                .write_file(Device::path(NOTE_COPY), b"q\n".to_vec(), true, None),
        );
        assert!(err.is_ok(), "{err:?}");
    }
}

/// E22a's last sentence: a delete for good made on A, the device whose file is not UTF-8,
/// removes the file with the delete, of the note or of its folder; nobody makes a copy.
#[test]
fn e22a_a_local_permanent_delete_removes_a_suspended_notes_file() {
    for path in ["x.md", "f/x.md"] {
        let (a, b, x) = suspended(0x0D23, path);
        let ea = a.events(|a| {
            if path == "x.md" {
                delete(a, x, DeleteMode::Permanent);
            } else {
                a.run(
                    a.vault
                        .delete_folder(Device::path("f"), DeleteMode::Permanent),
                )
                .unwrap();
            }
        });
        let (ea2, eb) = exchanged(&a, &b);
        for d in [&a, &b] {
            assert_eq!(paths(d), set(&[]), "{path}");
            assert_eq!(d.bytes(path), None, "{path}");
        }
        for e in [&ea, &ea2, &eb] {
            assert_eq!(warnings(e, ErrorCode::ConflictCopy), 0, "{path}: {e:?}");
        }
    }
}
