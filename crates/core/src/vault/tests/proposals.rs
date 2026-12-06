//! Agent proposals (docs/design/agent-tools.md, "Test plan"): a proposed edit leaves the
//! note untouched until it is accepted; accept merges it into the note as it is now;
//! reject closes it; the store is bounded, idempotent under a key, and purged with a note
//! deleted for good.

#![allow(
    clippy::many_single_char_names,
    reason = "tests name the texts and proposals by letter"
)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use yrs::{ReadTxn, Transact};

use super::sessions::Editor;
use super::{Backend, Device, env};
use crate::agent::{ProposeEdit, ProposeEditArgs, ToolCallKey, ToolScope};
use crate::api::{
    CoreError, DeleteMode, DocEvent, ErrorCode, Event, FileId, HunkState, Origin, ProposedEdit,
    RenameOptions, VaultOptions,
};
use crate::model::client::full_state;
use crate::model::proposal::{Replacement, apply_hunks, apply_string, locate};
use crate::storage::MemoryOptions;
use crate::vault::proposals;
use crate::vault::{EditRequest, TextEdit};

const PLAN: &str = "# Plan\n- [ ] call Ana\n- [ ] book the train\n\nNotes go here.\n";

fn edit(old: &str, new: &str) -> TextEdit {
    TextEdit {
        old: old.to_owned(),
        new: new.to_owned(),
    }
}

fn request(edits: Vec<TextEdit>, append: Option<&str>) -> EditRequest {
    EditRequest {
        edits,
        append: append.map(str::to_owned),
        summary: Some("Tick the call".to_owned()),
    }
}

fn args(json: serde_json::Value) -> ProposeEditArgs {
    serde_json::from_value(json).expect("arguments")
}

/// Every row of every private-state table, as text.
fn dump(d: &Device) -> BTreeMap<String, Vec<String>> {
    d.run(d.state.read(|conn| {
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut out = BTreeMap::new();
        for table in tables {
            let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\""))?;
            let n = stmt.column_count();
            let rows: Vec<String> = stmt
                .query_map([], |r| {
                    let mut row = Vec::with_capacity(n);
                    for i in 0..n {
                        row.push(format!("{:?}", r.get::<_, rusqlite::types::Value>(i)?));
                    }
                    Ok(row.join("|"))
                })?
                .collect::<Result<_, _>>()?;
            out.insert(table, rows);
        }
        Ok::<_, crate::Error>(out)
    }))
    .expect("dump")
}

/// The tables and rows that differ between two dumps.
fn changed_tables(
    a: &BTreeMap<String, Vec<String>>,
    b: &BTreeMap<String, Vec<String>>,
) -> Vec<String> {
    let mut out: Vec<String> = a
        .keys()
        .chain(b.keys())
        .filter(|t| a.get(*t) != b.get(*t))
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

/// What a note is, everywhere it lives: text, Yjs state, file bytes.
fn note_state(d: &Device, id: FileId, path: &str) -> (String, Vec<u8>, Vec<u8>, Option<Vec<u8>>) {
    let (state, sv) = d.run(async {
        let mut m = d.vault.inner().lock_model().await;
        let note = m.note(id).await.expect("note");
        (
            full_state(&note.doc),
            yrs::updates::encoder::Encode::encode_v1(&note.doc.transact().state_vector()),
        )
    });
    (d.doc_text(id), state, sv, d.bytes(path))
}

fn flush_armed(d: &Device) -> bool {
    super::super::lock(&d.vault.inner().tasks).flush
}

fn propose_tool(d: &Device, key: &str, json: serde_json::Value) -> Result<String, String> {
    let scope = ToolScope::new(d.vault.clone());
    let key = ToolCallKey::new(key).expect("key");
    d.run(ProposeEdit.call(&scope, &key, args(json)))
        .map(|o| o.text().to_owned())
        .map_err(|e| e.message().to_owned())
}

fn only(d: &Device) -> ProposedEdit {
    let mut all = d.run(d.vault.proposals(None)).expect("proposals");
    assert_eq!(all.len(), 1);
    all.remove(0)
}

fn code(e: &crate::Error) -> ErrorCode {
    e.code()
}

#[test]
fn t1_a_proposed_edit_leaves_the_note_untouched() {
    let env = env(1);
    for backend in [Backend::Memory, Backend::Colocated] {
        let mut d = Device::new(&env, backend);
        let id = d.create("Plan.md", PLAN);
        d.settle();
        let editor = Editor::open(&d, id);
        let _ = editor.events(&d);
        let before = note_state(&d, id, "Plan.md");
        let tables = dump(&d);
        assert!(!flush_armed(&d));
        // No outside change is pending: the call makes no merge.
        let mut out = String::new();
        let events = d.events(|d| {
            out = propose_tool(
                d,
                "r1/s/1/0",
                serde_json::json!({
                    "path": "Plan",
                    "edits": [
                        { "old": "- [ ] call Ana", "new": "- [x] call Ana" },
                        { "old": "book the train", "new": "book the 9:10 train" }
                    ],
                    "append": "Asked about dates.\n",
                    "summary": "Tick the call"
                }),
            )
            .expect("proposed");
        });
        assert!(
            out.starts_with("Proposed an edit to Plan.md: 3 changes."),
            "{out}"
        );
        assert!(out.contains("\n-- [ ] call Ana\n+- [x] call Ana"), "{out}");
        assert!(!out.contains(&id.to_string()));
        // The only event is the proposal's own, for the review; none is about the note.
        assert!(
            matches!(events.as_slice(), [Event::ProposalChanged { file_id, .. }] if *file_id == id),
            "no event about the note: {events:?}"
        );
        assert!(editor.events(&d).is_empty(), "no document event");
        assert_eq!(note_state(&d, id, "Plan.md"), before);
        assert!(!d.run(d.vault.inner().model.lock()).dirty.contains(&id));
        assert!(!flush_armed(&d));
        assert!(
            !d.run(d.vault.inner().model.lock())
                .track
                .index_pending
                .contains(&id)
        );
        // The only difference in private state is the proposal's rows.
        assert_eq!(
            changed_tables(&tables, &dump(&d)),
            vec!["ag_hunk".to_owned(), "ag_proposal".to_owned()]
        );
        // The proposed text is the string edit of the arguments: the copy added nothing.
        let p = only(&d);
        let r = d
            .run(d.state.read(move |c| proposals::load(c, p.id)))
            .unwrap()
            .unwrap();
        let reps = vec![
            Replacement {
                old: "- [ ] call Ana".into(),
                new: "- [x] call Ana".into(),
            },
            Replacement {
                old: "book the train".into(),
                new: "book the 9:10 train".into(),
            },
        ];
        let ranges = locate(&r.base, &reps).unwrap();
        assert_eq!(
            apply_hunks(&r.base, &r.hunks, |_| true).unwrap(),
            apply_string(&r.base, &ranges, &reps, "Asked about dates.\n")
        );
        assert_eq!(r.base, PLAN);
        // After the write debounce and a restart: the same, and the proposal still open.
        d.settle();
        assert_eq!(note_state(&d, id, "Plan.md"), before);
        drop(editor);
        d.restart();
        assert_eq!(note_state(&d, id, "Plan.md"), before);
        let p = only(&d);
        assert!(!p.closed);
        assert!(p.hunks.iter().all(|h| h.state == HunkState::Open));
    }
}

#[test]
fn t2_an_accepted_edit_reaches_the_note_the_session_and_the_file() {
    let env = env(2);
    let d = Device::with(
        &env,
        Backend::Memory,
        MemoryOptions::default(),
        VaultOptions::default(),
    );
    d.write_outside("Plan.md", PLAN.replace('\n', "\r\n").as_bytes());
    let mut d = d;
    d.restart();
    let id = d.id("Plan.md");
    let editor = Editor::open(&d, id);
    let _ = editor.events(&d);
    propose_tool(
        &d,
        "r1/s/1/0",
        serde_json::json!({
            "path": "Plan.md",
            "edits": [{ "old": "- [ ] call Ana\r\n", "new": "- [x] call Ana\r\n" }]
        }),
    )
    .expect("proposed");
    let p = only(&d);
    assert_eq!(p.hunks.len(), 1);
    let events = d.events(|d| {
        let done = d.run(d.vault.accept_edit(p.id)).expect("accept");
        assert!(done.closed);
        assert!(done.hunks.iter().all(|h| h.state == HunkState::Accepted));
    });
    let expected = PLAN.replace("- [ ] call Ana", "- [x] call Ana");
    assert_eq!(d.text(id), expected);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::FileChanged { id: f, origin: Origin::Agent } if *f == id)),
        "{events:?}"
    );
    let doc_events = editor.events(&d);
    assert_eq!(doc_events.len(), 1);
    match &doc_events[0] {
        DocEvent::Update { origin, update, .. } => {
            assert_eq!(*origin, Origin::Agent);
            editor.apply(update);
            assert_eq!(editor.string(), expected);
        }
        other => panic!("expected an update, got {other:?}"),
    }
    // The file follows, still with CRLF line endings.
    d.settle();
    assert_eq!(d.file("Plan.md").unwrap(), expected.replace('\n', "\r\n"));
}

#[test]
fn t3_a_rejected_edit_changes_nothing() {
    let env = env(3);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    d.settle();
    let before = note_state(&d, id, "Plan.md");
    let p = d
        .run(
            d.vault
                .propose_edit(id, request(vec![edit("Ana", "Bo")], None), None),
        )
        .unwrap();
    let done = d.run(d.vault.reject_edit(p.id)).unwrap();
    assert!(done.closed);
    assert!(done.hunks.iter().all(|h| h.state == HunkState::Rejected));
    // A later accept returns it as it is.
    let again = d.run(d.vault.accept_edit(p.id)).unwrap();
    assert_eq!(again, done);
    d.settle();
    assert_eq!(note_state(&d, id, "Plan.md"), before);
}

#[test]
fn t4_hunks_in_utf16_with_lead_and_trail() {
    let env = env(4);
    let d = Device::new(&env, Backend::Memory);
    let text = "😀 x 中\nkeep\na 👩\u{200d}💻 b\ncafe\u{301}\n";
    let id = d.create("U.md", text);
    let p = d
        .run(d.vault.propose_edit(
            id,
            EditRequest {
                edits: vec![
                    edit("x", "y"),
                    // Ends inside a ZWJ sequence: the hunk widens to the whole cluster.
                    edit("👩", "🧑"),
                    // Before a combining mark: the hunk takes the mark too.
                    edit("fe", "fE"),
                ],
                append: None,
                summary: None,
            },
            None,
        ))
        .unwrap();
    assert_eq!(p.hunks.len(), 3);
    let h = &p.hunks[0];
    assert_eq!((h.line, h.start, h.end), (1, 3, 4));
    assert_eq!(
        (h.lead.as_str(), h.removed.as_str(), h.inserted.as_str()),
        ("😀 ", "x", "y")
    );
    assert_eq!(h.trail, " 中");
    let h = &p.hunks[1];
    assert_eq!(h.line, 3);
    assert_eq!(h.removed, "👩\u{200d}💻");
    assert_eq!(h.inserted, "🧑\u{200d}💻");
    assert_eq!((h.lead.as_str(), h.trail.as_str()), ("a ", " b"));
    let h = &p.hunks[2];
    assert_eq!(h.removed, "e\u{301}");
    assert_eq!(h.inserted, "E\u{301}");
    // The JSON shape.
    let mut json = serde_json::to_value(&p).unwrap();
    json["id"] = serde_json::json!("…");
    json["fileId"] = serde_json::json!("…");
    assert_eq!(
        json["hunks"][0],
        serde_json::json!({
            "index": 0, "line": 1, "start": 3, "end": 4, "removed": "x", "inserted": "y",
            "lead": "😀 ", "trail": " 中", "state": "open"
        })
    );
    assert_eq!(json["path"], "U.md");
    assert_eq!(json["summary"], serde_json::Value::Null);
    assert_eq!(json["closed"], false);
    // A hunk that ends at a line's start shows the next line as its trail.
    let p = d
        .run(
            d.vault
                .propose_edit(id, request(vec![edit("keep\n", "")], None), None),
        )
        .unwrap();
    assert_eq!(p.hunks[0].removed, "keep\n");
    assert_eq!(p.hunks[0].trail, "a 👩\u{200d}💻 b");
}

#[test]
fn t6_arguments_are_checked_and_errors_hold_no_text() {
    let env = env(6);
    let mut d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    d.write_outside("img.png", b"\x89PNG");
    d.write_outside("bin.md", b"\xff\xfe not utf-8");
    d.write_outside(".obsidian/hidden.md", b"secret\n");
    d.restart();
    let p = |req: EditRequest| d.run(d.vault.propose_edit(id, req, None));
    let err = p(request(vec![edit("nowhere", "x")], None)).unwrap_err();
    assert_eq!(code(&err), ErrorCode::EditNotFound);
    let err = p(request(vec![edit("Ana", "x"), edit("- [ ]", "y")], None)).unwrap_err();
    assert_eq!(code(&err), ErrorCode::EditAmbiguous);
    assert_eq!(CoreError::from(&err).fields().detail, Some("1"));
    let err = p(request(
        vec![edit("call Ana", "x"), edit("Ana\n", "y")],
        None,
    ))
    .unwrap_err();
    assert_eq!(code(&err), ErrorCode::EditOverlap);
    assert_eq!(CoreError::from(&err).fields().detail, Some("0,1"));
    let err = p(request(vec![edit("Ana", "Ana")], None)).unwrap_err();
    assert_eq!(code(&err), ErrorCode::EditNoChange);
    let err = p(request(vec![], None)).unwrap_err();
    assert_eq!(code(&err), ErrorCode::EditNoChange);
    let big = "x".repeat(crate::vault::MAX_NEW_BYTES + 1);
    let err = p(request(vec![], Some(&big))).unwrap_err();
    assert_eq!(code(&err), ErrorCode::EditTooLarge);
    // No message or detail holds note text.
    for e in [
        p(request(vec![edit("nowhere", "x")], None)).unwrap_err(),
        p(request(vec![edit("Ana", "x"), edit("- [ ]", "y")], None)).unwrap_err(),
    ] {
        let core = CoreError::from(&e);
        let f = core.fields();
        assert!(!format!("{} {:?}", f.message, f.detail).contains("Ana"));
    }
    // CRLF in the arguments matches the note's `\n`.
    assert!(
        p(request(
            vec![edit("call Ana\r\n- [ ]", "call Bo\r\n- [ ]")],
            None
        ))
        .is_ok()
    );
    // Through the tool: `.md` added, the reach rule before any lookup, other files.
    let t = |path: &str| {
        propose_tool(
            &d,
            &format!("k/{path}"),
            serde_json::json!({ "path": path, "append": "x\n" }),
        )
    };
    assert!(t("Plan").is_ok());
    assert_eq!(
        t(".obsidian/hidden.md").unwrap_err(),
        "that path is out of reach"
    );
    assert_eq!(
        t(".obsidian/none.md").unwrap_err(),
        "that path is out of reach"
    );
    assert_eq!(t("a/.hidden/x").unwrap_err(), "that path is out of reach");
    assert_eq!(t("img.png").unwrap_err(), "that file is not a note");
    assert!(
        t("bin.md")
            .unwrap_err()
            .starts_with("that note cannot be edited")
    );
    assert_eq!(
        t("Missing.md").unwrap_err(),
        "there is no note at that path"
    );
    let e = propose_tool(
        &d,
        "k/amb",
        serde_json::json!({ "path": "Plan.md", "edits": [{ "old": "- [ ]", "new": "x" }] }),
    )
    .unwrap_err();
    assert_eq!(
        e,
        "edit 1: the old text is in the note more than once; add more of the text around it"
    );
    // Overlapping occurrences count.
    let aaa = d.create("A.md", "aaa\n");
    let err = d
        .run(
            d.vault
                .propose_edit(aaa, request(vec![edit("aa", "b")], None), None),
        )
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::EditAmbiguous);
}

#[test]
fn t8_accept_after_an_edit_elsewhere_keeps_both() {
    let env = env(8);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let p = d
        .run(
            d.vault
                .propose_edit(id, request(vec![edit("call Ana", "call Bo")], None), None),
        )
        .unwrap();
    // The user edits another line.
    let at = u32::try_from(PLAN.find("Notes").unwrap()).unwrap();
    d.insert(id, at, "My ");
    assert_eq!(
        d.run(d.vault.proposal(p.id)).unwrap().hunks[0].state,
        HunkState::Open
    );
    d.run(d.vault.accept_edit(p.id)).unwrap();
    assert_eq!(
        d.text(id),
        PLAN.replace("call Ana", "call Bo")
            .replace("Notes", "My Notes")
    );
}

#[test]
fn t9_accept_after_an_edit_of_the_same_line_is_stale() {
    let env = env(9);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let p = d
        .run(d.vault.propose_edit(
            id,
            request(
                vec![edit("call Ana", "call Bo"), edit("Notes", "Thoughts")],
                None,
            ),
            None,
        ))
        .unwrap();
    assert_eq!(p.hunks.len(), 2);
    // The user changes the line hunk 0 replaces.
    let at = u32::try_from(PLAN.find("Ana").unwrap()).unwrap();
    d.insert(id, at + 3, "lia");
    let before = d.text(id);
    let err = d.run(d.vault.accept_edit(p.id)).unwrap_err();
    assert_eq!(code(&err), ErrorCode::ProposalStale);
    assert_eq!(CoreError::from(&err).fields().detail, Some("0"));
    assert_eq!(d.text(id), before);
    let now = d.run(d.vault.proposal(p.id)).unwrap();
    assert_eq!(now.hunks[0].state, HunkState::Stale);
    assert_eq!(now.hunks[1].state, HunkState::Open);
    assert!(!now.closed);
}

#[test]
fn t10_the_same_change_made_by_the_user_is_accepted_as_it_is() {
    let env = env(10);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let p = d
        .run(
            d.vault
                .propose_edit(id, request(vec![edit("Ana", "Bo")], None), None),
        )
        .unwrap();
    let at = u32::try_from(PLAN.find("Ana").unwrap()).unwrap();
    d.edit(id, |t, txn| {
        yrs::Text::remove_range(t, txn, at, 3);
        yrs::Text::insert(t, txn, at, "Bo");
    });
    let done = d.run(d.vault.accept_edit(p.id)).unwrap();
    assert!(done.closed);
    assert_eq!(d.text(id), PLAN.replace("Ana", "Bo"));
}

#[test]
fn t11_outside_changes_are_merged_as_a_read_merges_them() {
    let env = env(11);
    let options = MemoryOptions {
        external_writers: true,
        ..MemoryOptions::default()
    };
    let d = Device::with(&env, Backend::Memory, options, VaultOptions::default());
    let id = d.create("Plan.md", PLAN);
    d.settle();
    // An outside change pending before the call: merged with origin Disk, never Agent,
    // and the proposal's base is the merged text.
    let outside = PLAN.replace("Notes", "Outside notes");
    d.write_outside("Plan.md", outside.as_bytes());
    let mut out = Ok(String::new());
    let events = d.events(|d| {
        out = propose_tool(
            d,
            "k/1",
            serde_json::json!({ "path": "Plan.md", "edits": [{ "old": "Ana", "new": "Bo" }] }),
        );
    });
    out.unwrap();
    assert!(events.iter().all(|e| !matches!(
        e,
        Event::FileChanged {
            origin: Origin::Agent,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::FileChanged {
            origin: Origin::Disk,
            ..
        }
    )));
    assert_eq!(d.doc_text(id), outside);
    let p = only(&d);
    let r = d
        .run(d.state.read(move |c| proposals::load(c, p.id)))
        .unwrap()
        .unwrap();
    assert_eq!(r.base, outside);
    // An outside change after the proposal, before accept: both kept.
    d.settle();
    let later = outside.replace("# Plan", "# Plan B");
    d.write_outside("Plan.md", later.as_bytes());
    d.run(d.vault.accept_edit(p.id)).unwrap();
    assert_eq!(d.text(id), later.replace("Ana", "Bo"));
}

#[test]
fn t12_rename_delete_and_a_note_that_turned_into_bytes() {
    let env = env(12);
    let options = MemoryOptions {
        external_writers: true,
        ..MemoryOptions::default()
    };
    let d = Device::with(&env, Backend::Memory, options, VaultOptions::default());
    let id = d.create("Plan.md", PLAN);
    let p = d
        .run(
            d.vault
                .propose_edit(id, request(vec![edit("Ana", "Bo")], None), None),
        )
        .unwrap();
    // Renamed between propose and accept: accept still finds it.
    d.run(
        d.vault
            .rename(id, Device::path("Moved.md"), RenameOptions::default()),
    )
    .unwrap();
    assert_eq!(
        d.run(d.vault.proposal(p.id)).unwrap().path.as_str(),
        "Moved.md"
    );
    d.run(d.vault.accept_edit(p.id)).unwrap();
    assert_eq!(d.text(id), PLAN.replace("Ana", "Bo"));
    // A note whose file is not UTF-8 any more: accept is refused.
    let q = d
        .run(
            d.vault
                .propose_edit(id, request(vec![edit("Notes", "N")], None), None),
        )
        .unwrap();
    d.settle();
    d.write_outside("Moved.md", b"\xff\xfe");
    let _ = d.run(d.vault.read_text(id));
    let err = d.run(d.vault.accept_edit(q.id)).unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotEditable);
    // Deleted for good: its proposals go, open and closed, with their texts.
    let n = d.create("Other.md", PLAN);
    let r = d
        .run(
            d.vault
                .propose_edit(n, request(vec![edit("Ana", "Bo")], None), None),
        )
        .unwrap();
    d.run(d.vault.delete(n, DeleteMode::Permanent)).unwrap();
    let err = d.run(d.vault.proposal(r.id)).unwrap_err();
    assert_eq!(code(&err), ErrorCode::Proposal);
    let rows = d.run(d.state.read(move |c| {
        c.query_row(
            "SELECT count(*) FROM ag_proposal WHERE file_id = ?1",
            [n.to_string()],
            |r| r.get::<_, i64>(0),
        )
        .map_err(crate::Error::from)
    }));
    assert_eq!(rows.unwrap(), 0);
    // Trashed, not deleted for good: kept, and accept finds no note.
    let t = d.create("Trash me.md", PLAN);
    let s = d
        .run(
            d.vault
                .propose_edit(t, request(vec![edit("Ana", "Bo")], None), None),
        )
        .unwrap();
    d.run(d.vault.delete(t, DeleteMode::Trash)).unwrap();
    assert!(d.run(d.vault.proposal(s.id)).is_ok());
    assert_eq!(
        code(&d.run(d.vault.accept_edit(s.id)).unwrap_err()),
        ErrorCode::File
    );
}

/// A read-only vault shows its proposals and refuses every change to them.
#[test]
fn a_read_only_vault_shows_proposals_and_changes_none() {
    let env = env(0x0612);
    let mut d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let p = d
        .run(
            d.vault
                .propose_edit(id, request(vec![edit("Ana", "Bo")], None), None),
        )
        .unwrap();
    d.settle();
    d.restart_with(VaultOptions {
        read_only: true,
        ..VaultOptions::default()
    });
    assert!(!d.run(d.vault.proposal(p.id)).unwrap().closed);
    let refused = |r: crate::Result<ProposedEdit>| code(&r.unwrap_err());
    assert_eq!(
        refused(d.run(d.vault.accept_edit(p.id))),
        ErrorCode::ReadOnlyVault
    );
    assert_eq!(
        refused(d.run(d.vault.reject_edit(p.id))),
        ErrorCode::ReadOnlyVault
    );
    let again = d
        .vault
        .propose_edit(id, request(vec![edit("train", "bus")], None), None);
    assert_eq!(refused(d.run(again)), ErrorCode::ReadOnlyVault);
    assert_eq!(d.text(id), PLAN);
    assert_eq!(d.run(d.vault.proposals(None)).unwrap().len(), 1);
}

/// The advisor's B1 (review 2), on E29's setup: the join gives B's note the shared id. Its
/// proposal moves with it in the join's transaction, so it is still open, listed and
/// counted under the shared id, also after a restart, and can be accepted.
#[test]
fn a_proposal_made_before_a_join_follows_its_note() {
    let env = super::join::env_at(0x0629);
    let a = Device::new(&env, Backend::Memory);
    let mut b = Device::new(&env, Backend::Memory);
    a.import("Plan.md", b"# Plan\n");
    let fa = a.id("Plan.md");
    a.append(fa, "- a\n");
    a.settle();
    b.import("Plan.md", b"# Plan\n- a\n");
    let fb = b.id("Plan.md");
    let p = b
        .run(
            b.vault
                .propose_edit(fb, request(vec![edit("- a", "- b")], None), None),
        )
        .unwrap();
    super::join::attach(&a);
    b.join(&a);
    let open_for = |d: &Device, f: FileId| {
        d.run(async {
            d.vault
                .inner()
                .model
                .lock()
                .await
                .track
                .proposals
                .open_for(f, |x| x)
        })
    };
    for round in 0..2 {
        let q = b.run(b.vault.proposal(p.id)).unwrap();
        assert!(!q.closed, "round {round}");
        assert_eq!(
            q.file_id, fa,
            "round {round}: the stored id is the shared one"
        );
        assert_eq!(b.run(b.vault.proposals(Some(fa))).unwrap().len(), 1);
        assert_eq!(b.run(b.vault.proposals(Some(fb))).unwrap().len(), 1);
        assert_eq!(
            open_for(&b, fa),
            1,
            "round {round}: the per-note cap counts it"
        );
        b.restart();
    }
    b.run(b.vault.accept_edit(p.id)).unwrap();
    assert_eq!(b.text(fa), "# Plan\n- b\n");
}

/// A twin merge after a proposal leaves its stored id on the member: it is still listed
/// and counted under the keeper.
#[test]
fn a_proposal_made_before_a_twin_merge_is_found_under_the_keeper() {
    let (a, b, k, l) = super::twins::merged_on_a(0x0614);
    let p = b
        .run(
            b.vault
                .propose_edit(l, request(vec![], Some("More.\n")), None),
        )
        .unwrap();
    assert_eq!(p.file_id, l);
    crate::vault::testkit::send(&a, &b, false);
    b.settle();
    assert_eq!(b.snapshot().1.resolve(l), k, "B merged the twins");
    assert_eq!(b.run(b.vault.proposals(Some(k))).unwrap().len(), 1);
    assert_eq!(b.run(b.vault.proposals(Some(l))).unwrap().len(), 1);
    let counted = b.run(async {
        let m = b.vault.inner().model.lock().await;
        m.track
            .proposals
            .open_for(k, |f| crate::vault::ops::resolve_for_doc(&m, f))
    });
    assert_eq!(counted, 1);
}

/// The advisor's B3 (review 2): accept with a hunk list, public since P3-09
/// (`Vault::accept_edit_hunks`). Hunk 1 first, then hunk 0: the states, the note and the file follow.
#[test]
fn the_core_accepts_chosen_hunks_in_any_order() {
    let env = env(0x0630);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let p = d
        .run(d.vault.propose_edit(
            id,
            request(
                vec![
                    edit("call Ana", "call Bo"),
                    edit("book the train", "book the bus"),
                ],
                None,
            ),
            None,
        ))
        .unwrap();
    assert_eq!(p.hunks.len(), 2);
    let accept = |list: Vec<u32>| d.run(d.vault.accept_edit_hunks(p.id, list));
    let states = |q: &ProposedEdit| q.hunks.iter().map(|h| h.state).collect::<Vec<_>>();
    let q = accept(vec![1]).unwrap();
    assert_eq!(states(&q), [HunkState::Open, HunkState::Accepted]);
    assert!(!q.closed);
    let half = PLAN.replace("book the train", "book the bus");
    assert_eq!(d.text(id), half);
    // The user edits the line hunk 1 wrote; hunk 0 still goes in.
    let edited = half.replace("the bus", "the night bus");
    d.edit(id, |t, txn| {
        let at = u32::try_from(edited.find("night").unwrap()).unwrap();
        yrs::Text::insert(t, txn, at, "night ");
    });
    assert_eq!(d.text(id), edited);
    // An index out of range is refused; one already accepted is skipped.
    assert_eq!(code(&accept(vec![2]).unwrap_err()), ErrorCode::BadMessage);
    let q = accept(vec![0, 1]).unwrap();
    assert_eq!(states(&q), [HunkState::Accepted, HunkState::Accepted]);
    assert!(q.closed);
    let all = edited.replace("call Ana", "call Bo");
    assert_eq!(d.text(id), all);
    d.settle();
    assert_eq!(d.file("Plan.md").unwrap(), all);
}

/// P3-09's check, in the core: accepting part of a proposal writes only that part. Three
/// hunks; the middle one is accepted and the note is the base plus that hunk and nothing
/// else; after an edit elsewhere another one is accepted; the rest is rejected. The
/// editor's session hears each accept as an `Agent` update, and a change it sends back
/// (what an undo is) is a normal local edit.
#[test]
fn accept_part_writes_only_that_part() {
    let env = env(0x0931);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let mut editor = Editor::open(&d, id);
    let p = d
        .run(d.vault.propose_edit(
            id,
            request(
                vec![
                    edit("call Ana", "call Bo"),
                    edit("book the train", "book the bus"),
                    edit("Notes go here.", "Notes live here."),
                ],
                None,
            ),
            None,
        ))
        .unwrap();
    assert_eq!(p.hunks.len(), 3);
    let states = |q: &ProposedEdit| q.hunks.iter().map(|h| h.state).collect::<Vec<_>>();

    // The middle hunk only. The review hears of it.
    let events = d.events(|d| {
        d.run(d.vault.accept_edit_hunks(p.id, vec![1])).unwrap();
    });
    let changed = |events: &[Event]| {
        events
            .iter()
            .filter(|e| matches!(e, Event::ProposalChanged { id: i, file_id } if *i == p.id && *file_id == id))
            .count()
    };
    assert_eq!(changed(&events), 1, "{events:?}");
    let q = d.run(d.vault.proposal(p.id)).unwrap();
    assert_eq!(
        states(&q),
        [HunkState::Open, HunkState::Accepted, HunkState::Open]
    );
    assert!(!q.closed);
    let first = PLAN.replace("book the train", "book the bus");
    assert_eq!(d.text(id), first);
    assert_eq!(editor.receive(&d), [Origin::Agent]);
    assert_eq!(editor.string(), first);
    d.settle();
    assert_eq!(d.file("Plan.md").unwrap(), first);

    // The user edits a line no hunk touches; the first hunk still goes in, the third waits.
    d.insert(id, 2, "My ");
    let typed = first.replacen("# Plan", "# My Plan", 1);
    assert_eq!(d.text(id), typed);
    let q = d.run(d.vault.accept_edit_hunks(p.id, vec![0])).unwrap();
    assert_eq!(
        states(&q),
        [HunkState::Accepted, HunkState::Accepted, HunkState::Open]
    );
    let second = typed.replace("call Ana", "call Bo");
    assert_eq!(d.text(id), second);
    assert_eq!(d.run(d.vault.proposal(p.id)).unwrap(), q);

    // Reject the rest: the note is not touched.
    let events = d.events(|d| {
        d.run(d.vault.reject_edit(p.id)).unwrap();
    });
    assert_eq!(changed(&events), 1, "{events:?}");
    let q = d.run(d.vault.proposal(p.id)).unwrap();
    assert_eq!(
        states(&q),
        [
            HunkState::Accepted,
            HunkState::Accepted,
            HunkState::Rejected
        ]
    );
    assert!(q.closed);
    assert_eq!(d.text(id), second);
    // A closed proposal takes no more; an empty list changes nothing.
    assert_eq!(d.run(d.vault.accept_edit_hunks(p.id, vec![2])).unwrap(), q);
    assert_eq!(d.text(id), second);
}

/// The editor's undo of an accepted part: the editor sends the reverse as an ordinary update.
/// The core takes it as a local edit, other sessions hear it as `Local`, and the proposal's
/// other hunks can still be accepted afterwards.
#[test]
fn an_accepted_part_is_undone_by_an_ordinary_editor_update() {
    let env = env(0x0932);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let mut editor = Editor::open(&d, id);
    let mut other = Editor::open(&d, id);
    let p = d
        .run(d.vault.propose_edit(
            id,
            request(
                vec![
                    edit("call Ana", "call Bo"),
                    edit("book the train", "book the bus"),
                ],
                None,
            ),
            None,
        ))
        .unwrap();
    d.run(d.vault.accept_edit_hunks(p.id, vec![1])).unwrap();
    assert_eq!(editor.receive(&d), [Origin::Agent]);
    assert_eq!(other.receive(&d), [Origin::Agent]);

    // What Ctrl-Z does in the editor: the accepted text goes, the old text comes back.
    let at = u32::try_from(PLAN.find("the train").unwrap() + 4).unwrap();
    let update = editor.replace_at(at, 3, "train");
    editor.send(&d, update).unwrap();
    assert_eq!(d.text(id), PLAN);
    assert_eq!(other.receive(&d), [Origin::Local]);
    assert_eq!(other.string(), PLAN);
    assert!(editor.receive(&d).is_empty(), "never its own update back");

    // The proposal still says hunk 1 was accepted, and hunk 0 still goes in against the
    // note as it is now.
    let q = d.run(d.vault.proposal(p.id)).unwrap();
    assert_eq!(q.hunks[1].state, HunkState::Accepted);
    assert_eq!(q.hunks[0].state, HunkState::Open);
    d.run(d.vault.accept_edit_hunks(p.id, vec![0])).unwrap();
    assert_eq!(d.text(id), PLAN.replace("call Ana", "call Bo"));
}

/// A proposal on a twin group's member goes to the keeper, as reads and edits do.
#[test]
fn t13_a_proposal_on_a_twin_goes_to_the_keeper() {
    let (a, _b, k, l) = super::twins::merged_on_a(0x0613);
    let p = a
        .run(
            a.vault
                .propose_edit(l, request(vec![], Some("More.\n")), None),
        )
        .unwrap();
    assert_eq!(p.file_id, k);
    assert_eq!(a.run(a.vault.proposals(Some(l))).unwrap().len(), 1);
    a.run(a.vault.accept_edit(p.id)).unwrap();
    assert_eq!(a.text(k), "#\nMore.\n");
}

/// Polls two futures together.
pub(super) fn join2<A: core::future::Future, B: core::future::Future>(
    a: A,
    b: B,
) -> impl core::future::Future<Output = (A::Output, B::Output)> {
    let mut a = Box::pin(a);
    let mut b = Box::pin(b);
    let (mut ra, mut rb) = (None, None);
    core::future::poll_fn(move |cx| {
        if ra.is_none()
            && let Poll::Ready(v) = a.as_mut().poll(cx)
        {
            ra = Some(v);
        }
        if rb.is_none()
            && let Poll::Ready(v) = b.as_mut().poll(cx)
        {
            rb = Some(v);
        }
        if ra.is_some() && rb.is_some() {
            Poll::Ready((ra.take().unwrap(), rb.take().unwrap()))
        } else {
            Poll::Pending
        }
    })
}

#[test]
fn t14_accept_runs_once() {
    let env = env(14);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let p = d
        .run(
            d.vault
                .propose_edit(id, request(vec![], Some("Added.\n")), None),
        )
        .unwrap();
    let (a, b) = d.run(join2(d.vault.accept_edit(p.id), d.vault.accept_edit(p.id)));
    assert!(a.unwrap().closed && b.unwrap().closed);
    assert_eq!(d.text(id), format!("{PLAN}Added.\n"));
    d.run(d.vault.accept_edit(p.id)).unwrap();
    assert_eq!(d.text(id), format!("{PLAN}Added.\n"));
}

#[test]
fn t15_a_crash_at_the_accept_applies_all_or_nothing() {
    for n in 0..3 {
        let env = env(15);
        let mut d = Device::new(&env, Backend::Memory);
        let id = d.create("Plan.md", PLAN);
        d.settle();
        let p = d
            .run(
                d.vault
                    .propose_edit(id, request(vec![], Some("Added.\n")), None),
            )
            .unwrap();
        d.crash_after(n);
        let _ = d.run(d.vault.accept_edit(p.id));
        d.revive();
        d.restart();
        let text = d.text(id);
        let q = d.run(d.vault.proposal(p.id)).unwrap();
        if q.closed {
            assert_eq!(text, format!("{PLAN}Added.\n"), "n = {n}");
        } else {
            assert_eq!(text, PLAN, "n = {n}");
            d.run(d.vault.accept_edit(p.id)).unwrap();
        }
        assert_eq!(d.text(id), format!("{PLAN}Added.\n"), "n = {n}");
        d.settle();
        assert_eq!(d.file("Plan.md").unwrap(), format!("{PLAN}Added.\n"));
    }
}

#[test]
fn t16_a_key_makes_one_proposal() {
    let env = env(16);
    let mut d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let key = Some("r1/s/2/0".to_owned());
    let req = || request(vec![edit("Ana", "Bo")], None);
    let a = d.run(d.vault.propose_edit(id, req(), key.clone())).unwrap();
    let b = d.run(d.vault.propose_edit(id, req(), key.clone())).unwrap();
    assert_eq!(a.id, b.id);
    let (c, e) = d.run(join2(
        d.vault.propose_edit(id, req(), Some("r1/s/2/1".to_owned())),
        d.vault.propose_edit(id, req(), Some("r1/s/2/1".to_owned())),
    ));
    assert_eq!(c.unwrap().id, e.unwrap().id);
    assert_eq!(d.run(d.vault.proposals(Some(id))).unwrap().len(), 2);
    // The same key with other arguments is refused.
    let err = d
        .run(
            d.vault
                .propose_edit(id, request(vec![edit("Ana", "Cy")], None), key.clone()),
        )
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::KeyReused);
    // After a restart, and once closed: the same proposal.
    d.restart();
    d.run(d.vault.reject_edit(a.id)).unwrap();
    let again = d.run(d.vault.propose_edit(id, req(), key.clone())).unwrap();
    assert_eq!(again.id, a.id);
    assert!(again.closed);
    // A week later the closed one is pruned at open.
    env.advance(Duration::from_hours(8 * 24));
    d.restart();
    assert_eq!(
        code(&d.run(d.vault.proposal(a.id)).unwrap_err()),
        ErrorCode::Proposal
    );
    assert_eq!(d.run(d.vault.proposals(Some(id))).unwrap().len(), 1);
}

#[test]
fn caps_bound_the_store() {
    let env = env(17);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    for i in 0..crate::vault::MAX_OPEN_PER_NOTE {
        d.run(
            d.vault
                .propose_edit(id, request(vec![], Some(&format!("{i}\n"))), None),
        )
        .unwrap();
    }
    let err = d
        .run(
            d.vault
                .propose_edit(id, request(vec![], Some("more\n")), None),
        )
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooManyProposals);
    // Rejecting one makes room.
    let first = d.run(d.vault.proposals(Some(id))).unwrap()[0].id;
    d.run(d.vault.reject_edit(first)).unwrap();
    assert!(
        d.run(
            d.vault
                .propose_edit(id, request(vec![], Some("more\n")), None)
        )
        .is_ok()
    );
    // The vault's cap.
    let mut made = crate::vault::MAX_OPEN_PER_NOTE;
    let mut k = 0;
    while made < crate::vault::MAX_OPEN_PER_VAULT {
        let n = d.create(&format!("N{k}.md"), "x\n");
        for _ in 0..4 {
            if made < crate::vault::MAX_OPEN_PER_VAULT {
                d.run(d.vault.propose_edit(n, request(vec![], Some("y\n")), None))
                    .unwrap();
                made += 1;
            }
        }
        k += 1;
    }
    let n = d.create("Last.md", "x\n");
    let err = d
        .run(d.vault.propose_edit(n, request(vec![], Some("y\n")), None))
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooManyProposals);
}

#[test]
fn t17_the_schema_and_the_sample_arguments() {
    let schema: serde_json::Value = serde_json::from_str(ProposeEdit::SCHEMA).expect("schema");
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["required"], serde_json::json!(["path"]));
    let props = schema["properties"].as_object().unwrap();
    let mut names: Vec<&str> = props.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(names, ["append", "edits", "path", "summary"]);
    assert_eq!(
        schema["properties"]["edits"]["maxItems"],
        serde_json::json!(crate::vault::MAX_EDITS)
    );
    let a = args(serde_json::json!({
        "path": "Plan.md",
        "edits": [{ "old": "a", "new": "b" }],
        "append": "c",
        "summary": "d"
    }));
    assert_eq!(a.edits.len(), 1);
    let minimal = args(serde_json::json!({ "path": "Plan.md" }));
    assert!(minimal.edits.is_empty() && minimal.append.is_none());
    assert!(
        serde_json::from_value::<ProposeEditArgs>(serde_json::json!({ "path": "x", "other": 1 }))
            .is_err()
    );
    assert_eq!(ProposeEdit::NAME, "vault_propose_edit");
    assert!(
        ProposeEdit::NAME
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    );
}

#[test]
fn t18_a_replayed_tool_call_returns_the_same_output() {
    let env = env(18);
    let d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    let call = || {
        propose_tool(
            &d,
            "r9/s/1/0",
            serde_json::json!({ "path": "Plan.md", "edits": [{ "old": "Ana", "new": "Bo" }] }),
        )
        .unwrap()
    };
    assert_eq!(call(), call());
    assert_eq!(d.run(d.vault.proposals(None)).unwrap().len(), 1);
}

/// The boundary the advisor's N10 asks to check: the tools name neither the vault module
/// nor its handle. They reach the vault through `ToolScope` only.
#[test]
fn tools_reach_the_vault_through_the_scope_only() {
    let source = include_str!("../../agent/tools.rs");
    let code: String = source
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!code.contains("crate::vault"));
    assert!(!code.contains("super::super"));
    let words = code.split(|c: char| !(c.is_alphanumeric() || c == '_'));
    assert!(
        words
            .clone()
            .all(|w| w != "Vault" && w != "VaultInner" && w != "Model")
    );
}

#[test]
fn a_new_vault_is_at_state_schema_version_4() {
    let env = env(19);
    let d = Device::new(&env, Backend::Colocated);
    let version: i64 = d
        .run(d.state.read(|c| {
            c.query_row("PRAGMA user_version", [], |r| r.get(0))
                .map_err(crate::Error::from)
        }))
        .unwrap();
    assert_eq!(version, 4);
    let _ = Arc::clone(&d.env);
}
