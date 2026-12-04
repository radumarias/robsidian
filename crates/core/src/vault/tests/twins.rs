//! Twin groups (P1-02e, the note's "Twin groups"): the advisor's points 5, 6 and 14, a
//! member's restore and delete, the format, and random runs of three devices around a
//! merge. P1-02r: a suspended member's bytes are kept as a copy.

use super::*;
use crate::api::{DeleteMode, ErrorKind, FileId};
use crate::model::vaultdoc::{FORMAT, FileState};
use crate::storage::OpKind;
use crate::vault::testkit::{assert_converged, exchange, send, try_send};

const LINKS: RenameOptions = RenameOptions { update_links: true };

/// Two devices whose twins at `t.md` are merged on A: A's note `k` (created first, the
/// keeper) and B's note `l` (created after `y.md`, so with a larger `rev`). B has not
/// seen the merge.
pub(super) fn merged_on_a(seed: u64) -> (Device, Device, FileId, FileId) {
    let env = env(seed);
    let (a, b) = pair(&env, Backend::Memory);
    let k = a.create("t.md", "#\n");
    b.create("y.md", "y\n");
    let l = b.create("t.md", "#\n");
    a.settle();
    b.settle();
    send(&b, &a, false);
    let (snapshot, view) = a.snapshot();
    assert!(
        snapshot.files[&l].marks.contains_key(&k),
        "A merged the twins"
    );
    assert_eq!(view.resolve(l), k);
    (a, b, k, l)
}

/// The advisor's point 5 (E7a in a group): a rename's link rewrite made in a member's
/// document, on a device that had not seen the merge, reaches the trashed keeper with the
/// same item ids. Its `rw` range is listed for the member, and it must not count as an
/// edit past the keeper's delete.
#[test]
fn a_members_link_rewrite_does_not_bring_its_trashed_keeper_back() {
    let env = env(0x02E5);
    let (a, b) = pair(&env, Backend::Memory);
    // B's `x.md` is created first: it is the keeper, A's the member.
    let xb = b.create("x.md", "See [[F]]\n");
    let f = a.create("F.md", "F\n");
    let xa = a.create("x.md", "See [[F]]\n");
    a.settle();
    b.settle();
    send(&a, &b, false);
    assert_eq!(b.snapshot().1.resolve(xa), xb);
    b.run(b.vault.delete(xb, DeleteMode::Trash)).unwrap();
    b.settle();
    // A renames F.md and rewrites the link in its own `x.md`, the member.
    a.run(a.vault.rename(f, Device::path("G.md"), LINKS))
        .unwrap();
    a.settle();
    assert_eq!(a.text(xa), "See [[G]]\n");
    for _ in 0..2 {
        exchange(&a, &b);
    }
    assert_converged(&a, &b);
    for d in [&a, &b] {
        let view = d.view();
        assert_eq!(
            view.values().cloned().collect::<Vec<_>>(),
            vec!["G.md".to_owned()]
        );
        assert!(matches!(
            d.snapshot().0.files[&xb].state(),
            FileState::Trashed(_)
        ));
        assert_eq!(d.doc_text(xb), "See [[G]]\n");
    }
}

/// The advisor's point 6: a member's edit past its keeper's delete brings the keeper back
/// in the step that applies it, on a device that is otherwise at rest (no vault change
/// comes with the edit).
#[test]
fn a_members_edits_bring_a_trashed_keeper_back_on_a_device_at_rest() {
    let (a, b, k, l) = merged_on_a(0x02E6);
    a.run(a.vault.delete(k, DeleteMode::Trash)).unwrap();
    a.settle();
    assert!(!a.view().contains_key(&k));
    b.append(l, "Z9z\n");
    b.settle();
    try_send(&b, &a, false).unwrap();
    // Before settling: the step that applied B's edit to the keeper brought it back.
    assert_eq!(a.view().get(&k).map(String::as_str), Some("t.md"));
    a.settle();
    assert_eq!(a.text(k), "#\nZ9z\n");
    assert_eq!(a.file("t.md").as_deref(), Some("#\nZ9z\n"));
    assert!(matches!(a.snapshot().0.files[&k].state(), FileState::Live));
    exchange(&a, &b);
    assert_converged(&a, &b);
}

/// The advisor's point 14 (E5a on B, file storage): B merged C's twin into its own and
/// renamed it `c.md`; A's twin, which B never had a file for, comes first. B's file moves
/// from `c.md` to `a.md` with its disk record: its CRLF line endings stay, and storage
/// sees a rename, not a removal and a new file.
#[test]
fn e05a_a_members_file_moves_to_the_keepers_path_with_its_envelope() {
    let env = env(0x02EE);
    let a = Device::new(&env, Backend::Memory);
    let b = Device::new(&env, Backend::Memory);
    let c = Device::new(&env, Backend::Memory);
    for d in [&a, &b, &c] {
        d.run(d.vault.attach_as_creator()).unwrap();
    }
    // `rev` 1 on A, 2 on B, 3 on C: A's twin comes first.
    let fa = a.create("a.md", "#\n");
    b.create("y.md", "y\n");
    b.write_outside("a.md", b"#\r\n");
    b.run(b.vault.rescan()).unwrap();
    let fb = b.id("a.md");
    c.create("x1.md", "x\n");
    c.create("x2.md", "x\n");
    let fc = c.create("a.md", "#\n");
    for d in [&a, &b, &c] {
        d.settle();
    }
    let (snapshot, _) = b.snapshot();
    let (sa, _) = a.snapshot();
    assert_eq!(snapshot.files[&fb].genesis, sa.files[&fa].genesis);
    // B merges C's twin into its own, then renames it.
    send(&c, &b, false);
    assert_eq!(b.snapshot().1.resolve(fc), fb);
    b.run(
        b.vault
            .rename(fb, Device::path("c.md"), RenameOptions::default()),
    )
    .unwrap();
    b.settle();
    assert_eq!(b.bytes("c.md").unwrap(), b"#\r\n");
    // A merges C's twin into its own and types.
    exchange(&c, &a);
    a.append(fa, "A1a\n");
    a.settle();
    let files = b.memory.as_ref().unwrap();
    files.clear_ops();
    for _ in 0..2 {
        for (p, q) in [(&a, &b), (&b, &c), (&a, &c)] {
            exchange(p, q);
        }
    }
    assert_converged(&a, &b);
    assert_converged(&a, &c);
    let view = b.view();
    assert_eq!(view.get(&fa).map(String::as_str), Some("a.md"));
    assert!(!view.contains_key(&fb) && !view.contains_key(&fc));
    assert!(!view.values().any(|p| p == "c.md"));
    assert_eq!(b.disk_id("a.md"), Some(fa));
    assert_eq!(b.bytes("c.md"), None);
    assert_eq!(b.bytes("a.md").unwrap(), b"#\r\nA1a\r\n");
    let ops = files.ops();
    let c_md = Device::path("c.md");
    assert!(
        ops.iter()
            .any(|op| op.op == OpKind::Rename && op.path.as_ref() == Some(&c_md)),
        "{ops:?}"
    );
    assert!(
        !ops.iter()
            .any(|op| op.op == OpKind::RemoveFile && op.path.as_ref() == Some(&c_md)),
        "{ops:?}"
    );
}

/// A member's own delete, made before its device saw the merge, is dropped; `restore` of
/// a member acts on its keeper, and answers `NotFound` while the keeper is live.
#[test]
fn a_members_delete_is_dropped_and_its_restore_acts_on_the_keeper() {
    let (a, b, k, l) = merged_on_a(0x02E7);
    b.run(b.vault.delete(l, DeleteMode::Permanent)).unwrap();
    b.settle();
    for _ in 0..2 {
        exchange(&a, &b);
    }
    assert_converged(&a, &b);
    for d in [&a, &b] {
        let view = d.view();
        assert_eq!(view.get(&k).map(String::as_str), Some("t.md"));
        assert!(!view.contains_key(&l));
        assert!(matches!(
            d.snapshot().0.files[&l].state(),
            FileState::Deleted(_)
        ));
        let err = d.run(d.vault.restore(l)).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
    }
}

/// A delete of the keeper stands for the group; a restore through a member's id brings
/// the keeper back.
#[test]
fn a_keepers_delete_stands_and_a_members_restore_brings_it_back() {
    let (a, b, k, l) = merged_on_a(0x02E8);
    a.run(a.vault.delete(k, DeleteMode::Trash)).unwrap();
    a.settle();
    for _ in 0..2 {
        exchange(&a, &b);
    }
    assert_converged(&a, &b);
    for d in [&a, &b] {
        assert!(!d.view().values().any(|p| p == "t.md"));
    }
    let entry = b.run(b.vault.restore(l)).unwrap();
    assert_eq!(entry.id, k);
    b.settle();
    exchange(&a, &b);
    assert_converged(&a, &b);
    assert_eq!(a.view().get(&k).map(String::as_str), Some("t.md"));
}

/// `#` and `é` in Latin-1: bytes that are not UTF-8.
const LATIN: &[u8] = b"#\xe9\n";

/// The copy of a suspended member beside the keeper `t.md`.
const COPY: &str = "t (conflict 2026-12-02).md";

/// P1-02r, once Known limit 27: C's twin `member` is renamed to `u.md` and its file
/// becomes bytes that are not UTF-8 (a suspended record), while C also holds the keeper
/// with its own file at `t.md`. When A's mark reaches C, `member` leaves C's view and its
/// text is in the keeper, but those bytes are in no document. They become a copy beside the keeper, a
/// note held as bytes, with one `conflictCopy` warning; before P1-02r C removed the file.
#[test]
fn a_suspended_members_bytes_are_kept_when_its_keeper_has_a_file_here() {
    let env = super::join::env_at(0x02F1);
    let a = Device::new(&env, Backend::Memory);
    let b = Device::new(&env, Backend::Memory);
    let c = Device::new(&env, Backend::Memory);
    for d in [&a, &b, &c] {
        d.run(d.vault.attach_as_creator()).unwrap();
    }
    // A's twin comes first: it is the keeper. B carries it to C without the mark.
    let keeper = a.create("t.md", "#\n");
    a.settle();
    send(&a, &b, false);
    c.create("y.md", "y\n");
    let member = c.create("t.md", "#\n");
    c.settle();
    // A merges C's untouched twin into its own and writes the mark.
    send(&c, &a, false);
    assert!(a.snapshot().0.files[&member].marks.contains_key(&keeper));
    // C, which has not seen the merge, renames its twin and changes it outside the app.
    c.run(
        c.vault
            .rename(member, Device::path("u.md"), RenameOptions::default()),
    )
    .unwrap();
    c.settle();
    c.write_outside("u.md", LATIN);
    c.run(c.vault.check_path(Device::path("u.md"))).unwrap();
    c.settle();
    assert!(c.run(async { c.vault.inner().model.lock().await.files[&member].suspended }));
    // C gets the keeper from B, without the mark, and writes its file.
    send(&b, &c, false);
    c.settle();
    assert_eq!(c.disk_id("t.md"), Some(keeper));
    assert_eq!(c.disk_id("u.md"), Some(member));
    // The mark arrives: `member` is a member of `keeper`'s group.
    let ec = c.events(|c| {
        send(&a, c, false);
        c.settle();
    });
    assert_eq!(c.snapshot().1.resolve(member), keeper);
    assert_eq!(c.bytes("u.md"), None);
    assert_eq!(c.bytes(COPY).as_deref(), Some(LATIN));
    assert_eq!(c.file("t.md").as_deref(), Some("#\n"));
    assert_eq!(
        super::join::warnings(&ec, crate::api::ErrorCode::ConflictCopy),
        1,
        "{ec:?}"
    );
    let copy = c.id(COPY);
    let rec = c.snapshot().0.files[&copy].clone();
    assert_eq!(rec.genesis, None);
    assert_eq!(
        rec.blob.map(|b| b.hash),
        Some(crate::model::Hash::of(LATIN))
    );
    // A note held as bytes now, not a suspended note: its record says so.
    let record = c.run(async { c.vault.inner().model.lock().await.files[&copy].clone() });
    assert!(!record.suspended && record.envelope.is_none());
    for _ in 0..2 {
        for (p, q) in [(&a, &b), (&b, &c), (&a, &c)] {
            exchange(p, q);
        }
    }
    assert_converged(&a, &b);
    assert_converged(&a, &c);
    for d in [&a, &b, &c] {
        let view = d.view();
        assert_eq!(view.get(&keeper).map(String::as_str), Some("t.md"));
        assert_eq!(view.get(&copy).map(String::as_str), Some(COPY));
        assert_eq!(view.len(), 3, "{view:?}");
    }
    assert_eq!(c.bytes(COPY).as_deref(), Some(LATIN));
}

/// P1-02r with Known limit 13: the keeper is trashed on A before B sees the merge, so it
/// has no file on B and B's member cannot stand for it. B's member file is not UTF-8: it
/// becomes a copy beside the keeper, not removed.
#[test]
fn a_suspended_members_bytes_are_kept_when_its_keeper_is_trashed() {
    let (a, b, k, l) = merged_on_a(0x02F2);
    a.run(a.vault.delete(k, DeleteMode::Trash)).unwrap();
    a.settle();
    b.write_outside("t.md", LATIN);
    b.run(b.vault.check_path(Device::path("t.md"))).unwrap();
    b.settle();
    assert!(b.run(async { b.vault.inner().model.lock().await.files[&l].suspended }));
    let eb = b.events(|b| {
        send(&a, b, false);
        b.settle();
    });
    assert_eq!(b.snapshot().1.resolve(l), k);
    assert_eq!(b.bytes("t.md"), None);
    let copies: Vec<String> = b
        .view()
        .into_values()
        .filter(|p| p.starts_with("t (conflict "))
        .collect();
    assert_eq!(copies.len(), 1, "{:?}", b.view());
    assert_eq!(b.bytes(&copies[0]).as_deref(), Some(LATIN));
    assert_eq!(
        super::join::warnings(&eb, crate::api::ErrorCode::ConflictCopy),
        1,
        "{eb:?}"
    );
    for _ in 0..2 {
        exchange(&a, &b);
    }
    assert_converged(&a, &b);
    assert!(matches!(
        a.snapshot().0.files[&k].state(),
        FileState::Trashed(_)
    ));
}

/// A vault this core writes is format 4 (P1-02s: a note's first path under `first`).
#[test]
fn a_new_vault_is_format_four() {
    let env = env(0x02E9);
    let d = Device::new(&env, Backend::Memory);
    d.create("a.md", "a\n");
    assert_eq!(d.snapshot().0.format, Some(FORMAT));
    assert_eq!(FORMAT, 4);
}

/// A small deterministic random source.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }

    /// An index below `n`.
    fn index(&mut self, n: usize) -> usize {
        usize::try_from(self.below(u64::try_from(n).unwrap_or(u64::MAX))).unwrap_or(0)
    }
}

fn expected(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::NotFound | ErrorKind::AlreadyExists | ErrorKind::Invalid | ErrorKind::Busy
    )
}

fn allow<T>(r: crate::error::Result<T>) {
    if let Err(e) = r {
        assert!(expected(e.kind()), "{e:?}");
    }
}

const NAMES: [&str; 3] = ["t.md", "u.md", "v.md"];

/// One random step of [`twin_groups_random_three_devices`] on device `i`: a marker typed
/// (returned), a rename, a delete, a restore, or a send to another device.
fn random_step(devs: &[Device], rng: &mut Rng, step: usize) -> Option<String> {
    let i = rng.index(3);
    let d = &devs[i];
    let notes: Vec<FileId> = d
        .view()
        .iter()
        .filter(|(_, p)| NAMES.contains(&p.as_str()))
        .map(|(id, _)| *id)
        .collect();
    let picked = (!notes.is_empty()).then(|| notes[rng.index(notes.len())]);
    let mut typed = None;
    match (rng.below(8), picked) {
        (0 | 1, Some(id)) => {
            let token = format!("M{step}q");
            let sent = d.try_edit(id, |t, txn| {
                use yrs::Text;
                t.insert(txn, 0, &format!("{token}\n"));
                true
            });
            if sent.is_ok() {
                typed = Some(token);
            }
        }
        (2, Some(id)) => {
            let to = Device::path(NAMES[rng.index(3)]);
            allow(d.run(d.vault.rename(id, to, RenameOptions::default())));
        }
        (3, Some(id)) => {
            let mode = if rng.below(3) == 0 {
                DeleteMode::Permanent
            } else {
                DeleteMode::Trash
            };
            allow(d.run(d.vault.delete(id, mode)));
        }
        (4, _) => {
            let dead: Vec<FileId> = d
                .snapshot()
                .0
                .files
                .iter()
                .filter(|(_, f)| !matches!(f.state(), FileState::Live))
                .map(|(id, _)| *id)
                .collect();
            if !dead.is_empty() {
                let id = dead[rng.index(dead.len())];
                allow(d.run(d.vault.restore(id)));
            }
        }
        (0..=3, None) => {}
        _ => {
            let j = (i + 1 + rng.index(2)) % 3;
            try_send(d, &devs[j], rng.below(4) == 0).unwrap();
            devs[j].settle();
        }
    }
    d.settle();
    typed
}

/// The advisor's point 19: three devices create twins at `t.md` (at different `rev`s on
/// some seeds), then edit, rename, delete, restore and exchange with each other at random
/// around the merges. Once all have exchanged, they converge, and no marker typed into a
/// note shows twice (I2). `ROBSIDIAN_TWIN_RUNS` sets the number of runs.
#[test]
fn twin_groups_random_three_devices() {
    let runs = std::env::var("ROBSIDIAN_TWIN_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24_u64);
    let mut merged = 0;
    for seed in 0..runs {
        let env = env(0x02E0_0000 + seed);
        let mut rng = Rng(seed);
        let devs: Vec<Device> = (0..3).map(|_| Device::new(&env, Backend::Memory)).collect();
        for (i, d) in devs.iter().enumerate() {
            d.run(d.vault.attach_as_creator()).unwrap();
            for p in 0..rng.below(3) {
                d.create(&format!("p{i}{p}.md"), "p\n");
            }
            d.create("t.md", "#\n");
            d.settle();
        }
        let markers: Vec<String> = (0..18)
            .filter_map(|step| random_step(&devs, &mut rng, step))
            .collect();
        for _ in 0..2 {
            for (p, q) in [(0, 1), (1, 2), (0, 2)] {
                exchange(&devs[p], &devs[q]);
            }
        }
        assert_converged(&devs[0], &devs[1]);
        assert_converged(&devs[0], &devs[2]);
        merged += usize::from(devs[0].snapshot().1.merged_into.len() > 1);
        for d in &devs {
            let texts: Vec<String> = d.view().keys().map(|id| d.text(*id)).collect();
            for token in &markers {
                let total: usize = texts
                    .iter()
                    .map(|t| t.matches(token.as_str()).count())
                    .sum();
                assert!(total <= 1, "seed {seed}: {token} in {texts:?}");
            }
        }
    }
    assert!(
        merged * 3 >= usize::try_from(runs).unwrap_or(usize::MAX),
        "only {merged} of {runs} runs merged more than one twin away"
    );
}
