//! Attachments (P1-02d): E34's conflict copy, made only by the device whose change lost,
//! E35's merge, and a twin member whose bytes changed before its device saw the merge.

use std::collections::BTreeSet;

use super::join::{env_at, paths, warnings};
use super::*;
use crate::api::{ErrorCode, Event};
use crate::model::Hash;
use crate::vault::testkit::{assert_converged, exchange, send};

const H0: &[u8] = b"\x89plot 0";
const H1: &[u8] = b"\x89plot 1";
const H2: &[u8] = b"\x89plot 2";
const H3: &[u8] = b"\x89plot 3";

const COPY: &str = "plot (conflict 2026-12-02).png";

fn set(items: &[&str]) -> BTreeSet<String> {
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
fn plot(seed: u64) -> (Device, Device, crate::api::FileId) {
    let env = env_at(seed);
    let a = Device::new(&env, Backend::Memory);
    let b = Device::new(&env, Backend::Memory);
    a.import("plot.png", H0);
    b.import("plot.png", H0);
    a.run(a.vault.attach_as_creator()).unwrap();
    b.join(&a);
    let p = a.id("plot.png");
    assert_eq!(b.id("plot.png"), p);
    (a, b, p)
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
