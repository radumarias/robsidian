//! Attaching (P1-02d, the note's "Attaching to sync"): E17's alias half and E27 to E33 on
//! devices, the plan review's additions (a document against bytes, twin groups in the
//! shared vault, a rescan after the join, two joiners, an open editor through R0), a
//! crash sweep of a mixed join, and random joins.
//!
//! `ROBSIDIAN_JOIN_RUNS` sets the number of random joins (default 64) and
//! `ROBSIDIAN_JOIN_START` the first.

#![allow(
    clippy::too_many_lines,
    reason = "an example reads best as one test, its checks next to its steps"
)]

use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::sessions::Editor;
use super::*;
use crate::api::{DeleteMode, DocEvent, ErrorCode, ErrorKind, Event, FileId, VaultPath};
use crate::env::ManualEnv;
use crate::model::client;
use crate::model::join::Rule;
use crate::model::text::Applied;
use crate::model::vaultdoc::{FileState, Reg};
use crate::storage::{MemoryOptions, OpKind};
use crate::vault::join::JoinReport;
use crate::vault::replica::SyncItem;
use crate::vault::testkit::{assert_converged, exchange};

/// 2 December 2026, 00:00 UTC (20,789 days after 1 January 1970): the date in the
/// examples' conflict copies.
const DEC_2: Duration = Duration::from_hours(20_789 * 24);

/// A clock at [`DEC_2`].
pub(super) fn env_at(seed: u64) -> Arc<ManualEnv> {
    let env = env(seed);
    env.advance(DEC_2);
    env
}

/// A creator and a joiner on one clock, neither attached yet.
fn two(env: &Arc<ManualEnv>, backend: Backend) -> (Device, Device) {
    (Device::new(env, backend), Device::new(env, backend))
}

pub(super) fn attach(d: &Device) {
    d.run(d.vault.attach_as_creator()).unwrap();
}

/// Both import `path` with `text`, as one Obsidian vault copied to each device.
fn import_both(a: &Device, b: &Device, path: &str, text: &str) -> (FileId, FileId) {
    a.import(path, text.as_bytes());
    b.import(path, text.as_bytes());
    (a.id(path), b.id(path))
}

/// Exchanges until both are at rest, and checks that they agree.
fn converge(a: &Device, b: &Device) {
    for _ in 0..3 {
        exchange(a, b);
    }
    assert_converged(a, b);
}

/// Joins while collecting the vault's events.
fn join_with_events(b: &Device, a: &Device) -> (JoinReport, Vec<Event>) {
    let mut report = None;
    let events = b.events(|b| report = Some(b.join(a)));
    (report.unwrap(), events)
}

pub(super) fn warnings(events: &[Event], code: ErrorCode) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, Event::Warning { error } if error.fields().code == code))
        .count()
}

fn replaced(events: &[Event], from: FileId, to: FileId) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::FileIdReplaced { old, new } if *old == from && *new == to))
}

/// A note's whole state as `d` would upload it.
fn note_state(d: &Device, id: FileId) -> Vec<u8> {
    let updates: Vec<Vec<u8>> = d
        .everything()
        .into_iter()
        .filter_map(|item| match item {
            SyncItem::Note(n, update) if n == id => Some(update),
            _ => None,
        })
        .collect();
    client::merge(updates.iter().map(Vec::as_slice)).unwrap()
}

/// The text both devices' histories of a note give merged: what merging them, instead of
/// R1 or R2, would make.
fn histories_merged(a: &Device, fa: FileId, b: &Device, fb: FileId) -> String {
    let (sa, sb) = (note_state(a, fa), note_state(b, fb));
    let doc = client::load(&*a.env, "check", [sa.as_slice(), sb.as_slice()]).unwrap();
    client::text_of(&doc)
}

/// The visible paths.
pub(super) fn paths(d: &Device) -> BTreeSet<String> {
    d.view().into_values().collect()
}

/// E17, the alias half: B's old id answers through its alias to the shared entry, and,
/// once that entry is merged into a twin, through the group to its keeper. After a
/// restart too.
#[test]
fn e17_an_alias_resolves_to_its_entry_then_its_group() {
    let env = env_at(0x0D17);
    let a = Device::new(&env, Backend::Memory);
    let mut b = Device::new(&env, Backend::Memory);
    let c = Device::new(&env, Backend::Memory);
    attach(&a);
    attach(&c);
    // C's `t.md` has `rev` 1 and A's 2: C's is the keeper once they meet.
    let fc = c.create("t.md", "#\n");
    a.create("y.md", "y\n");
    let fa = a.create("t.md", "#\n");
    b.import("t.md", b"#\n");
    let fb = b.id("t.md");
    let report = b.join(&a);
    assert_eq!(report.aliases.get(&fb), Some(&fa));
    assert_eq!(b.run(b.vault.entry(fb)).unwrap().id, fa);
    assert_eq!(
        b.run(b.vault.id_for_path(&Device::path("t.md"))).unwrap(),
        Some(fa)
    );
    a.append(fa, "- f\n");
    c.append(fc, "- s\n");
    exchange(&a, &c);
    exchange(&a, &c);
    let (snapshot, _) = a.snapshot();
    assert!(
        snapshot.files[&fa].marks.contains_key(&fc),
        "A wrote the merge"
    );
    let merged = a.text(fc);
    assert!(
        merged.contains("- f\n") && merged.contains("- s\n"),
        "{merged:?}"
    );
    converge(&a, &b);
    for _ in 0..2 {
        assert_eq!(b.run(b.vault.entry(fb)).unwrap().id, fc);
        assert_eq!(b.run(b.vault.read_text(fb)).unwrap(), merged);
        assert_eq!(b.run(b.vault.entry(fa)).unwrap().id, fc);
        b.restart();
    }
}

/// E27: the same imported note on both devices joins by R0. B keeps its document, so its
/// open editor gets no `Reset` and B uploads nothing for the note; `FileIdReplaced` tells
/// the client the new id, and the alias answers for the old one after a restart.
#[test]
fn e27_the_same_vault_on_two_devices_is_r0() {
    let env = env_at(0x0D27);
    let (a, mut b) = two(&env, Backend::Memory);
    let (fa, fb) = import_both(&a, &b, "Plan.md", "# Plan\n- one\n");
    assert_ne!(fa, fb);
    for (d, id) in [(&a, fa), (&b, fb)] {
        assert_eq!(
            d.snapshot().0.files[&id].genesis,
            Some(1_921_648_015_257_371)
        );
    }
    attach(&a);
    let mut editor = Editor::open(&b, fb);
    let (report, events) = join_with_events(&b, &a);
    assert_eq!(report.rule(fa), Some(Rule::R0));
    assert_eq!(report.aliases, BTreeMap::from([(fb, fa)]));
    assert_eq!(report.copies, vec![]);
    assert!(replaced(&events, fb, fa), "{events:?}");
    assert!(editor.events(&b).is_empty(), "the editor's document stays");
    let since = a.run(a.vault.replica_state()).unwrap();
    let items = b.run(b.vault.export_since(since)).unwrap();
    for item in &items {
        if let SyncItem::Note(id, update) = item {
            assert_eq!(*id, fa);
            assert_eq!(
                update.as_slice(),
                client::EMPTY_UPDATE,
                "B uploads nothing for the note"
            );
        }
    }
    assert_eq!(b.run(b.vault.entry(fb)).unwrap().id, fa);
    assert_eq!(b.text(fb), "# Plan\n- one\n");
    // The editor types on, on its old lineage.
    let update = editor.type_at(0, "x");
    editor.send(&b, update).unwrap();
    b.settle();
    assert_eq!(editor.receive(&b), vec![]);
    converge(&a, &b);
    for d in [&a, &b] {
        assert_eq!(d.text(fa), "x# Plan\n- one\n");
        assert_eq!(d.file("Plan.md").as_deref(), Some("x# Plan\n- one\n"));
    }
    b.restart();
    assert_eq!(b.run(b.vault.entry(fb)).unwrap().id, fa);
    assert_eq!(b.text(fb), "x# Plan\n- one\n");
}

/// The review's R0 with a shared document far past its genesis: the open editor gets the
/// shared edits as updates, not a `Reset`, and types on.
#[test]
fn r0_brings_the_shared_edits_to_an_open_editor() {
    let env = env_at(0x0D270);
    let (a, b) = two(&env, Backend::Colocated);
    let (fa, fb) = import_both(&a, &b, "Plan.md", "# Plan\n");
    let mut want = String::from("# Plan\n");
    for i in 0..20 {
        let line = format!("- A{i}a\n");
        a.append(fa, &line);
        want.push_str(&line);
    }
    a.settle();
    attach(&a);
    let editor = Editor::open(&b, fb);
    let lineage = editor.lineage;
    let report = b.join(&a);
    assert_eq!(report.rule(fa), Some(Rule::R0));
    let events = editor.events(&b);
    assert!(
        !events.iter().any(|e| matches!(e, DocEvent::Reset { .. })),
        "{events:?}"
    );
    assert!(!events.is_empty(), "the shared edits reach the editor");
    for event in events {
        if let DocEvent::Update { update, .. } = event {
            editor.apply(&update);
        }
    }
    assert_eq!(editor.string(), want);
    assert_eq!(editor.lineage, lineage);
    let update = editor.type_at(0, "B1b ");
    editor.send(&b, update).unwrap();
    converge(&a, &b);
    assert_eq!(a.text(fa), format!("B1b {want}"));
}

/// E28: both edited the note: R2 from the first text keeps A's `brave ` and adds B's `!`.
#[test]
fn e28_both_edited_one_note_is_r2_from_the_first_text() {
    let env = env_at(0x0D28);
    let (a, b) = two(&env, Backend::Memory);
    let (fa, fb) = import_both(&a, &b, "Plan.md", "Hello world\n");
    a.insert(fa, 6, "brave ");
    b.insert(fb, 11, "!");
    a.settle();
    b.settle();
    attach(&a);
    let (report, events) = join_with_events(&b, &a);
    assert_eq!(report.rule(fa), Some(Rule::R2));
    assert_eq!(report.applied(fa), [Applied::Insert(17, "!".into())]);
    assert!(replaced(&events, fb, fa));
    assert_eq!(b.text(fa), "Hello brave world!\n");
    assert_eq!(b.file("Plan.md").as_deref(), Some("Hello brave world!\n"));
    converge(&a, &b);
    assert_eq!(a.file("Plan.md").as_deref(), Some("Hello brave world!\n"));
}

/// E28a: the same outside change on both: R1. Merging the histories would double it.
#[test]
fn e28a_the_same_outside_change_on_both_is_r1() {
    let env = env_at(0x0D28A);
    let (a, b) = two(&env, Backend::Memory);
    let (fa, fb) = import_both(&a, &b, "Plan.md", "Hello world\n");
    for d in [&a, &b] {
        d.import("Plan.md", b"Hello world\nTuesday\n");
    }
    assert_eq!(
        histories_merged(&a, fa, &b, fb),
        "Hello world\nTuesday\nTuesday\n"
    );
    attach(&a);
    let report = b.join(&a);
    assert_eq!(report.rule(fa), Some(Rule::R1));
    converge(&a, &b);
    for d in [&a, &b] {
        assert_eq!(d.text(fa), "Hello world\nTuesday\n");
        assert_eq!(d.file("Plan.md").as_deref(), Some("Hello world\nTuesday\n"));
    }
}

/// E28b: the same outside change and different edits: R2 from the first text; `Tuesday`
/// is common to both texts and is no hunk.
#[test]
fn e28b_the_same_outside_change_and_different_edits_is_r2() {
    let env = env_at(0x0D28B);
    let (a, b) = two(&env, Backend::Memory);
    let (fa, fb) = import_both(&a, &b, "Plan.md", "Hello world\n");
    for d in [&a, &b] {
        d.import("Plan.md", b"Hello world\nTuesday\n");
    }
    a.insert(fa, 6, "brave ");
    b.insert(fb, 11, "!");
    a.settle();
    b.settle();
    assert_eq!(
        histories_merged(&a, fa, &b, fb),
        "Hello brave world!\nTuesday\nTuesday\n"
    );
    attach(&a);
    let report = b.join(&a);
    assert_eq!(report.rule(fa), Some(Rule::R2));
    assert_eq!(report.applied(fa), [Applied::Insert(17, "!".into())]);
    converge(&a, &b);
    assert_eq!(a.text(fa), "Hello brave world!\nTuesday\n");
}

/// E28c: B's addition at a point A did not change is R2; `Tuesday` against `Wednesday`
/// conflicts and is R3.
#[test]
fn e28c_two_additions_at_one_place() {
    let env = env_at(0x0D28C);
    let (a, b) = two(&env, Backend::Memory);
    let (fa, _) = import_both(&a, &b, "Plan.md", "Hello world\n");
    a.import("Plan.md", b"Hello world\nTuesday\n");
    b.import("Plan.md", b"Hello world\nTuesday\nCall Ana\n");
    attach(&a);
    let report = b.join(&a);
    assert_eq!(report.rule(fa), Some(Rule::R2));
    assert_eq!(
        report.applied(fa),
        [Applied::Insert(20, "Call Ana\n".into())]
    );
    converge(&a, &b);
    assert_eq!(a.text(fa), "Hello world\nTuesday\nCall Ana\n");

    let env = env_at(0x0D28D);
    let (a, b) = two(&env, Backend::Memory);
    let (fa, _) = import_both(&a, &b, "Plan.md", "Hello world\n");
    a.import("Plan.md", b"Hello world\nTuesday\n");
    b.import("Plan.md", b"Hello world\nWednesday\n");
    attach(&a);
    let report = b.join(&a);
    assert_eq!(report.rule(fa), Some(Rule::R3));
    assert_eq!(report.copies.len(), 1);
    assert_eq!(report.copies[0].1.as_str(), "Plan (conflict 2026-12-02).md");
    converge(&a, &b);
    for d in [&a, &b] {
        assert_eq!(d.text(fa), "Hello world\nTuesday\n");
        assert_eq!(d.text(report.copies[0].0), "Hello world\nWednesday\n");
    }
    assert_eq!(
        b.file("Plan (conflict 2026-12-02).md").as_deref(),
        Some("Hello world\nWednesday\n")
    );
    assert_eq!(b.file("Plan.md").as_deref(), Some("Hello world\nTuesday\n"));
}

/// E29: B's text equals the shared text: R1. B takes the shared document under a new
/// lineage (the open editor gets a `Reset`), and its file is not written.
#[test]
fn e29_the_joiners_text_equals_the_shared_text() {
    let env = env_at(0x0D29);
    let (a, b) = two(&env, Backend::Memory);
    a.import("Plan.md", b"# Plan\n");
    let fa = a.id("Plan.md");
    a.append(fa, "- a\n");
    a.settle();
    b.import("Plan.md", b"# Plan\n- a\n");
    let fb = b.id("Plan.md");
    attach(&a);
    let editor = Editor::open(&b, fb);
    let tree = b.tree();
    let files = b.memory.as_ref().unwrap();
    files.clear_ops();
    let report = b.join(&a);
    assert_eq!(report.rule(fa), Some(Rule::R1));
    let events = editor.events(&b);
    assert!(
        events.iter().any(
            |e| matches!(e, DocEvent::Reset { snapshot } if snapshot.lineage != editor.lineage)
        ),
        "{events:?}"
    );
    assert_eq!(b.tree(), tree, "the file's bytes do not change");
    assert!(
        !files
            .ops()
            .iter()
            .any(|op| !op.outside && matches!(op.op, OpKind::Write | OpKind::Rename)),
        "{:?}",
        files.ops()
    );
    converge(&a, &b);
    assert_eq!(a.text(fa), "# Plan\n- a\n");
}

/// E30: the shared note still holds B's first text: R2 with the shared text as base; every
/// hunk is B's. Had A changed it again, no base is known: R3.
#[test]
fn e30_the_shared_note_still_holds_the_joiners_first_text() {
    for again in [false, true] {
        let env = env_at(0x0D30);
        let (a, b) = two(&env, Backend::Memory);
        a.import("Plan.md", b"# Plan\n");
        let fa = a.id("Plan.md");
        a.append(fa, "- a\n");
        if again {
            a.append(fa, "- b\n");
        }
        a.settle();
        b.import("Plan.md", b"# Plan\n- a\n");
        let fb = b.id("Plan.md");
        b.append(fb, "- x\n");
        b.settle();
        attach(&a);
        let report = b.join(&a);
        converge(&a, &b);
        if again {
            assert_eq!(report.rule(fa), Some(Rule::R3));
            assert_eq!(a.text(fa), "# Plan\n- a\n- b\n");
            assert_eq!(a.text(report.copies[0].0), "# Plan\n- a\n- x\n");
        } else {
            assert_eq!(report.rule(fa), Some(Rule::R2));
            assert_eq!(report.applied(fa), [Applied::Insert(11, "- x\n".into())]);
            assert_eq!(report.copies, vec![]);
            assert_eq!(a.text(fa), "# Plan\n- a\n- x\n");
        }
    }
}

/// E30a: B holds the shared note's first text: R2 with B's text as base; every hunk is
/// A's, so nothing is applied, and B takes A's text.
#[test]
fn e30a_the_joiner_holds_the_shared_notes_first_text() {
    let env = env_at(0x0D30A);
    let (a, b) = two(&env, Backend::Memory);
    b.import("Plan.md", b"# Plan\n");
    let fb = b.id("Plan.md");
    b.append(fb, "- a\n");
    b.settle();
    a.import("Plan.md", b"# Plan\n- a\n");
    let fa = a.id("Plan.md");
    a.append(fa, "- b\n");
    a.settle();
    attach(&a);
    let report = b.join(&a);
    assert_eq!(report.rule(fa), Some(Rule::R2));
    assert_eq!(report.applied(fa).len(), 0);
    assert_eq!(report.copies, vec![]);
    assert_eq!(b.file("Plan.md").as_deref(), Some("# Plan\n- a\n- b\n"));
    converge(&a, &b);
    assert_eq!(paths(&a), BTreeSet::from(["Plan.md".to_owned()]));
}

/// The setup of E31: A imported `v1` and edited it to `v1a`; B imported `v1b`, with
/// `bytes` as its file's envelope. B also has `Link.md`, which links to `Plan`.
fn e31_setup(seed: u64, v1b: &[u8], backend: Backend) -> (Device, Device, FileId) {
    let env = env_at(seed);
    let (a, b) = two(&env, backend);
    a.import("Plan.md", b"# Plan\n");
    let fa = a.id("Plan.md");
    a.append(fa, "- a\n");
    a.settle();
    b.import("Plan.md", v1b);
    b.import("Link.md", b"[[Plan]]\n");
    attach(&a);
    (a, b, fa)
}

/// E31: no common base: R3. B's file becomes `Plan (conflict 2026-12-02).md`, a new note,
/// and `Plan.md` takes the shared text. One `conflictCopy` warning, sent again at open
/// until acknowledged. The copy is a new entry: no link is rewritten.
#[test]
fn e31_no_common_base_is_r3() {
    let (a, mut b, fa) = e31_setup(0x0D31, b"# Plan\n- b\n", Backend::Memory);
    let fb = b.id("Plan.md");
    let link = b.id("Link.md");
    let (report, events) = join_with_events(&b, &a);
    assert_eq!(report.rule(fa), Some(Rule::R3));
    assert_eq!(warnings(&events, ErrorCode::ConflictCopy), 1, "{events:?}");
    let (copy, path) = report.copies[0].clone();
    assert_eq!(path.as_str(), "Plan (conflict 2026-12-02).md");
    assert_eq!(report.aliases.get(&fb), Some(&fa));
    assert_eq!(
        b.tree(),
        BTreeMap::from([
            ("Link.md".to_owned(), b"[[Plan]]\n".to_vec()),
            ("Plan.md".to_owned(), b"# Plan\n- a\n".to_vec()),
            (path.as_str().to_owned(), b"# Plan\n- b\n".to_vec()),
        ])
    );
    assert_eq!(b.text(link), "[[Plan]]\n");
    assert_eq!(b.text(copy), "# Plan\n- b\n");
    assert_ne!(
        b.snapshot().0.files[&copy].genesis,
        a.snapshot().0.files[&fa].genesis
    );
    assert_eq!(b.run(b.vault.join_copies()).unwrap(), report.copies);
    // The warning again at open, until acknowledged.
    b.reopen_unsettled();
    let events = b.events(|_| {});
    assert_eq!(warnings(&events, ErrorCode::ConflictCopy), 1, "{events:?}");
    b.run(b.vault.acknowledge_join()).unwrap();
    b.reopen_unsettled();
    let events = b.events(|_| {});
    assert_eq!(warnings(&events, ErrorCode::ConflictCopy), 0, "{events:?}");
    assert_eq!(b.run(b.vault.join_copies()).unwrap(), vec![]);
    converge(&a, &b);
    assert_eq!(a.file(path.as_str()).as_deref(), Some("# Plan\n- b\n"));
    assert_eq!(a.text(link), "[[Plan]]\n");
    assert_eq!(a.file("Plan.md").as_deref(), Some("# Plan\n- a\n"));
}

/// The review's point 7: R3's shared note is written with the envelope B's file had, and
/// the file itself goes to the copy unchanged.
#[test]
fn r3_keeps_the_files_envelope_at_its_path() {
    let original = "\u{feff}# Plan\r\n- b\r\n".as_bytes();
    let (a, b, _) = e31_setup(0x0D31E, original, Backend::Memory);
    let report = b.join(&a);
    let path = report.copies[0].1.as_str().to_owned();
    assert_eq!(b.bytes(&path).unwrap(), original);
    assert_eq!(
        b.bytes("Plan.md").unwrap(),
        "\u{feff}# Plan\r\n- a\r\n".as_bytes()
    );
    converge(&a, &b);
}

/// E32: B renamed the note while provisional; step 3 matches it by genesis and B's name
/// goes onto the shared entry as a rename.
#[test]
fn e32_a_note_renamed_by_the_joiner() {
    let env = env_at(0x0D32);
    let (a, b) = two(&env, Backend::Memory);
    let (fa, fb) = import_both(&a, &b, "Ideas.md", "ideas\n");
    b.run(
        b.vault
            .rename(fb, Device::path("Ideas 2025.md"), RenameOptions::default()),
    )
    .unwrap();
    b.settle();
    attach(&a);
    let report = b.join(&a);
    assert_eq!(report.rule(fa), Some(Rule::R0));
    assert_eq!(report.aliases.get(&fb), Some(&fa));
    let name = &b.snapshot().0.files[&fa].name;
    assert_eq!(name.value, "Ideas 2025.md");
    assert!(name.base > 0, "a rename of the shared entry");
    converge(&a, &b);
    for d in [&a, &b] {
        assert_eq!(paths(d), BTreeSet::from(["Ideas 2025.md".to_owned()]));
        assert_eq!(d.file("Ideas 2025.md").as_deref(), Some("ideas\n"));
        assert_eq!(d.file("Ideas.md"), None);
    }
}

/// E32a: A renamed the note, B did not: B adopts the shared name and moves its file, and
/// writes nothing to the entry. Had both renamed it, the shared name stays.
#[test]
fn e32a_a_note_renamed_by_the_creator() {
    for both in [false, true] {
        let env = env_at(0x0D32A);
        let (a, b) = two(&env, Backend::Memory);
        let (fa, fb) = import_both(&a, &b, "Ideas.md", "ideas\n");
        a.run(
            a.vault
                .rename(fa, Device::path("Ideas 2025.md"), RenameOptions::default()),
        )
        .unwrap();
        if both {
            b.run(
                b.vault
                    .rename(fb, Device::path("Ideas B.md"), RenameOptions::default()),
            )
            .unwrap();
        }
        a.settle();
        b.settle();
        attach(&a);
        let shared_name = a.snapshot().0.files[&fa].name.clone();
        let report = b.join(&a);
        assert_eq!(report.aliases.get(&fb), Some(&fa));
        assert_eq!(b.snapshot().0.files[&fa].name, shared_name);
        assert_eq!(b.file("Ideas 2025.md").as_deref(), Some("ideas\n"));
        assert_eq!(b.file("Ideas.md"), None);
        assert_eq!(b.file("Ideas B.md"), None);
        converge(&a, &b);
        assert_eq!(paths(&b), BTreeSet::from(["Ideas 2025.md".to_owned()]));
    }
}

/// E32b, the row's "Done when": two notes from one template text under different names,
/// on two devices, neither renamed: both first paths are known and differ, so the join
/// keeps them as two notes. Unedited (R0 would have joined them), and with a line added on
/// each (R2 would have merged both lines into one note).
#[test]
fn e32b_two_notes_from_one_template_stay_two() {
    const TEMPLATE: &str = "# Meeting\n## Notes\n";
    for edited in [false, true] {
        let env = env_at(0x0D32B);
        let (a, b) = two(&env, Backend::Memory);
        a.import("Meeting Ana.md", TEMPLATE.as_bytes());
        b.import("Meeting Bob.md", TEMPLATE.as_bytes());
        let (fa, fb) = (a.id("Meeting Ana.md"), b.id("Meeting Bob.md"));
        let (want_a, want_b) = if edited {
            a.append(fa, "- Ana\n");
            b.append(fb, "- Bob\n");
            a.settle();
            b.settle();
            (format!("{TEMPLATE}- Ana\n"), format!("{TEMPLATE}- Bob\n"))
        } else {
            (TEMPLATE.to_owned(), TEMPLATE.to_owned())
        };
        attach(&a);
        let (report, events) = join_with_events(&b, &a);
        assert!(report.aliases.is_empty(), "{:?}", report.aliases);
        assert!(report.rules.is_empty(), "{:?}", report.rules);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::FileIdReplaced { .. })),
            "{events:?}"
        );
        assert_eq!(b.id("Meeting Bob.md"), fb);
        converge(&a, &b);
        for d in [&a, &b] {
            assert_eq!(
                paths(d),
                BTreeSet::from(["Meeting Ana.md".to_owned(), "Meeting Bob.md".to_owned()])
            );
            assert_eq!(d.file("Meeting Ana.md"), Some(want_a.clone()));
            assert_eq!(d.file("Meeting Bob.md"), Some(want_b.clone()));
            let files = d.snapshot().0.files;
            assert_eq!(files[&fa].genesis, files[&fb].genesis);
            assert!(files[&fa].genesis.is_some());
        }
    }
}

/// E32c: a folder renamed on one side before attaching. Both notes were created at
/// `Projects/Ideas.md`, so step 3 matches them: one note. Step 4 pairs the two folders
/// through it (P1-02o): one folder `Work`, whichever side renamed it. Before P1-02o the
/// other folder was left behind (Known limit 23), and when B renamed the folder the note
/// went back to `Projects`.
#[test]
fn e32c_a_folder_renamed_on_one_side_still_matches() {
    for by_b in [false, true] {
        let env = env_at(0x0D32C);
        let (a, b) = two(&env, Backend::Memory);
        let (fa, fb) = import_both(&a, &b, "Projects/Ideas.md", "ideas\n");
        let d = if by_b { &b } else { &a };
        d.run(d.vault.rename_folder(
            Device::path("Projects"),
            Device::path("Work"),
            RenameOptions::default(),
        ))
        .unwrap();
        d.settle();
        attach(&a);
        let report = b.join(&a);
        assert_eq!(report.aliases.get(&fb), Some(&fa));
        assert_eq!(report.rule(fa), Some(Rule::R0));
        let b_had = if by_b { "Work" } else { "Projects" };
        assert_eq!(report.through, BTreeSet::from([Device::path(b_had)]));
        converge(&a, &b);
        let at = "Work/Ideas.md";
        for d in [&a, &b] {
            assert_eq!(paths(d), BTreeSet::from([at.to_owned()]));
            assert_eq!(d.file(at).as_deref(), Some("ideas\n"));
            assert_eq!(d.folders(), BTreeSet::from(["Work".to_owned()]));
            assert_eq!(d.dirs(), BTreeSet::from(["Work".to_owned()]));
        }
    }
}

/// E32d: a rename made outside the app that the scan read as a delete and a create. On
/// the joiner, step 6 trashes the shared note at its genesis and the rename stands; had
/// the shared note been edited, both names show. On the creator, the joiner's copy joins
/// beside the new entry (Known limit 14); both edited, they stay two notes.
#[test]
fn e32d_a_rename_outside_read_as_delete_and_create() {
    for (on_b, edited) in [(true, false), (true, true), (false, false), (false, true)] {
        let env = env_at(0x0D32D);
        let (a, b) = two(&env, Backend::Memory);
        let (fa, fb) = import_both(&a, &b, "Ideas.md", "ideas\n");
        let (renamer, other, other_id) = if on_b { (&b, &a, fa) } else { (&a, &b, fb) };
        renamer.remove_outside("Ideas.md");
        renamer.import("Ideas 2025.md", b"ideas\n");
        let new_id = renamer.id("Ideas 2025.md");
        if edited {
            other.append(other_id, "- other\n");
            other.settle();
            if !on_b {
                renamer.append(new_id, "- renamer\n");
                renamer.settle();
            }
        }
        attach(&a);
        let report = b.join(&a);
        converge(&a, &b);
        let want: BTreeSet<String> = if on_b && !edited {
            BTreeSet::from(["Ideas 2025.md".to_owned()])
        } else {
            BTreeSet::from(["Ideas.md".to_owned(), "Ideas 2025.md".to_owned()])
        };
        for d in [&a, &b] {
            assert_eq!(paths(d), want, "on_b {on_b}, edited {edited}");
        }
        if on_b {
            // B's tombstone is matched by step 6; its live note joins with its own id.
            assert_eq!(report.aliases.get(&fb), Some(&fa));
            assert!(!report.aliases.contains_key(&new_id));
            assert_eq!(b.id("Ideas 2025.md"), new_id);
            let trashed = if edited { vec![] } else { vec![fa] };
            assert_eq!(report.trashed, trashed);
            if edited {
                assert_eq!(a.file("Ideas.md").as_deref(), Some("ideas\n- other\n"));
            }
        } else {
            assert!(report.aliases.is_empty(), "{:?}", report.aliases);
            assert_eq!(b.id("Ideas.md"), fb);
            if edited {
                for d in [&a, &b] {
                    assert_eq!(d.file("Ideas.md").as_deref(), Some("ideas\n- other\n"));
                    assert_eq!(
                        d.file("Ideas 2025.md").as_deref(),
                        Some("ideas\n- renamer\n")
                    );
                }
            }
        }
    }
}

/// What a joiner of the later-joiner tests did before attaching.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Before {
    /// Nothing: it holds the note where it was imported.
    Nothing,
    /// Renamed the note.
    Renamed,
    /// Renamed the folder above the note.
    FolderRenamed,
    /// Moved the note into another folder.
    Moved,
}

/// A device that imported `path` and then did `before`.
fn later_joiner(env: &Arc<ManualEnv>, path: &str, before: Before, to: &str) -> Device {
    let d = Device::new(env, Backend::Memory);
    d.import(path, b"ideas\n");
    let id = d.id(path);
    match before {
        Before::Nothing => {}
        Before::Renamed | Before::Moved => {
            d.run(
                d.vault
                    .rename(id, Device::path(to), RenameOptions::default()),
            )
            .unwrap();
        }
        Before::FolderRenamed => {
            let (from, to) = (
                path.split('/').next().unwrap(),
                to.split('/').next().unwrap(),
            );
            d.run(d.vault.rename_folder(
                Device::path(from),
                Device::path(to),
                RenameOptions::default(),
            ))
            .unwrap();
        }
    }
    d.settle();
    d
}

/// Joins each of `joiners` in turn to the vault `a` created, `a` taking each join's
/// updates before the next; then exchanges among all until they agree. Returns each
/// join's report.
fn join_in_turn(a: &Device, joiners: &[&Device]) -> Vec<JoinReport> {
    let mut reports = Vec::new();
    for (i, d) in joiners.iter().enumerate() {
        reports.push(d.join(a));
        for _ in 0..2 {
            for e in &joiners[..=i] {
                exchange(a, e);
            }
        }
    }
    for _ in 0..2 {
        for (i, p) in joiners.iter().enumerate() {
            exchange(a, p);
            for q in &joiners[i + 1..] {
                exchange(p, q);
            }
        }
    }
    for d in joiners {
        assert_converged(a, d);
    }
    reports
}

/// The notes whose path holds `stem`, on `d`.
fn notes_named(d: &Device, stem: &str) -> BTreeSet<String> {
    paths(d).into_iter().filter(|p| p.contains(stem)).collect()
}

/// The advisor's blocking point: a rename the first joiner made in the app must still be
/// read as one by a later joiner. A attaches without the note; B renamed it (or the folder
/// above it, also into a folder A already had) and joins, so the note enters the shared
/// vault through step 5; C and D hold it unrenamed and join: one note, at B's path. In the
/// order C, B, D, C's note enters the shared vault at its first path and B's is matched to
/// it, as in E32 (the note takes B's name) and E32c with the joiner's folder rename: B's
/// `Work` is paired with C's `Projects` through the note, and B's name is written on it
/// (P1-02o; before it, Known limit 23 left the note in `Projects`). Every device ends with
/// one folder `Work`.
#[test]
fn a_later_joiner_still_reads_the_first_joiners_rename() {
    for (folder, a_has_work, b_first) in [
        (false, false, true),
        (true, false, true),
        (true, true, true),
        (false, false, false),
        (true, false, false),
    ] {
        let what = format!("folder {folder}, A has Work {a_has_work}, B first {b_first}");
        let env = env_at(0x0D32E);
        let a = Device::new(&env, Backend::Memory);
        a.import("Other.md", b"other\n");
        if a_has_work {
            a.import("Work/Plan.md", b"plan\n");
        }
        let (old, new, before) = if folder {
            ("Projects/Ideas.md", "Work/Ideas.md", Before::FolderRenamed)
        } else {
            ("Ideas.md", "Ideas 2025.md", Before::Renamed)
        };
        let b = later_joiner(&env, old, before, new);
        let c = later_joiner(&env, old, Before::Nothing, old);
        let d = later_joiner(&env, old, Before::Nothing, old);
        let (fb, fc, fd) = (b.id(new), c.id(old), d.id(old));
        attach(&a);
        let order = if b_first { [&b, &c, &d] } else { [&c, &b, &d] };
        let reports = join_in_turn(&a, &order);
        let (first, others) = if b_first {
            (fb, [fc, fd])
        } else {
            (fc, [fb, fd])
        };
        assert!(
            reports[0].aliases.is_empty(),
            "{what}: {:?}",
            reports[0].aliases
        );
        for (report, id) in reports[1..].iter().zip(others) {
            assert_eq!(report.aliases.get(&id), Some(&first), "{what}");
        }
        if b_first {
            // Step 5 copies B's first path (P1-02s), and marks only the register B wrote.
            let rec = &a.snapshot().0.files[&fb];
            assert_eq!(rec.first, Some(Device::path(old)), "{what}");
            assert_eq!(rec.name.base, u64::from(!folder), "{what}: {rec:?}");
            assert_eq!(rec.parent.base, 0, "{what}: {rec:?}");
        }
        let at = new;
        for dev in [&a, &b, &c, &d] {
            if folder {
                // When A had a `Work` of its own, B's `Work` was matched to it by path, and
                // the shared note's folder was never at `Projects`: its `name`, never
                // written, is not the first path's. C's `Projects` is not paired, and stays
                // (Known limit 30).
                let mut want = BTreeSet::from(["Work".to_owned()]);
                if a_has_work {
                    want.insert("Projects".to_owned());
                }
                assert_eq!(dev.folders(), want, "{what}");
            }
            assert_eq!(
                notes_named(dev, "Ideas"),
                BTreeSet::from([at.to_owned()]),
                "{what}"
            );
            assert_eq!(dev.file(at).as_deref(), Some("ideas\n"), "{what}");
        }
    }
}

/// The advisor's second blocking point: step 5 marks only the register the first joiner
/// changed, so a later joiner's own rename still goes onto the shared entry. B renamed the
/// folder above the note, or moved the note into another folder; C renamed the note: the
/// note ends under B's folder with C's name.
#[test]
fn a_later_joiners_rename_is_kept_over_the_first_joiners_move() {
    for before in [Before::FolderRenamed, Before::Moved] {
        let env = env_at(0x0D32F);
        let a = Device::new(&env, Backend::Memory);
        a.import("Other.md", b"other\n");
        let (old, b_path, c_path, want) = if before == Before::Moved {
            ("Ideas.md", "Work/Ideas.md", "Plan.md", "Work/Plan.md")
        } else {
            (
                "Projects/Ideas.md",
                "Work/Ideas.md",
                "Projects/Plan.md",
                "Work/Plan.md",
            )
        };
        let b = later_joiner(&env, old, before, b_path);
        let c = later_joiner(&env, old, Before::Renamed, c_path);
        let (fb, fc) = (b.id(b_path), c.id(c_path));
        attach(&a);
        let reports = join_in_turn(&a, &[&b, &c]);
        let rec = a.snapshot().0.files[&fb].clone();
        assert_eq!(rec.name.value, "Plan.md", "{before:?}");
        assert!(rec.name.base > 0, "{before:?}: C's rename written");
        assert_eq!(reports[1].aliases.get(&fc), Some(&fb), "{before:?}");
        for d in [&a, &b, &c] {
            assert_eq!(
                notes_named(d, ".md")
                    .into_iter()
                    .filter(|p| p != "Other.md")
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from([want.to_owned()]),
                "{before:?}"
            );
            assert_eq!(d.file(want).as_deref(), Some("ideas\n"));
        }
    }
}

const TEMPLATE: &str = "# Meeting\n## Notes\n";

/// What moved one of two notes from one template before the join (P1-02s).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Moved {
    /// B renamed its note.
    Renamed,
    /// B moved its note into a folder.
    IntoFolder,
    /// B's note is in a folder B renamed after the note was made.
    FolderRenamed,
    /// A renamed its note, B did not.
    RenamedByA,
}

/// P1-02s, Done when: two notes from one template, created at two paths, stay two notes
/// whatever moved since: B's note renamed, moved, or under a folder renamed after it was
/// made, or A's note renamed. Before P1-02s each was one note (Known limit 22).
#[test]
fn template_notes_stay_two_whatever_moved() {
    for moved in [
        Moved::Renamed,
        Moved::IntoFolder,
        Moved::FolderRenamed,
        Moved::RenamedByA,
    ] {
        let env = env_at(0x0D325);
        let (a, b) = two(&env, Backend::Memory);
        a.import("Meeting Ana.md", TEMPLATE.as_bytes());
        let b_made = if moved == Moved::FolderRenamed {
            "Projects/Meeting Bob.md"
        } else {
            "Meeting Bob.md"
        };
        b.import(b_made, TEMPLATE.as_bytes());
        let (fa, fb) = (a.id("Meeting Ana.md"), b.id(b_made));
        let (a_at, b_at) = match moved {
            Moved::Renamed => {
                let to = Device::path("Plan.md");
                b.run(b.vault.rename(fb, to, RenameOptions::default()))
                    .unwrap();
                ("Meeting Ana.md", "Plan.md")
            }
            Moved::IntoFolder => {
                let to = Device::path("Archive/Meeting Bob.md");
                b.run(b.vault.rename(fb, to, RenameOptions::default()))
                    .unwrap();
                ("Meeting Ana.md", "Archive/Meeting Bob.md")
            }
            Moved::FolderRenamed => {
                b.run(b.vault.rename_folder(
                    Device::path("Projects"),
                    Device::path("Work"),
                    RenameOptions::default(),
                ))
                .unwrap();
                ("Meeting Ana.md", "Work/Meeting Bob.md")
            }
            Moved::RenamedByA => {
                let to = Device::path("Plan.md");
                a.run(a.vault.rename(fa, to, RenameOptions::default()))
                    .unwrap();
                ("Plan.md", "Meeting Bob.md")
            }
        };
        a.settle();
        b.settle();
        attach(&a);
        let report = b.join(&a);
        assert!(report.aliases.is_empty(), "{moved:?}: {:?}", report.aliases);
        assert!(report.rules.is_empty(), "{moved:?}: {:?}", report.rules);
        assert_eq!(b.id(b_at), fb, "{moved:?}");
        converge(&a, &b);
        for d in [&a, &b] {
            assert_eq!(
                paths(d),
                BTreeSet::from([a_at.to_owned(), b_at.to_owned()]),
                "{moved:?}"
            );
            assert_eq!(d.file(a_at).as_deref(), Some(TEMPLATE), "{moved:?}");
            assert_eq!(d.file(b_at).as_deref(), Some(TEMPLATE), "{moved:?}");
        }
    }
}

/// P1-02s, Done when: a template's note an earlier joiner renamed and added to the shared
/// vault keeps its first path there, so a later joiner's other note from the template is
/// kept apart. A has nothing; B renamed `Meeting Ana.md` to `Plan.md` and joins; C holds
/// `Meeting Bob.md` and joins: two notes on all three.
#[test]
fn a_template_note_an_earlier_joiner_renamed_stays_apart() {
    let env = env_at(0x0D326);
    let a = Device::new(&env, Backend::Memory);
    a.import("Other.md", b"other\n");
    let b = Device::new(&env, Backend::Memory);
    b.import("Meeting Ana.md", TEMPLATE.as_bytes());
    let fb = b.id("Meeting Ana.md");
    b.run(
        b.vault
            .rename(fb, Device::path("Plan.md"), RenameOptions::default()),
    )
    .unwrap();
    b.settle();
    let c = Device::new(&env, Backend::Memory);
    c.import("Meeting Bob.md", TEMPLATE.as_bytes());
    let fc = c.id("Meeting Bob.md");
    attach(&a);
    let reports = join_in_turn(&a, &[&b, &c]);
    assert!(reports[0].aliases.is_empty(), "{:?}", reports[0].aliases);
    assert!(reports[1].aliases.is_empty(), "{:?}", reports[1].aliases);
    let rec = &a.snapshot().0.files[&fb];
    assert_eq!(rec.first, Some(Device::path("Meeting Ana.md")));
    assert_eq!((rec.name.base, rec.parent.base), (1, 0));
    assert_eq!(c.id("Meeting Bob.md"), fc);
    let want = BTreeSet::from([
        "Other.md".to_owned(),
        "Plan.md".to_owned(),
        "Meeting Bob.md".to_owned(),
    ]);
    for d in [&a, &b, &c] {
        assert_eq!(paths(d), want);
        assert_eq!(d.file("Plan.md").as_deref(), Some(TEMPLATE));
        assert_eq!(d.file("Meeting Bob.md").as_deref(), Some(TEMPLATE));
    }
}

/// P1-02s, the advisor's N7: a note's `first` is written once, with its entry, and stays
/// through a rename, a move, a rename of a folder above it and a repair's rename, on a
/// real device; a note made at an old entry's path (E22 b) gets that path, and an
/// attachment gets none.
#[test]
fn first_stays_through_renames_moves_and_repairs() {
    let env = env_at(0x0D327);
    let (a, b) = two(&env, Backend::Memory);
    let first = |d: &Device, id: FileId| d.snapshot().0.files[&id].first.clone();
    let id = a.create("Projects/Ideas.md", "ideas\n");
    let at = Some(Device::path("Projects/Ideas.md"));
    assert_eq!(first(&a, id), at);
    a.run(a.vault.rename(
        id,
        Device::path("Projects/Plan.md"),
        RenameOptions::default(),
    ))
    .unwrap();
    a.settle();
    assert_eq!(first(&a, id), at, "after a rename");
    a.run(a.vault.rename(
        id,
        Device::path("Archive/Plan.md"),
        RenameOptions::default(),
    ))
    .unwrap();
    a.settle();
    assert_eq!(first(&a, id), at, "after a move");
    a.run(a.vault.rename_folder(
        Device::path("Archive"),
        Device::path("Old"),
        RenameOptions::default(),
    ))
    .unwrap();
    a.settle();
    assert_eq!(a.view()[&id], "Old/Plan.md");
    assert_eq!(first(&a, id), at, "after a folder rename");
    // A repair: one path, two texts, on two devices; the later entry is renamed `x 1.md`.
    let x = a.create("x.md", "one\n");
    let y = b.create("x.md", "two\n");
    exchange(&a, &b);
    exchange(&a, &b);
    let (fx, fy) = (first(&a, x), first(&a, y));
    assert_eq!(fx, Some(Device::path("x.md")));
    assert_eq!(fy, Some(Device::path("x.md")));
    let view = a.view();
    let renamed = BTreeSet::from([view[&x].clone(), view[&y].clone()]);
    assert_eq!(
        renamed,
        BTreeSet::from(["x.md".to_owned(), "x 1.md".to_owned()])
    );
    a.import("pic.png", b"\x89png");
    assert_eq!(first(&a, a.id("pic.png")), None);
    a.import("Imported.md", b"imported\n");
    assert_eq!(
        first(&a, a.id("Imported.md")),
        Some(Device::path("Imported.md"))
    );
    a.import("Empty.md", b"");
    assert_eq!(
        first(&a, a.id("Empty.md")),
        None,
        "no genesis, no first path"
    );
}

/// P1-02s, Done when: a vault a format-3 core made opens and joins. Its entries have no
/// `first`, and step 3 reads their first paths from the registers (P1-02i). B's vault is
/// made as format 3, reopened by this core, which raises the format with its first write
/// and leaves the old entries as they are; then the same with A's vault instead.
#[test]
fn a_format_3_vault_opens_and_joins() {
    use crate::model::vaultdoc::write_format_3;
    for old_side_is_b in [true, false] {
        let env = env_at(0x0D328);
        let (mut a, mut b) = two(&env, Backend::Memory);
        let build = |d: &Device, template: &str| {
            d.import("Ideas.md", b"ideas\n");
            d.import(template, TEMPLATE.as_bytes());
        };
        let (old, new) = if old_side_is_b {
            (&mut b, &mut a)
        } else {
            (&mut a, &mut b)
        };
        write_format_3(true);
        build(old, "Meeting Bob.md");
        let ideas = old.id("Ideas.md");
        old.run(old.vault.rename(
            ideas,
            Device::path("Ideas 2025.md"),
            RenameOptions::default(),
        ))
        .unwrap();
        old.settle();
        write_format_3(false);
        let (snap, _) = old.snapshot();
        assert_eq!(snap.format, Some(3));
        assert!(snap.files.values().all(|r| r.first.is_none()));
        old.restart();
        let read_only = old.run(async { old.vault.inner().model.lock().await.read_only });
        assert!(!read_only, "a format-3 vault opens read-write");
        build(new, "Meeting Ana.md");
        old.import("Later.md", b"later\n");
        let (snap, _) = old.snapshot();
        assert_eq!(snap.format, Some(4), "raised by the first write");
        assert_eq!(snap.files[&ideas].first, None, "not backfilled");
        assert_eq!(
            snap.files[&old.id("Later.md")].first,
            Some(Device::path("Later.md"))
        );
        let (fa, fb) = if old_side_is_b {
            (a.id("Ideas.md"), ideas)
        } else {
            (ideas, b.id("Ideas.md"))
        };
        attach(&a);
        let report = b.join(&a);
        assert_eq!(
            report.aliases.get(&fb),
            Some(&fa),
            "E32 through the registers"
        );
        assert_eq!(report.aliases.len(), 1, "{:?}", report.aliases);
        converge(&a, &b);
        let want = BTreeSet::from([
            "Ideas 2025.md".to_owned(),
            "Later.md".to_owned(),
            "Meeting Ana.md".to_owned(),
            "Meeting Bob.md".to_owned(),
        ]);
        for d in [&a, &b] {
            assert_eq!(paths(d), want, "old side B {old_side_is_b}");
        }
    }
}

/// E33: B deleted the note while provisional and the shared document is at its genesis:
/// B trashes it. Had A edited it, B's delete is dropped and the note shows on B. A note
/// only B had and deleted stays in B's `.trash/` and is not uploaded.
#[test]
fn e33_a_note_deleted_on_one_side() {
    for edited in [false, true] {
        let env = env_at(0x0D33);
        let (a, b) = two(&env, Backend::Memory);
        let (fa, fb) = import_both(&a, &b, "Old.md", "old\n");
        if edited {
            a.append(fa, "- A1a\n");
            a.settle();
        }
        b.import("Gone.md", b"gone\n");
        let gone = b.id("Gone.md");
        for id in [fb, gone] {
            b.run(b.vault.delete(id, DeleteMode::Trash)).unwrap();
        }
        b.settle();
        attach(&a);
        let report = b.join(&a);
        assert_eq!(report.aliases.get(&fb), Some(&fa));
        assert!(!report.aliases.contains_key(&gone));
        converge(&a, &b);
        if edited {
            assert_eq!(report.trashed, vec![]);
            for d in [&a, &b] {
                assert_eq!(paths(d), BTreeSet::from(["Old.md".to_owned()]));
                assert_eq!(d.file("Old.md").as_deref(), Some("old\n- A1a\n"));
            }
        } else {
            assert_eq!(report.trashed, [fa]);
            for d in [&a, &b] {
                assert!(paths(d).is_empty());
                assert!(matches!(
                    d.snapshot().0.files[&fa].state(),
                    FileState::Trashed(_)
                ));
            }
            assert_eq!(a.bytes(".trash/Old.md").as_deref(), Some(&b"old\n"[..]));
        }
        assert_eq!(b.bytes(".trash/Gone.md").as_deref(), Some(&b"gone\n"[..]));
        assert!(!a.snapshot().0.files.contains_key(&gone));
    }
}

/// The files of the E32e fixture, in `Projects`: a note step 3 matches, an attachment, a
/// note with an empty first text, a note held as bytes, two notes from one text and an
/// attachment in a subfolder.
const E32E: [(&str, &[u8]); 7] = [
    ("Ideas.md", b"ideas\n"),
    ("plot.png", b"\x89plot"),
    ("Empty.md", b""),
    ("Bin.md", b"\xff\xfe not text"),
    ("t1.md", b"same\n"),
    ("t2.md", b"same\n"),
    ("Assets/logo.png", b"\x89logo"),
];

/// The E32e fixture: A and B import `Archive/keep.md` and [`E32E`] in `Projects`, and then
/// A (or B, `by_b`) renames `Projects` to `to`, or moves it into `Archive` when `to` is
/// `Archive/Projects`. A is attached. Returns each file's ids on A and B.
fn renamed_folder(
    seed: u64,
    backend: Backend,
    by_b: bool,
    to: &str,
) -> (Device, Device, Vec<(FileId, FileId)>) {
    let env = env_at(seed);
    let (a, b) = two(&env, backend);
    import_both(&a, &b, "Archive/keep.md", "keep\n");
    let ids = E32E
        .iter()
        .map(|(name, bytes)| {
            let path = format!("Projects/{name}");
            a.import(&path, bytes);
            b.import(&path, bytes);
            (a.id(&path), b.id(&path))
        })
        .chain([(a.id("Archive/keep.md"), b.id("Archive/keep.md"))])
        .collect();
    let d = if by_b { &b } else { &a };
    d.run(d.vault.rename_folder(
        Device::path("Projects"),
        Device::path(to),
        RenameOptions::default(),
    ))
    .unwrap();
    d.settle();
    attach(&a);
    (a, b, ids)
}

/// The folders E32e ends with, under `to`.
fn e32e_folders(to: &str) -> BTreeSet<String> {
    BTreeSet::from(["Archive".to_owned(), to.to_owned(), format!("{to}/Assets")])
}

/// E32e (P1-02o, the row's Done when): a folder renamed or moved on one side before
/// attaching is one folder after the join, with each entry once. A or B renames `Projects`
/// to `Work`, or moves it into `Archive`, a folder both have. B joins: each of B's entries
/// is an alias of A's, with no copy; `Ideas.md`, `t1.md` and `t2.md` are R0 and `Empty.md`
/// R1. After converging, both devices show each entry once in one folder, at the new
/// place, with their bytes there, and no folder at the old one, in the view or on
/// storage; a rescan then changes nothing. The events B sees name the folder renamed, not
/// deleted and made (the advisor's N7).
#[test]
fn a_folder_renamed_before_the_join_is_one_folder() {
    for (by_b, to) in [
        (false, "Work"),
        (true, "Work"),
        (false, "Archive/Projects"),
        (true, "Archive/Projects"),
    ] {
        let what = format!("by B {by_b}, to {to}");
        let (a, b, ids) = renamed_folder(0x0D_32E0, Backend::Memory, by_b, to);
        let bin = ids[3];
        // `Bin.md` is held as bytes on both.
        assert!(a.snapshot().0.files[&bin.0].blob.is_some(), "{what}");
        assert!(b.snapshot().0.files[&bin.1].blob.is_some(), "{what}");
        let b_had = if by_b { to } else { "Projects" };
        let (report, events) = join_with_events(&b, &a);
        assert_eq!(
            report.aliases,
            ids.iter().map(|(fa, fb)| (*fb, *fa)).collect(),
            "{what}"
        );
        assert!(report.copies.is_empty(), "{what}: {:?}", report.copies);
        for (i, rule) in [(0, Rule::R0), (2, Rule::R1), (4, Rule::R0), (5, Rule::R0)] {
            assert_eq!(report.rule(ids[i].0), Some(rule), "{what}: {}", E32E[i].0);
        }
        assert_eq!(
            report.through,
            BTreeSet::from([
                Device::path(b_had),
                Device::path(&format!("{b_had}/Assets"))
            ]),
            "{what}"
        );
        let folder_events: Vec<&Event> = events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    Event::FolderCreated { .. }
                        | Event::FolderRenamed { .. }
                        | Event::FolderDeleted { .. }
                )
            })
            .collect();
        if by_b {
            assert!(folder_events.is_empty(), "{what}: {folder_events:?}");
        } else {
            assert!(
                matches!(
                    folder_events.as_slice(),
                    [Event::FolderRenamed { from, to: new, .. }]
                        if from.as_str() == "Projects" && new.as_str() == to
                ),
                "{what}: {folder_events:?}"
            );
        }
        converge(&a, &b);
        let want: BTreeSet<String> = E32E
            .iter()
            .map(|(name, _)| format!("{to}/{name}"))
            .chain(["Archive/keep.md".to_owned()])
            .collect();
        for d in [&a, &b] {
            assert_eq!(paths(d), want, "{what}");
            assert_eq!(d.folders(), e32e_folders(to), "{what}");
            assert_eq!(d.dirs(), e32e_folders(to), "{what}");
            for (name, bytes) in E32E {
                assert_eq!(
                    d.bytes(&format!("{to}/{name}")).as_deref(),
                    Some(bytes),
                    "{what}: {name}"
                );
            }
        }
        for mut d in [a, b] {
            let before = (d.view(), d.tree(), d.snapshot().0);
            d.run(d.vault.rescan()).unwrap();
            d.settle();
            assert_eq!((d.view(), d.tree(), d.snapshot().0), before, "{what}");
            d.restart();
            assert_eq!((d.view(), d.tree()), (before.0, before.1), "{what}");
        }
    }
}

/// E33 in a folder renamed on one side (P1-02o, the advisor's Q4 and N6): B deleted
/// `Projects/Old.md` while provisional, and A renamed `Projects` to `Work`. The folders
/// are paired through `Ideas.md`, and step 6 looks for B's tombstone in the paired folder:
/// A's `Work/Old.md` at its genesis is trashed; edited, it stays.
#[test]
fn e33_in_a_folder_renamed_on_one_side() {
    for edited in [false, true] {
        let env = env_at(0x0D33E);
        let (a, b) = two(&env, Backend::Memory);
        let (ia, ib) = import_both(&a, &b, "Projects/Ideas.md", "ideas\n");
        let (oa, ob) = import_both(&a, &b, "Projects/Old.md", "old\n");
        if edited {
            a.append(oa, "- A1a\n");
        }
        a.run(a.vault.rename_folder(
            Device::path("Projects"),
            Device::path("Work"),
            RenameOptions::default(),
        ))
        .unwrap();
        a.settle();
        b.run(b.vault.delete(ob, DeleteMode::Trash)).unwrap();
        b.settle();
        attach(&a);
        let report = b.join(&a);
        assert_eq!(report.aliases.get(&ib), Some(&ia));
        assert_eq!(report.aliases.get(&ob), Some(&oa));
        converge(&a, &b);
        for d in [&a, &b] {
            assert_eq!(d.folders(), BTreeSet::from(["Work".to_owned()]));
            if edited {
                assert_eq!(
                    paths(d),
                    BTreeSet::from(["Work/Ideas.md".to_owned(), "Work/Old.md".to_owned()])
                );
                assert_eq!(d.file("Work/Old.md").as_deref(), Some("old\n- A1a\n"));
            } else {
                assert_eq!(paths(d), BTreeSet::from(["Work/Ideas.md".to_owned()]));
            }
        }
        let trashed = if edited { vec![] } else { vec![oa] };
        assert_eq!(report.trashed, trashed);
    }
}

/// The advisor's B2 (P1-02o): B renamed `Projects` to `Work` and joins a vault with no
/// such folder, so its folder is added with its `name` marked as written. C renamed its
/// `Projects` to `Job` and joins next: the folders are paired through `Ideas.md`, and the
/// shared name stays B's, as E32's third case keeps the shared name of a note both
/// renamed. Every device ends with one folder `Work`.
#[test]
fn a_later_joiners_folder_rename_keeps_the_first_joiners() {
    let env = env_at(0x0D32F);
    let a = Device::new(&env, Backend::Memory);
    a.import("Other.md", b"other\n");
    let b = later_joiner(
        &env,
        "Projects/Ideas.md",
        Before::FolderRenamed,
        "Work/Ideas.md",
    );
    let c = later_joiner(
        &env,
        "Projects/Ideas.md",
        Before::FolderRenamed,
        "Job/Ideas.md",
    );
    attach(&a);
    let reports = join_in_turn(&a, &[&b, &c]);
    assert!(reports[0].through.is_empty());
    assert_eq!(reports[1].through, BTreeSet::from([Device::path("Job")]));
    let snapshot = a.snapshot().0;
    let names: Vec<&Reg<String>> = snapshot.folders.values().map(|f| &f.name).collect();
    assert!(
        matches!(names.as_slice(), [name] if name.value == "Work" && name.base > 0),
        "{names:?}"
    );
    for d in [&a, &b, &c] {
        assert_eq!(d.folders(), BTreeSet::from(["Work".to_owned()]));
        assert_eq!(d.dirs(), BTreeSet::from(["Work".to_owned()]));
        assert_eq!(
            notes_named(d, "Ideas"),
            BTreeSet::from(["Work/Ideas.md".to_owned()])
        );
    }
}

/// The advisor's N10 (P1-02o): a crash at every point of the E32e join, on both
/// backends, with A's rename (B's folder is renamed on storage after the commit) and with
/// B's move (the join writes the shared folder's `parent`, and nothing moves on B's
/// storage). Whenever it stops, B's bytes are in some file; after a restart, and the join
/// again if it had not committed, B ends as the join with no crash leaves it.
#[test]
fn a_folder_renamed_before_the_join_crash_sweep() {
    for (backend, by_b, to) in [
        (Backend::Memory, false, "Work"),
        (Backend::Colocated, false, "Work"),
        (Backend::Memory, true, "Archive/Projects"),
        (Backend::Colocated, true, "Archive/Projects"),
    ] {
        let what = format!("{backend:?}, by B {by_b}");
        let (a, mut b, _) = renamed_folder(0x0D_32E1, backend, by_b, to);
        b.join(&a);
        b.restart();
        let want = mixed_outcome(&b);
        assert_eq!(want.0.len(), E32E.len() + 1, "{what}");
        let mut finished = false;
        let mut points = 0;
        for n in 0..400 {
            let (a, mut b, _) = renamed_folder(0x0D_32E1, backend, by_b, to);
            b.crash_after(n);
            let result = b.run(b.vault.attach_as_joiner(a.everything()));
            let crashed = b.crash.crashed();
            b.revive();
            if crashed {
                points += 1;
                let tree = b.tree();
                for (name, bytes) in E32E {
                    assert!(
                        tree.values().any(|kept| kept.as_slice() == bytes),
                        "{what}, crash at {n}: {name} lost: {tree:?}"
                    );
                }
            } else {
                result.unwrap();
            }
            b.restart();
            if !b.attached() {
                b.join(&a);
                b.restart();
            }
            assert_eq!(mixed_outcome(&b), want, "{what}, crash at {n}");
            assert_eq!(b.op_rows(), 0, "{what}, crash at {n}");
            converge(&a, &b);
            if !crashed {
                finished = true;
                break;
            }
        }
        assert!(finished, "{what}: the sweep never finished");
        // The commit, and after a rename its moves on storage.
        let least = if by_b { 1 } else { 3 };
        assert!(points >= least, "{what}: {points} crash points");
    }
}

/// Folders match by path and the joiner's entries the shared vault lacks join it with
/// their own ids, in the matched folder.
#[test]
fn join_folders_and_unmatched_entries() {
    let env = env_at(0x0D40);
    let (a, b) = two(&env, Backend::Memory);
    let (pa, pb) = import_both(&a, &b, "Projects/Plan.md", "plan\n");
    b.import("Projects/Notes.md", b"notes\n");
    b.import("Archive/Old.md", b"old\n");
    let notes = b.id("Projects/Notes.md");
    let old = b.id("Archive/Old.md");
    attach(&a);
    let report = b.join(&a);
    assert_eq!(report.aliases, BTreeMap::from([(pb, pa)]));
    assert_eq!(b.id("Projects/Notes.md"), notes);
    assert_eq!(b.id("Archive/Old.md"), old);
    let (snapshot, _) = b.snapshot();
    assert_eq!(
        snapshot.files[&notes].parent.value, snapshot.files[&pa].parent.value,
        "Notes.md is in the shared folder"
    );
    converge(&a, &b);
    assert_eq!(
        paths(&a),
        BTreeSet::from([
            "Archive/Old.md".to_owned(),
            "Projects/Notes.md".to_owned(),
            "Projects/Plan.md".to_owned(),
        ])
    );
    assert_eq!(a.folders(), b.folders());
    assert_eq!(a.file("Projects/Notes.md").as_deref(), Some("notes\n"));
}

/// Attachments match by hash: the same bytes are one entry; different bytes make a copy
/// of B's next to the shared one. The shared bytes are not here yet (P4-09 fetches them).
#[test]
fn join_attachments_by_hash() {
    let env = env_at(0x0D41);
    let (a, b) = two(&env, Backend::Memory);
    let (ia, ib) = import_both(&a, &b, "img.png", "\u{1}same");
    a.import("pic.png", b"\x89A");
    b.import("pic.png", b"\x89B");
    let pb = b.id("pic.png");
    let pa = a.id("pic.png");
    attach(&a);
    let (report, events) = join_with_events(&b, &a);
    assert_eq!(report.aliases.get(&ib), Some(&ia));
    assert_eq!(report.aliases.get(&pb), Some(&pa));
    assert_eq!(report.copies.len(), 1);
    assert_eq!(report.copies[0].1.as_str(), "pic (conflict 2026-12-02).png");
    assert_eq!(warnings(&events, ErrorCode::ConflictCopy), 1);
    assert_eq!(
        b.tree(),
        BTreeMap::from([
            ("img.png".to_owned(), b"\x01same".to_vec()),
            (
                "pic (conflict 2026-12-02).png".to_owned(),
                b"\x89B".to_vec()
            ),
        ])
    );
    converge(&a, &b);
    assert_eq!(a.bytes("pic.png").as_deref(), Some(&b"\x89A"[..]));
    assert_eq!(a.bytes("pic (conflict 2026-12-02).png"), None);
    assert_eq!(
        paths(&a),
        BTreeSet::from([
            "img.png".to_owned(),
            "pic (conflict 2026-12-02).png".to_owned(),
            "pic.png".to_owned(),
        ])
    );
}

/// The review's blocking point 2: a matched pair with a document on one side and bytes on
/// the other makes a copy of the joiner's file in its own form, either way round.
#[test]
fn a_document_against_bytes_makes_a_copy() {
    let bytes: &[u8] = b"\xff\xfe not text";
    // B's note held as bytes, A's a document.
    let env = env_at(0x0D42);
    let (a, b) = two(&env, Backend::Memory);
    a.import("Bin.md", b"text\n");
    b.import("Bin.md", bytes);
    let fa = a.id("Bin.md");
    attach(&a);
    let report = b.join(&a);
    assert_eq!(report.copies.len(), 1);
    let (copy, path) = report.copies[0].clone();
    assert_eq!(path.as_str(), "Bin (conflict 2026-12-02).md");
    assert_eq!(b.bytes(path.as_str()).as_deref(), Some(bytes));
    assert_eq!(b.file("Bin.md").as_deref(), Some("text\n"));
    assert!(b.snapshot().0.files[&copy].blob.is_some());
    // A note held as bytes has no text to compare: the views and files are checked.
    for _ in 0..3 {
        exchange(&a, &b);
    }
    assert_eq!(a.view(), b.view());
    assert_eq!(a.text(fa), "text\n");
    assert_eq!(b.text(fa), "text\n");
    assert_eq!(a.bytes(path.as_str()), None, "its bytes come with P4-09");

    // B's note a document, A's held as bytes.
    let env = env_at(0x0D43);
    let (a, b) = two(&env, Backend::Memory);
    a.import("Bin.md", bytes);
    b.import("Bin.md", b"text\n");
    attach(&a);
    let report = b.join(&a);
    assert_eq!(report.copies.len(), 1);
    let (copy, path) = report.copies[0].clone();
    assert_eq!(b.text(copy), "text\n");
    assert_eq!(
        b.tree(),
        BTreeMap::from([(path.as_str().to_owned(), b"text\n".to_vec())])
    );
    for _ in 0..3 {
        exchange(&a, &b);
    }
    assert_eq!(a.view(), b.view());
    assert_eq!(a.bytes("Bin.md").as_deref(), Some(bytes));
    assert_eq!(a.file(path.as_str()).as_deref(), Some("text\n"));
}

/// The review's blocking point 1, on devices: the shared vault holds a written twin
/// group; B's note matches the keeper and takes its text once.
#[test]
fn join_with_twin_groups_in_the_shared_vault() {
    let env = env_at(0x0D44);
    let a = Device::new(&env, Backend::Memory);
    let b = Device::new(&env, Backend::Memory);
    let c = Device::new(&env, Backend::Memory);
    attach(&a);
    attach(&c);
    let ka = a.create("t.md", "#\n");
    c.create("y.md", "y\n");
    let mc = c.create("t.md", "#\n");
    a.append(ka, "- A1a\n");
    c.append(mc, "- C1c\n");
    exchange(&a, &c);
    exchange(&a, &c);
    assert!(a.snapshot().0.files[&mc].marks.contains_key(&ka));
    let text = a.text(ka);
    b.import("t.md", b"#\n");
    let fb = b.id("t.md");
    let report = b.join(&a);
    assert_eq!(report.rule(ka), Some(Rule::R0));
    assert_eq!(report.aliases.get(&fb), Some(&ka));
    assert_eq!(b.text(fb), text);
    assert_eq!(b.text(mc), text);
    converge(&a, &b);
    for marker in ["A1a", "C1c"] {
        assert_eq!(a.text(ka).matches(marker).count(), 1);
    }
}

/// A join is refused on an attached or read-only vault, and while a matched note's
/// shared document is missing (`busy`, nothing changed).
#[test]
fn join_is_refused_when_attached_read_only_or_missing_a_document() {
    let env = env_at(0x0D45);
    let (a, b) = two(&env, Backend::Memory);
    let (fa, fb) = import_both(&a, &b, "Plan.md", "plan\n");
    attach(&a);
    let err = a.try_join(&b).unwrap_err();
    assert_eq!(err.code(), ErrorCode::VaultMismatch);

    let items: Vec<SyncItem> = a
        .everything()
        .into_iter()
        .filter(|item| !matches!(item, SyncItem::Note(id, _) if *id == fa))
        .collect();
    let (view, tree) = (b.view(), b.tree());
    let err = b.run(b.vault.attach_as_joiner(items)).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Busy);
    b.settle();
    assert!(!b.attached());
    assert_eq!((b.view(), b.tree()), (view, tree));
    assert_eq!(b.id("Plan.md"), fb);
    b.join(&a);
    assert!(b.attached());

    let c = Device::with(
        &env,
        Backend::Memory,
        MemoryOptions::default(),
        VaultOptions {
            read_only: true,
            ..VaultOptions::default()
        },
    );
    let err = c.try_join(&a).unwrap_err();
    assert_eq!(err.code(), ErrorCode::ReadOnlyVault);
}

/// The fixture the sweep and the rescan test share: R0 (`Same.md`), R2 (`Hello.md`), R3
/// (`Plan.md`), an attachment copy (`img.png`), E32a's move (`Ideas.md`) and E33's trash
/// (`Old.md`). A is attached; B is not.
fn mixed(seed: u64, backend: Backend) -> (Device, Device) {
    let env = env_at(seed);
    let (a, b) = two(&env, backend);
    import_both(&a, &b, "Same.md", "same\n");
    let (ha, hb) = import_both(&a, &b, "Hello.md", "Hello world\n");
    a.insert(ha, 6, "brave ");
    b.insert(hb, 11, "!");
    a.import("Plan.md", b"# Plan\n");
    a.append(a.id("Plan.md"), "- a\n");
    b.import("Plan.md", b"# Plan\n- b\n");
    a.import("img.png", b"\x89A");
    b.import("img.png", b"\x89B");
    let (ia, _) = import_both(&a, &b, "Ideas.md", "ideas\n");
    a.run(
        a.vault
            .rename(ia, Device::path("Ideas 2025.md"), RenameOptions::default()),
    )
    .unwrap();
    let (_, ob) = import_both(&a, &b, "Old.md", "old\n");
    b.run(b.vault.delete(ob, DeleteMode::Trash)).unwrap();
    a.settle();
    b.settle();
    attach(&a);
    (a, b)
}

/// What the mixed join leaves on B: the visible paths and every file.
fn mixed_outcome(b: &Device) -> (BTreeSet<String>, BTreeMap<String, Vec<u8>>) {
    (paths(b), b.tree())
}

fn mixed_want() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("Same.md".to_owned(), b"same\n".to_vec()),
        ("Hello.md".to_owned(), b"Hello brave world!\n".to_vec()),
        ("Plan.md".to_owned(), b"# Plan\n- a\n".to_vec()),
        (
            "Plan (conflict 2026-12-02).md".to_owned(),
            b"# Plan\n- b\n".to_vec(),
        ),
        (
            "img (conflict 2026-12-02).png".to_owned(),
            b"\x89B".to_vec(),
        ),
        ("Ideas 2025.md".to_owned(), b"ideas\n".to_vec()),
        (".trash/Old.md".to_owned(), b"old\n".to_vec()),
    ])
}

/// The index's files: id and path.
fn indexed(d: &Device) -> BTreeMap<FileId, String> {
    let rows: Vec<(String, String)> = d
        .vault
        .index()
        .read(|c| {
            c.prepare("SELECT file_id, path FROM file")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .unwrap();
    rows.into_iter()
        .map(|(id, path)| (FileId::parse(&id).unwrap(), path))
        .collect()
}

/// Point 3 of the review: a rescan after the join, and a restart, change nothing. The scan
/// finds each file by its record and leaves alone the entries with no file here. The
/// index holds the shared ids.
#[test]
fn a_rescan_after_the_join_changes_nothing() {
    let (a, mut b) = mixed(0x0D46, Backend::Memory);
    b.join(&a);
    assert_eq!(b.tree(), mixed_want());
    assert_eq!(indexed(&b), b.view());
    let before = (b.view(), b.tree(), b.snapshot().0);
    b.run(b.vault.rescan()).unwrap();
    b.settle();
    assert_eq!((b.view(), b.tree(), b.snapshot().0), before);
    b.restart();
    assert_eq!((b.view(), b.tree(), b.snapshot().0), before);
    assert_eq!(indexed(&b), b.view());
    converge(&a, &b);
}

/// Point 6 of the review: a crash at every point of the mixed join, on both backends.
/// Whenever it stops, B's own bytes of `Plan.md` and `img.png` are in some file (the
/// shared file is never written over one not yet moved); after a restart, and the join
/// again if it had not committed, B ends as the join with no crash leaves it.
#[test]
fn join_crash_sweep() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let (a, mut b) = mixed(0x0D47, backend);
        b.join(&a);
        b.restart();
        let want = mixed_outcome(&b);
        assert_eq!(want.1, mixed_want());
        let mut finished = false;
        let mut points = 0;
        for n in 0..400 {
            let (a, mut b) = mixed(0x0D47, backend);
            b.crash_after(n);
            // Not settled: after a crash the vault's tasks fail until the restart.
            let result = b.run(b.vault.attach_as_joiner(a.everything()));
            let crashed = b.crash.crashed();
            b.revive();
            if crashed {
                points += 1;
                let tree = b.tree();
                for own in [&b"# Plan\n- b\n"[..], b"\x89B"] {
                    assert!(
                        tree.values().any(|bytes| bytes == own),
                        "{backend:?}, crash at {n}: {own:?} lost: {tree:?}"
                    );
                }
            } else {
                result.unwrap();
            }
            b.restart();
            if !b.attached() {
                b.join(&a);
                b.restart();
            }
            assert_eq!(mixed_outcome(&b), want, "{backend:?}, crash at {n}");
            assert_eq!(b.op_rows(), 0, "{backend:?}, crash at {n}");
            converge(&a, &b);
            if !crashed {
                finished = true;
                break;
            }
        }
        assert!(finished, "the sweep never finished");
        assert!(points > 10, "{backend:?}: {points} crash points");
    }
}

/// Point 8 of the review: B and C join with the same local notes and both hit R3 on
/// `Plan.md` the same day. The same copies merge as twins; different ones take ` 1`.
/// Nothing is doubled.
#[test]
fn two_joiners() {
    for same in [true, false] {
        let env = env_at(0x0D48);
        let a = Device::new(&env, Backend::Memory);
        let b = Device::new(&env, Backend::Memory);
        let c = Device::new(&env, Backend::Memory);
        a.import("Plan.md", b"# Plan\n");
        a.append(a.id("Plan.md"), "- a\n");
        a.settle();
        b.import("Plan.md", b"# Plan\n- b\n");
        c.import(
            "Plan.md",
            if same {
                b"# Plan\n- b\n"
            } else {
                b"# Plan\n- c\n"
            },
        );
        for d in [&b, &c] {
            d.import("Local.md", b"local\n");
        }
        attach(&a);
        b.join(&a);
        c.join(&a);
        for _ in 0..2 {
            for (p, q) in [(&a, &b), (&b, &c), (&a, &c)] {
                exchange(p, q);
            }
        }
        assert_converged(&a, &b);
        assert_converged(&a, &c);
        let mut want: BTreeSet<String> = ["Plan.md", "Local.md", "Plan (conflict 2026-12-02).md"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        if !same {
            want.insert("Plan (conflict 2026-12-02) 1.md".to_owned());
        }
        assert_eq!(paths(&a), want);
        for d in [&a, &b, &c] {
            let texts: Vec<String> = d.view().keys().map(|id| d.text(*id)).collect();
            for marker in ["- a", "- b", "local"] {
                assert_eq!(
                    texts
                        .iter()
                        .map(|t| t.matches(marker).count())
                        .sum::<usize>(),
                    1,
                    "{marker} in {texts:?}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Random joins

/// `SplitMix64`.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> usize {
        usize::try_from(self.next() % n).unwrap()
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

fn env_number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}

const NAMES: [&str; 5] = ["n0.md", "n1.md", "d/n2.md", "d/n3.md", "e/n4.md"];
const FIRSTS: [&str; 3] = ["Alpha beta\n", "Gamma\nDelta\n", ""];
const ATTACHMENTS: [&str; 2] = ["a0.png", "d/a1.png"];
const BYTES: [&[u8]; 3] = [b"\x89one", b"\x89two", b"\x89three"];

/// What one side's history did to one note, as the test saw it (the model of step 3).
struct Born {
    /// Its first text.
    first: String,
    /// The path it was created at (P1-02s).
    at: String,
    /// Renamed or moved in the app, or under a folder renamed after it was made.
    moved: bool,
}

/// One side's history, as the test saw it.
#[derive(Default)]
struct Side {
    notes: BTreeMap<FileId, Born>,
    /// A rename of a note or a folder succeeded.
    renamed: bool,
    /// The rename of `e` to `f` succeeded.
    folder_renamed: bool,
}

/// One device's provisional history of one random run: imports, edits with unique
/// markers, outside changes, renames, deletes and a folder rename.
fn random_side(d: &Device, rng: &mut Rng, tag: char, next: &mut u32) -> Side {
    let mut side = Side::default();
    // The folder rename draws from its own generator, so that the runs make the cases they
    // made before it was added; so do the entries P1-02o added.
    let mut folder_rng = Rng(rng.0 ^ 0xF01D_E500);
    let mut extra_rng = Rng(rng.0 ^ 0x0E0E_0600);
    for name in NAMES {
        if !rng.chance(70) {
            continue;
        }
        let first = FIRSTS[rng.below(FIRSTS.len() as u64)];
        d.import(name, first.as_bytes());
        let id = d.id(name);
        side.notes.insert(
            id,
            Born {
                first: first.to_owned(),
                at: name.to_owned(),
                moved: false,
            },
        );
        for _ in 0..rng.below(3) {
            *next += 1;
            let marker = format!("{tag}{next}x\n");
            match rng.below(3) {
                0 => d.append(id, &marker),
                1 => d.insert(id, 0, &marker),
                _ => {
                    let mut text = d.text(id);
                    text.push_str(&marker);
                    let path = d.view()[&id].clone();
                    d.import(&path, text.as_bytes());
                }
            }
        }
        match rng.below(10) {
            0 => {
                let to = format!("r{}.md", rng.below(3));
                let renamed = d
                    .run(
                        d.vault
                            .rename(id, Device::path(&to), RenameOptions::default()),
                    )
                    .is_ok();
                if renamed {
                    side.notes.get_mut(&id).unwrap().moved = true;
                    side.renamed = true;
                }
            }
            1 => d.run(d.vault.delete(id, DeleteMode::Trash)).unwrap(),
            _ => {}
        }
        d.settle();
    }
    for name in ATTACHMENTS {
        if rng.chance(60) {
            d.import(name, BYTES[rng.below(3)]);
            if rng.chance(30) {
                d.import(name, BYTES[rng.below(3)]);
            }
        }
    }
    // Entries in `e` (P1-02o): a note whose first text is mostly one of its own, so that
    // step 3 matches it and step 4 pairs the folder through it, and may be empty or another
    // note's; and an attachment, which step 3 cannot match.
    if extra_rng.chance(70) {
        let first = if extra_rng.chance(70) {
            "Epsilon\n"
        } else {
            FIRSTS[extra_rng.below(FIRSTS.len() as u64)]
        };
        d.import("e/n6.md", first.as_bytes());
        side.notes.insert(
            d.id("e/n6.md"),
            Born {
                first: first.to_owned(),
                at: "e/n6.md".to_owned(),
                moved: false,
            },
        );
    }
    if extra_rng.chance(50) {
        d.import("e/a2.png", BYTES[extra_rng.below(3)]);
    }
    record_unrecorded(d, &mut side);
    // A folder renamed, and a note made in it afterwards.
    if folder_rng.chance(25)
        && d.run(d.vault.rename_folder(
            Device::path("e"),
            Device::path("f"),
            RenameOptions::default(),
        ))
        .is_ok()
    {
        d.settle();
        side.renamed = true;
        side.folder_renamed = true;
        for (id, path) in d.view() {
            if path.starts_with("f/")
                && let Some(born) = side.notes.get_mut(&id)
            {
                born.moved = true;
            }
        }
        if folder_rng.chance(50) {
            let first = FIRSTS[folder_rng.below(FIRSTS.len() as u64)];
            d.import("f/n5.md", first.as_bytes());
            side.notes.insert(
                d.id("f/n5.md"),
                Born {
                    first: first.to_owned(),
                    at: "f/n5.md".to_owned(),
                    moved: false,
                },
            );
        }
        // A folder made at the old name (P1-02o, the advisor's Q6): paths first.
        if extra_rng.chance(30) {
            let first = FIRSTS[extra_rng.below(FIRSTS.len() as u64)];
            d.import("e/n7.md", first.as_bytes());
            side.notes.insert(
                d.id("e/n7.md"),
                Born {
                    first: first.to_owned(),
                    at: "e/n7.md".to_owned(),
                    moved: false,
                },
            );
        }
    }
    record_unrecorded(d, &mut side);
    side
}

/// Records the notes `d` shows that `side` lacks, as made where they are, with the first
/// text `d` stored for each (none stored means the note is at its genesis, and its text is
/// it). An outside change read as a delete and a create makes a note anew; none of the runs
/// makes one today, and this keeps a change to the runs from leaving one out of the model.
fn record_unrecorded(d: &Device, side: &mut Side) {
    for (id, path) in d.view() {
        if is_note(&path) && !side.notes.contains_key(&id) {
            let first = d.first_text(id).unwrap_or_else(|| d.doc_text(id));
            side.notes.insert(
                id,
                Born {
                    first,
                    at: path,
                    moved: false,
                },
            );
        }
    }
}

fn is_note(path: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

/// The bytes of the visible attachments.
fn attachment_bytes(d: &Device) -> BTreeSet<Vec<u8>> {
    d.view()
        .values()
        .filter(|path| !is_note(path))
        .filter_map(|path| d.bytes(path))
        .collect()
}

/// The markers in the visible notes.
fn markers(d: &Device) -> Vec<String> {
    let mut out = Vec::new();
    for (id, path) in d.view() {
        if !is_note(&path) {
            continue;
        }
        for line in d.text(id).lines() {
            let line = line.trim_start_matches(|c: char| !c.is_ascii_uppercase());
            if line.len() > 1
                && line.starts_with(['A', 'B', 'C'])
                && line.ends_with('x')
                && line[1..line.len() - 1].chars().all(|c| c.is_ascii_digit())
            {
                out.push(line.to_owned());
            }
        }
    }
    out
}

/// What one random join did, for the statistics.
#[derive(Default)]
struct JoinStats {
    markers: usize,
    rules: BTreeSet<Rule>,
    /// Pairs step 3 could have matched by their genesis that it kept apart: created at two
    /// paths.
    kept_apart: usize,
    /// Of those, pairs with a rename or move on a side (P1-02s fixed Known limit 22).
    kept_apart_moved: usize,
    /// Pairs step 3 matched through a rename or move on one side: created at one path.
    matched_by_rename: usize,
    /// Runs where a third device joined after B.
    third: usize,
    /// Notes of the third device step 3 matched to a note B added and had renamed or moved,
    /// with the third device's note where it was made: matched through the first path step
    /// 5 copied.
    matched_by_first: usize,
    /// Joins where the joiner's folder `e` or `f` and the shared one were at two paths, and
    /// step 4 paired them through a note (P1-02o).
    folders_paired: usize,
    /// Of those at two paths, the joins where nothing paired them (Known limit 30).
    folders_split: usize,
}

/// Step 4 through notes, as the test models it (P1-02o): the folder `e` or `f` each side
/// shows, when it shows one of them only.
fn the_folder(d: &Device) -> Option<String> {
    let dirs: Vec<String> = d
        .folders()
        .into_iter()
        .filter(|p| p == "e" || p == "f")
        .collect();
    match dirs.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// Whether `path` is directly in folder `dir`.
fn in_dir(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| !rest.contains('/'))
}

/// The pair step 4 makes through notes, as the test models it: when the two sides show
/// their folder at two paths (`dirs`, from [`the_folder`]), `Some` of whether a note step
/// 3 matched (in `aliases`, at two paths) is directly in both. Every note in the folders
/// was made there, and none was moved into them, so its vote is known; the runs make no
/// folder below `e`. When paired, step 2 runs again in the pair: an entry of the joiner's
/// still unmatched is matched to the shared one of its name, notes and attachments alike.
fn folder_pair(
    a: &BTreeMap<FileId, String>,
    b: &BTreeMap<FileId, String>,
    dirs: (Option<&str>, Option<&str>),
    aliases: &mut BTreeMap<FileId, Option<FileId>>,
) -> Option<bool> {
    let (Some(x), Some(y)) = dirs else {
        return None;
    };
    if x == y {
        return None;
    }
    let paired = aliases
        .iter()
        .any(|(fb, fa)| fa.is_some_and(|fa| in_dir(&b[fb], y) && in_dir(&a[&fa], x)));
    if paired {
        let taken: BTreeSet<FileId> = aliases.values().flatten().copied().collect();
        let left: BTreeMap<&str, FileId> = a
            .iter()
            .filter(|(id, p)| in_dir(p, x) && !taken.contains(id))
            .map(|(id, p)| (&p[x.len() + 1..], *id))
            .collect();
        for (fb, path) in b {
            if in_dir(path, y)
                && aliases.get(fb).is_none_or(Option::is_none)
                && let Some(fa) = left.get(&path[y.len() + 1..])
            {
                aliases.insert(*fb, Some(*fa));
            }
        }
    }
    Some(paired)
}

/// After the join and the exchanges: one folder at `f` when step 4 paired the two, both
/// otherwise, on every device and on its storage.
fn check_folder_pair(seed: u64, paired: Option<bool>, devices: &[&Device]) {
    let Some(paired) = paired else {
        return;
    };
    for d in devices {
        for dirs in [d.folders(), d.dirs()] {
            let (e, f) = (dirs.contains("e"), dirs.contains("f"));
            assert!(
                f && e != paired,
                "seed {seed}: paired {paired}, folders {dirs:?}"
            );
        }
    }
}

/// The aliases the test expects for B's visible notes, from its own record of both sides: a
/// note at a path A also shows is matched there (step 2, modelled by the exact path: no two
/// names in the runs are equal by key only); otherwise a note whose first text no other
/// unmatched note on either side has is matched to A's note with that text exactly when
/// the two were created at one path (step 3, P1-02s).
fn expected_aliases(
    a: (&Side, &BTreeMap<FileId, String>),
    b: (&Side, &BTreeMap<FileId, String>),
    stats: &mut JoinStats,
) -> BTreeMap<FileId, Option<FileId>> {
    let (side_a, view_a) = a;
    let (side_b, view_b) = b;
    let at_a: BTreeMap<&String, FileId> = view_a.iter().map(|(id, p)| (p, *id)).collect();
    let at_b: BTreeSet<&String> = view_b.values().collect();
    let mut out = BTreeMap::new();
    let mut by_first: BTreeMap<&str, (Vec<FileId>, Vec<FileId>)> = BTreeMap::new();
    for (id, path) in view_b {
        let Some(born) = side_b.notes.get(id) else {
            continue;
        };
        if let Some(to) = at_a.get(path) {
            out.insert(*id, Some(*to));
        } else {
            out.insert(*id, None);
            if !born.first.is_empty() {
                by_first.entry(born.first.as_str()).or_default().1.push(*id);
            }
        }
    }
    for (id, path) in view_a {
        if let Some(born) = side_a.notes.get(id)
            && !at_b.contains(path)
            && !born.first.is_empty()
        {
            by_first.entry(born.first.as_str()).or_default().0.push(*id);
        }
    }
    for (ids_a, ids_b) in by_first.values() {
        if let ([fa], [fb]) = (ids_a.as_slice(), ids_b.as_slice()) {
            let (na, nb) = (&side_a.notes[fa], &side_b.notes[fb]);
            if na.at == nb.at {
                out.insert(*fb, Some(*fa));
                stats.matched_by_rename += 1;
            } else {
                stats.kept_apart += 1;
                if na.moved || nb.moved {
                    stats.kept_apart_moved += 1;
                }
            }
        }
    }
    out
}

/// The vault A and B share after B joined, as the test saw it: A's notes keep their
/// records, a note B matched into one of A's included (its `first` and genesis are A's),
/// and so do the notes B added (step 5 copies B's first path); a copy was made at its path,
/// with its text as its first text.
fn shared_side(a: &Device, side_a: &Side, side_b: &Side) -> Side {
    let mut shared = Side::default();
    for (id, path) in a.view() {
        if !is_note(&path) {
            continue;
        }
        let born = match side_a.notes.get(&id).or_else(|| side_b.notes.get(&id)) {
            Some(born) => Born {
                first: born.first.clone(),
                at: born.at.clone(),
                moved: born.moved || born.at != path,
            },
            None => Born {
                first: a.text(id),
                at: path,
                moved: false,
            },
        };
        shared.notes.insert(id, born);
    }
    shared
}

/// One random join; returns its statistics.
fn join_run(seed: u64) -> JoinStats {
    let env = env_at(0x0D50_0000 + seed);
    let mut rng = Rng(seed);
    let backend = if seed.is_multiple_of(2) {
        Backend::Memory
    } else {
        Backend::Colocated
    };
    let (a, b) = two(&env, backend);
    let mut next = 0;
    let side_a = random_side(&a, &mut rng, 'A', &mut next);
    let side_b = random_side(&b, &mut rng, 'B', &mut next);
    let mut live: BTreeSet<String> = markers(&a).into_iter().chain(markers(&b)).collect();
    let mut own = vec![(&a, attachment_bytes(&a)), (&b, attachment_bytes(&b))];
    let (view_a, view_b) = (a.view(), b.view());
    let mut stats = JoinStats {
        markers: live.len(),
        ..JoinStats::default()
    };
    let mut expected = expected_aliases((&side_a, &view_a), (&side_b, &view_b), &mut stats);
    let (dir_a, dir_b) = (the_folder(&a), the_folder(&b));
    let paired = folder_pair(
        &view_a,
        &view_b,
        (dir_a.as_deref(), dir_b.as_deref()),
        &mut expected,
    );
    match paired {
        Some(true) => stats.folders_paired += 1,
        Some(false) => stats.folders_split += 1,
        None => {}
    }
    attach(&a);
    let report = b.join(&a);
    // Step 4 pairs through notes only a folder renamed on one side (the advisor's N8), and
    // in these runs exactly the one the model pairs.
    let through: BTreeSet<VaultPath> = match (paired, &dir_b) {
        (Some(true), Some(dir)) => BTreeSet::from([Device::path(dir)]),
        _ => BTreeSet::new(),
    };
    assert_eq!(report.through, through, "seed {seed}");
    if !side_a.folder_renamed && !side_b.folder_renamed {
        assert!(report.through.is_empty(), "seed {seed}");
    }
    for (id, to) in &expected {
        assert_eq!(
            report.aliases.get(id),
            to.as_ref(),
            "seed {seed}: B's {} ({:?})",
            view_b[id],
            side_b.notes.get(id).map(|born| &born.first)
        );
    }
    converge(&a, &b);
    check_folder_pair(seed, paired, &[&a, &b]);
    if !side_a.renamed && !side_b.renamed {
        // Nothing renamed: step 3 matched nothing, so every path either side showed is
        // shown, with the copies, less the notes step 6 trashed.
        let trashed: BTreeSet<&String> = report.trashed.iter().map(|id| &view_a[id]).collect();
        let want: BTreeSet<String> = view_a
            .values()
            .chain(view_b.values())
            .filter(|p| !trashed.contains(p))
            .cloned()
            .chain(report.copies.iter().map(|(_, p)| p.as_str().to_owned()))
            .collect();
        for d in [&a, &b] {
            assert_eq!(paths(d), want, "seed {seed}");
        }
    }
    // In a quarter of the runs a third device joins once A and B agree: the random cover of
    // the first path step 5 copies for a note B renamed or moved.
    let mut third_rng = Rng(seed ^ 0x7C1D_0000_0000);
    let c = third_rng.chance(25).then(|| Device::new(&env, backend));
    if let Some(c) = &c {
        let side_c = random_side(c, &mut third_rng, 'C', &mut next);
        live.extend(markers(c));
        own.push((c, attachment_bytes(c)));
        let shared = shared_side(&a, &side_a, &side_b);
        let (view_s, view_c) = (a.view(), c.view());
        let mut expected = expected_aliases(
            (&shared, &view_s),
            (&side_c, &view_c),
            &mut JoinStats::default(),
        );
        let (dir_s, dir_c) = (the_folder(&a), the_folder(c));
        let paired_c = folder_pair(
            &view_s,
            &view_c,
            (dir_s.as_deref(), dir_c.as_deref()),
            &mut expected,
        );
        let report = c.join(&a);
        let through: BTreeSet<VaultPath> = match (paired_c, &dir_c) {
            (Some(true), Some(dir)) => BTreeSet::from([Device::path(dir)]),
            _ => BTreeSet::new(),
        };
        assert_eq!(report.through, through, "seed {seed}: C");
        for (id, to) in &expected {
            assert_eq!(
                report.aliases.get(id),
                to.as_ref(),
                "seed {seed}: C's {} ({:?})",
                view_c[id],
                side_c.notes.get(id).map(|born| &born.first)
            );
            if let Some(to) = to
                && view_s[to] != view_c[id]
                && side_c.notes.get(id).is_some_and(|born| !born.moved)
                && side_b.notes.get(to).is_some_and(|born| born.moved)
            {
                stats.matched_by_first += 1;
            }
        }
        for _ in 0..3 {
            exchange(&a, &b);
            exchange(&a, c);
        }
        assert_converged(&a, &b);
        assert_converged(&a, c);
        check_folder_pair(seed, paired_c, &[&a, &b, c]);
        assert_eq!(c.op_rows(), 0, "seed {seed}");
        stats.third += 1;
    }
    // Each device keeps the bytes it had (another device's come with P4-09).
    for (d, own) in own {
        let tree: BTreeSet<Vec<u8>> = d.tree().into_values().collect();
        for kept in own {
            assert!(tree.contains(&kept), "seed {seed}: {kept:?} lost");
        }
    }
    let after = markers(&a);
    let mut found = BTreeSet::new();
    for marker in &after {
        assert!(found.insert(marker), "seed {seed}: {marker} twice");
    }
    for marker in &live {
        assert!(found.contains(marker), "seed {seed}: {marker} lost");
    }
    assert_eq!(b.op_rows(), 0, "seed {seed}");
    stats.rules = report.rules.values().map(|(rule, _)| *rule).collect();
    stats
}

#[test]
fn join_random_runs() {
    let runs = env_number("ROBSIDIAN_JOIN_RUNS").unwrap_or(64);
    let start = env_number("ROBSIDIAN_JOIN_START").unwrap_or(0);
    let mut all = JoinStats::default();
    for seed in start..start + runs {
        let one = join_run(seed);
        all.markers += one.markers;
        all.rules.extend(one.rules);
        all.kept_apart += one.kept_apart;
        all.kept_apart_moved += one.kept_apart_moved;
        all.matched_by_rename += one.matched_by_rename;
        all.third += one.third;
        all.matched_by_first += one.matched_by_first;
        all.folders_paired += one.folders_paired;
        all.folders_split += one.folders_split;
    }
    eprintln!(
        "{runs} joins: {} markers, rules {:?}, {} pairs kept apart ({} with a rename), {} \
         matched by a rename; {} third joins, {} notes matched through a first path; {} \
         folders paired through a note, {} split",
        all.markers,
        all.rules,
        all.kept_apart,
        all.kept_apart_moved,
        all.matched_by_rename,
        all.third,
        all.matched_by_first,
        all.folders_paired,
        all.folders_split
    );
    if runs >= 64 {
        // The runs reach every rule, with text to lose, and both outcomes of step 3.
        assert_eq!(all.rules.len(), 4, "{:?}", all.rules);
        assert!(
            all.markers >= usize::try_from(runs).unwrap(),
            "{} markers",
            all.markers
        );
        assert!(all.kept_apart > 0 && all.kept_apart_moved > 0 && all.matched_by_rename > 0);
        // Step 4 both pairs a folder renamed on one side through a note and leaves one
        // with no such note split (P1-02o).
        assert!(all.folders_paired > 0 && all.folders_split > 0);
    }
}
