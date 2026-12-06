//! The agent's other tools and the proposals of new kinds (row P3-06b,
//! docs/design/agent-tools.md, "Create and move" and "The other tools"). Each tool has a
//! schema test (the schema agrees with what the arguments' types accept and refuse) and a
//! replay test (the same idempotency key gives the same answer, also after a restart). A
//! create and a move are proposals the user accepts or rejects: they change nothing until
//! then, accept is all or nothing, and a conflict refuses with `proposalStale`.

#![allow(
    clippy::many_single_char_names,
    reason = "tests name the proposals and notes by letter"
)]

use serde_json::{Value, json};

use super::{Backend, Device, env};
use crate::agent::{
    BoardMoveCard, BoardMoveCardArgs, BoardRead, BoardReadArgs, ProposeEdit, ProposeEditArgs,
    ReplayClass, TOOLS, TaskSetStatus, TaskSetStatusArgs, TasksList, TasksListArgs, ToolCallKey,
    ToolOutput, ToolScope, VaultCreateNote, VaultCreateNoteArgs, VaultLink, VaultLinkArgs,
    VaultMoveNote, VaultMoveNoteArgs, VaultQuery, VaultQueryArgs, VaultRead, VaultReadArgs,
    VaultSearch, VaultSearchArgs, VaultTag, VaultTagArgs,
};
use crate::api::{
    DeleteMode, ErrorCode, Event, FileKind, HunkState, Origin, ProposalId, ProposedChange,
    ProposedEdit, VaultOptions,
};
use crate::markdown::parse_note;
use crate::storage::MemoryOptions;

// ---- a dispatcher for the tests: name and JSON arguments to a tool call ----

/// What P3-07's dispatcher will do: find the tool by its wire name, read its arguments
/// (unknown fields refused) and call it.
fn dispatch(d: &Device, name: &str, key: &str, args: Value) -> Result<ToolOutput, String> {
    let scope = ToolScope::new(d.vault.clone());
    let key = ToolCallKey::new(key).map_err(|e| e.message().to_owned())?;
    let bad = |e: serde_json::Error| format!("bad arguments: {e}");
    let fail = |e: crate::agent::ToolError| e.message().to_owned();
    match name {
        "vault_search" => {
            let a: VaultSearchArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(VaultSearch.call(&scope, &key, a)).map_err(fail)
        }
        "vault_read" => {
            let a: VaultReadArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(VaultRead.call(&scope, &key, a)).map_err(fail)
        }
        "vault_propose_edit" => {
            let a: ProposeEditArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(ProposeEdit.call(&scope, &key, a)).map_err(fail)
        }
        "vault_tag" => {
            let a: VaultTagArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(VaultTag.call(&scope, &key, a)).map_err(fail)
        }
        "vault_link" => {
            let a: VaultLinkArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(VaultLink.call(&scope, &key, a)).map_err(fail)
        }
        "vault_create_note" => {
            let a: VaultCreateNoteArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(VaultCreateNote.call(&scope, &key, a)).map_err(fail)
        }
        "vault_move_note" => {
            let a: VaultMoveNoteArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(VaultMoveNote.call(&scope, &key, a)).map_err(fail)
        }
        "tasks_list" => {
            let a: TasksListArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(TasksList.call(&scope, &key, a)).map_err(fail)
        }
        "board_read" => {
            let a: BoardReadArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(BoardRead.call(&scope, &key, a)).map_err(fail)
        }
        "vault_query" => {
            let a: VaultQueryArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(VaultQuery.call(&scope, &key, a)).map_err(fail)
        }
        "task_set_status" => {
            let a: TaskSetStatusArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(TaskSetStatus.call(&scope, &key, a)).map_err(fail)
        }
        "board_move_card" => {
            let a: BoardMoveCardArgs = serde_json::from_value(args).map_err(bad)?;
            d.run(BoardMoveCard.call(&scope, &key, a)).map_err(fail)
        }
        other => Err(format!("no tool {other}")),
    }
}

fn ok(d: &Device, name: &str, key: &str, args: Value) -> ToolOutput {
    dispatch(d, name, key, args).unwrap_or_else(|e| panic!("{name} failed: {e}"))
}

fn proposals(d: &Device) -> Vec<ProposedEdit> {
    d.run(d.vault.proposals(None)).expect("proposals")
}

/// The one proposal still open.
fn only(d: &Device) -> ProposedEdit {
    let mut all: Vec<_> = proposals(d).into_iter().filter(|p| !p.closed).collect();
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

fn code(e: &crate::Error) -> ErrorCode {
    e.code()
}

fn accept(d: &Device, id: ProposalId) -> crate::Result<ProposedEdit> {
    d.run(d.vault.accept_edit(id))
}

fn exists(d: &Device, path: &str) -> bool {
    d.run(d.vault.id_for_path(&Device::path(path)))
        .expect("id_for_path")
        .is_some()
}

// ---- a small JSON Schema validator: the keywords the tools' schemas use ----

fn valid(schema: &Value, v: &Value) -> bool {
    let Some(s) = schema.as_object() else {
        return true;
    };
    if let Some(t) = s.get("type").and_then(Value::as_str) {
        let matches = match t {
            "string" => v.is_string(),
            "integer" => v.is_i64() || v.is_u64(),
            "boolean" => v.is_boolean(),
            "object" => v.is_object(),
            "array" => v.is_array(),
            other => panic!("the validator does not know type {other}"),
        };
        if !matches {
            return false;
        }
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array)
        && !e.contains(v)
    {
        return false;
    }
    let num = |k: &str| s.get(k).and_then(Value::as_i64);
    if let Some(text) = v.as_str() {
        let n = i64::try_from(text.chars().count()).unwrap();
        if num("minLength").is_some_and(|m| n < m) || num("maxLength").is_some_and(|m| n > m) {
            return false;
        }
    }
    if let Some(n) = v.as_i64()
        && (num("minimum").is_some_and(|m| n < m) || num("maximum").is_some_and(|m| n > m))
    {
        return false;
    }
    if let Some(list) = v.as_array() {
        let n = i64::try_from(list.len()).unwrap();
        if num("minItems").is_some_and(|m| n < m) || num("maxItems").is_some_and(|m| n > m) {
            return false;
        }
        if let Some(item) = s.get("items")
            && !list.iter().all(|x| valid(item, x))
        {
            return false;
        }
    }
    if let Some(obj) = v.as_object() {
        let props = s.get("properties").and_then(Value::as_object);
        if let Some(req) = s.get("required").and_then(Value::as_array)
            && !req.iter().all(|r| obj.contains_key(r.as_str().unwrap()))
        {
            return false;
        }
        for (k, x) in obj {
            match props.and_then(|p| p.get(k)) {
                Some(sub) => {
                    if !valid(sub, x) {
                        return false;
                    }
                }
                None => {
                    if s.get("additionalProperties") == Some(&Value::Bool(false)) {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// What the arguments' types accept: the JSON reads into them and their own bounds hold.
fn accepts(name: &str, args: &Value) -> bool {
    match name {
        "vault_search" => serde_json::from_value::<VaultSearchArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        "vault_read" => serde_json::from_value::<VaultReadArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        "vault_propose_edit" => serde_json::from_value::<ProposeEditArgs>(args.clone()).is_ok(),
        "vault_tag" => {
            serde_json::from_value::<VaultTagArgs>(args.clone()).is_ok_and(|a| a.validate().is_ok())
        }
        "vault_link" => serde_json::from_value::<VaultLinkArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        "vault_create_note" => serde_json::from_value::<VaultCreateNoteArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        "vault_move_note" => serde_json::from_value::<VaultMoveNoteArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        "tasks_list" => serde_json::from_value::<TasksListArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        "board_read" => serde_json::from_value::<BoardReadArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        "vault_query" => serde_json::from_value::<VaultQueryArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        "task_set_status" => serde_json::from_value::<TaskSetStatusArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        "board_move_card" => serde_json::from_value::<BoardMoveCardArgs>(args.clone())
            .is_ok_and(|a| a.validate().is_ok()),
        other => panic!("no tool {other}"),
    }
}

fn spec(name: &str) -> Value {
    let s = TOOLS.iter().find(|t| t.name == name).expect("tool");
    serde_json::from_str(s.schema).expect("the schema is JSON")
}

/// The schema and the arguments' types agree on every sample, and each sample is judged as
/// the test says.
fn agree(name: &str, samples: &[(Value, bool)]) {
    let schema = spec(name);
    for (args, want) in samples {
        assert_eq!(valid(&schema, args), *want, "{name}: the schema on {args}");
        assert_eq!(
            accepts(name, args),
            *want,
            "{name}: the arguments on {args}"
        );
    }
}

fn long(n: usize) -> String {
    "a".repeat(n)
}

#[test]
fn the_tools_are_listed_with_valid_schemas() {
    let names: Vec<&str> = TOOLS.iter().map(|t| t.name).collect();
    assert_eq!(
        names,
        [
            "vault_search",
            "vault_read",
            "vault_propose_edit",
            "vault_tag",
            "vault_link",
            "vault_create_note",
            "vault_move_note",
            "tasks_list",
            "board_read",
            "vault_query",
            "task_set_status",
            "board_move_card",
        ]
    );
    for t in &TOOLS {
        assert!(
            t.name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "{}",
            t.name
        );
        assert_ne!(t.description.len(), 0);
        let schema: Value = serde_json::from_str(t.schema).expect("JSON");
        assert_eq!(schema["type"], "object", "{}", t.name);
        assert_eq!(schema["additionalProperties"], false, "{}", t.name);
        let props = schema["properties"].as_object().unwrap();
        for r in schema["required"].as_array().into_iter().flatten() {
            assert!(props.contains_key(r.as_str().unwrap()), "{}", t.name);
        }
        // The model is told what each property is.
        for (k, v) in props {
            assert!(v.get("description").is_some(), "{}.{k}", t.name);
        }
    }
    let replay = |n: &str| TOOLS.iter().find(|t| t.name == n).unwrap().replay;
    assert_eq!(replay("vault_search"), ReplayClass::Read);
    assert_eq!(replay("vault_read"), ReplayClass::Read);
    for read in ["tasks_list", "board_read", "vault_query"] {
        assert_eq!(replay(read), ReplayClass::Read, "{read}");
    }
    for keyed in [
        "vault_propose_edit",
        "vault_tag",
        "vault_link",
        "vault_create_note",
        "vault_move_note",
        "task_set_status",
        "board_move_card",
    ] {
        assert_eq!(replay(keyed), ReplayClass::Keyed, "{keyed}");
    }
    let safe = [
        VaultSearch::REPLAY_SAFE,
        VaultRead::REPLAY_SAFE,
        VaultTag::REPLAY_SAFE,
        VaultLink::REPLAY_SAFE,
        VaultCreateNote::REPLAY_SAFE,
        VaultMoveNote::REPLAY_SAFE,
        TasksList::REPLAY_SAFE,
        BoardRead::REPLAY_SAFE,
        VaultQuery::REPLAY_SAFE,
        TaskSetStatus::REPLAY_SAFE,
        BoardMoveCard::REPLAY_SAFE,
    ];
    assert!(safe.iter().all(|s| *s));
}

#[test]
fn schema_vault_search() {
    agree(
        "vault_search",
        &[
            (json!({"query": "plan"}), true),
            (json!({"query": "plan", "limit": 50}), true),
            (json!({"query": "plan", "limit": 1}), true),
            (json!({"query": long(256)}), true),
            (json!({"query": long(257)}), false),
            (json!({"query": ""}), false),
            (json!({"query": "plan", "limit": 0}), false),
            (json!({"query": "plan", "limit": 51}), false),
            (json!({"query": "plan", "limit": "ten"}), false),
            (json!({"limit": 5}), false),
            (json!({"query": "plan", "path": "x"}), false),
            (json!({"query": 7}), false),
            (json!([]), false),
        ],
    );
}

#[test]
fn schema_vault_read() {
    agree(
        "vault_read",
        &[
            (json!({"path": "Plan.md"}), true),
            (
                json!({"path": "Plan.md", "view": "text", "from_line": 3}),
                true,
            ),
            (
                json!({"path": "Projects", "view": "tree", "depth": 3}),
                true,
            ),
            (json!({"view": "tree"}), true),
            (json!({"path": "Plan.md", "view": "metadata"}), true),
            (json!({"path": long(1024)}), true),
            (json!({"path": long(1025)}), false),
            (json!({"path": "x", "view": "graph"}), false),
            (json!({"path": "x", "view": 3}), false),
            (json!({"path": "x", "from_line": 0}), false),
            (json!({"path": "x", "depth": 0, "view": "tree"}), false),
            (json!({"path": "x", "depth": 4, "view": "tree"}), false),
            (json!({"path": "x", "depth": "2", "view": "tree"}), false),
            (json!({"path": 5}), false),
            (json!({"path": "x", "mode": "text"}), false),
        ],
    );
    // What the schema cannot say, the arguments' own check does: which view takes what.
    let tool = |a: Value| {
        serde_json::from_value::<VaultReadArgs>(a)
            .unwrap()
            .validate()
    };
    assert!(tool(json!({})).is_err(), "text needs a path");
    assert!(tool(json!({"view": "metadata"})).is_err());
    assert!(tool(json!({"view": "tree", "from_line": 2})).is_err());
    assert!(tool(json!({"path": "x", "depth": 2})).is_err());
    assert!(tool(json!({"path": "x", "from_line": 2, "view": "metadata"})).is_err());
    assert!(tool(json!({"view": "tree"})).is_ok());
}

#[test]
fn schema_vault_tag() {
    let tags = |n: usize| (0..n).map(|i| format!("t{i}")).collect::<Vec<_>>();
    agree(
        "vault_tag",
        &[
            (json!({"path": "Plan.md", "add": ["a"]}), true),
            (json!({"path": "Plan.md", "remove": ["#a"]}), true),
            (
                json!({"path": "Plan.md", "add": ["a"], "remove": ["b"], "summary": "s"}),
                true,
            ),
            (json!({"path": "Plan.md", "add": tags(16)}), true),
            (json!({"path": "Plan.md", "add": tags(17)}), false),
            (json!({"path": "Plan.md", "remove": tags(17)}), false),
            (json!({"path": "Plan.md", "add": [long(100)]}), true),
            (json!({"path": "Plan.md", "add": [long(101)]}), false),
            (json!({"path": "Plan.md", "add": [""]}), false),
            (json!({"path": "Plan.md", "add": "a"}), false),
            (json!({"path": "Plan.md", "add": [1]}), false),
            (
                json!({"path": "Plan.md", "add": ["a"], "summary": long(501)}),
                false,
            ),
            (json!({"add": ["a"]}), false),
            (json!({"path": "Plan.md", "add": ["a"], "tag": "b"}), false),
        ],
    );
    let check = |a: Value| {
        serde_json::from_value::<VaultTagArgs>(a)
            .unwrap()
            .validate()
    };
    assert!(
        check(json!({"path": "p"})).is_err(),
        "no tag to add or remove"
    );
    assert!(check(json!({"path": "p", "add": ["two words"]})).is_err());
    assert!(check(json!({"path": "p", "add": ["2024"]})).is_err());
    assert!(check(json!({"path": "p", "add": ["a/"]})).is_err());
    assert!(check(json!({"path": "p", "add": ["A"], "remove": ["a"]})).is_err());
    assert_eq!(
        check(json!({"path": "p", "add": [" #Project/Alpha "]}))
            .unwrap()
            .0,
        ["Project/Alpha"]
    );
}

#[test]
fn schema_vault_link() {
    agree(
        "vault_link",
        &[
            (json!({"path": "A.md", "target": "B.md"}), true),
            (
                json!({"path": "A.md", "target": "B", "text": "the plan"}),
                true,
            ),
            (
                json!({"path": "A.md", "target": "B", "text": long(1000)}),
                true,
            ),
            (
                json!({"path": "A.md", "target": "B", "text": long(1001)}),
                false,
            ),
            (json!({"path": "A.md", "target": "B", "text": ""}), false),
            (json!({"path": "A.md"}), false),
            (json!({"target": "B"}), false),
            (json!({"path": "A.md", "target": "B", "alias": "x"}), false),
            (json!({"path": "A.md", "target": 3}), false),
            (json!({"path": long(1025), "target": "B"}), false),
            (
                json!({"path": "A.md", "target": "B", "summary": long(501)}),
                false,
            ),
        ],
    );
    let check = |a: Value| {
        serde_json::from_value::<VaultLinkArgs>(a)
            .unwrap()
            .validate()
    };
    for bad in ["a [[b]]", "x|y", "two\nlines", "]"] {
        assert!(
            check(json!({"path": "A", "target": "B", "text": bad})).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn schema_vault_create_note() {
    agree(
        "vault_create_note",
        &[
            (json!({"path": "New.md", "text": "# New\n"}), true),
            (json!({"path": "New.md", "text": ""}), true),
            (
                json!({"path": "New.md", "text": "x", "summary": "why"}),
                true,
            ),
            (json!({"path": "", "text": "x"}), false),
            (json!({"path": "New.md"}), false),
            (json!({"text": "x"}), false),
            (json!({"path": "New.md", "text": 1}), false),
            (json!({"path": long(1025), "text": "x"}), false),
            (json!({"path": "New.md", "text": "x", "folder": "y"}), false),
            (
                json!({"path": "New.md", "text": "x", "summary": long(501)}),
                false,
            ),
        ],
    );
    // The text bound is in bytes, which the schema cannot say.
    let big = json!({"path": "New.md", "text": "é".repeat(crate::vault::MAX_NEW_BYTES / 2 + 1)});
    assert!(!accepts("vault_create_note", &big));
    let top = json!({"path": "New.md", "text": "é".repeat(crate::vault::MAX_NEW_BYTES / 2)});
    assert!(accepts("vault_create_note", &top));
}

#[test]
fn schema_vault_move_note() {
    agree(
        "vault_move_note",
        &[
            (json!({"from": "A.md", "to": "B/A.md"}), true),
            (json!({"from": "A", "to": "B", "summary": "tidy"}), true),
            (json!({"from": "A.md"}), false),
            (json!({"to": "B.md"}), false),
            (json!({"from": "", "to": "B.md"}), false),
            (json!({"from": "A.md", "to": ""}), false),
            (json!({"from": "A.md", "to": long(1025)}), false),
            (json!({"from": "A.md", "to": 3}), false),
            (
                json!({"from": "A.md", "to": "B.md", "update_links": false}),
                false,
            ),
        ],
    );
}

#[test]
fn schema_vault_propose_edit() {
    agree(
        "vault_propose_edit",
        &[
            (json!({"path": "A.md", "append": "x"}), true),
            (
                json!({"path": "A.md", "edits": [{"old": "a", "new": "b"}]}),
                true,
            ),
            (json!({"path": "A.md", "edits": [{"old": "a"}]}), false),
            (
                json!({"path": "A.md", "edits": [{"old": "a", "new": "b", "x": 1}]}),
                false,
            ),
            (json!({"edits": []}), false),
        ],
    );
    // The bounds are the core's to check when the call is made (`t6`); the schema states
    // them for the model.
    let schema = spec("vault_propose_edit");
    assert!(!valid(
        &schema,
        &json!({"path": "A.md", "edits": [{"old": "", "new": "b"}]})
    ));
    assert!(!valid(
        &schema,
        &json!({"path": "A.md", "summary": long(501)})
    ));
    let many: Vec<Value> = (0..65).map(|_| json!({"old": "a", "new": "b"})).collect();
    assert!(!valid(&schema, &json!({"path": "A.md", "edits": many})));
}

// ---- the proposals of new kinds ----

const PLAN: &str = "# Plan\n- [ ] call Ana\n\nNotes go here.\n";

/// Every row of every private-state table, as text; the tables that differ between two.
fn tables(d: &Device) -> std::collections::BTreeMap<String, Vec<String>> {
    d.run(d.state.read(|conn| {
        let names: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut out = std::collections::BTreeMap::new();
        for table in names {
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

fn changed(
    a: &std::collections::BTreeMap<String, Vec<String>>,
    b: &std::collections::BTreeMap<String, Vec<String>>,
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

fn create(d: &Device, path: &str, text: &str, key: Option<&str>) -> crate::Result<ProposedEdit> {
    d.run(d.vault.propose_create(
        Device::path(path),
        text.to_owned(),
        Some("Because".to_owned()),
        key.map(str::to_owned),
    ))
}

fn mv(d: &Device, from: &str, to: &str, key: Option<&str>) -> crate::Result<ProposedEdit> {
    let id = d.id(from);
    d.run(
        d.vault
            .propose_move(id, Device::path(to), None, key.map(str::to_owned)),
    )
}

#[test]
fn a_proposed_note_does_not_exist_until_it_is_accepted() {
    let env = env(0x6b01);
    for backend in [Backend::Memory, Backend::Colocated] {
        let mut d = Device::new(&env, backend);
        d.create("Plan.md", PLAN);
        d.settle();
        let before = tables(&d);
        let p = create(&d, "Ideas/Trip.md", "# Trip\r\nPack.\r\n", Some("r1/s/1/0")).unwrap();
        d.settle();
        // Only the proposal's tables changed; no note, no file, no folder, no index row.
        assert_eq!(changed(&before, &tables(&d)), ["ag_hunk", "ag_proposal"]);
        assert!(!exists(&d, "Ideas/Trip.md"));
        assert!(d.file("Ideas/Trip.md").is_none());
        assert!(!d.dirs().contains("Ideas"));
        assert_eq!(d.run(d.vault.search("Pack".into(), 10)).unwrap().len(), 0);
        // The review sees it: a create with its path and text, no hunks, open.
        assert_eq!(p.path.as_str(), "Ideas/Trip.md");
        assert!(p.hunks.is_empty() && !p.closed);
        assert_eq!(p.summary.as_deref(), Some("Because"));
        assert_eq!(
            p.change,
            ProposedChange::Create {
                text: "# Trip\nPack.\n".to_owned(),
                state: HunkState::Open
            }
        );
        // It belongs to no note: not listed under one.
        let plan = d.id("Plan.md");
        assert_eq!(d.run(d.vault.proposals(Some(plan))).unwrap().len(), 0);
        assert_eq!(proposals(&d).len(), 1);
        // A restart keeps it, still open, still nothing created.
        d.restart();
        assert_eq!(only(&d).id, p.id);
        assert!(!exists(&d, "Ideas/Trip.md"));
        // Rejected: closed, and still nothing.
        let r = d.run(d.vault.reject_edit(p.id)).unwrap();
        assert!(r.closed);
        assert!(matches!(
            r.change,
            ProposedChange::Create {
                state: HunkState::Rejected,
                ..
            }
        ));
        assert!(!exists(&d, "Ideas/Trip.md"));
        // A decided proposal is not decided again.
        assert!(accept(&d, p.id).unwrap().closed);
        assert!(!exists(&d, "Ideas/Trip.md"));
    }
}

#[test]
fn an_accepted_note_is_created_through_the_vaults_path() {
    let env = env(0x6b02);
    let d = Device::new(&env, Backend::Memory);
    let p = create(&d, "Ideas/Trip.md", "# Trip\nPack.\n", None).unwrap();
    let mut done = None;
    let events = d.events(|d| done = Some(accept(d, p.id).unwrap()));
    let done = done.unwrap();
    assert!(done.closed);
    assert!(matches!(
        done.change,
        ProposedChange::Create {
            state: HunkState::Accepted,
            ..
        }
    ));
    let id = d.id("Ideas/Trip.md");
    assert_eq!(d.text(id), "# Trip\nPack.\n");
    d.settle();
    assert_eq!(d.file("Ideas/Trip.md").as_deref(), Some("# Trip\nPack.\n"));
    assert!(
        events.iter().any(|e| matches!(
            e,
            Event::EntryCreated { entry, origin: Origin::Agent } if entry.path.as_str() == "Ideas/Trip.md"
        )),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ProposalChanged { id, .. } if *id == p.id))
    );
    // Found by search like any note.
    assert_eq!(d.run(d.vault.search("Pack".into(), 10)).unwrap().len(), 1);
    // Accepting twice, and at once, creates it once.
    assert!(accept(&d, p.id).unwrap().closed);
    let q = create(&d, "Two.md", "two\n", None).unwrap();
    let (a, b) = d.run(super::proposals::join2(
        d.vault.accept_edit(q.id),
        d.vault.accept_edit(q.id),
    ));
    assert!(a.unwrap().closed && b.unwrap().closed);
    assert_eq!(d.text(d.id("Two.md")), "two\n");
}

#[test]
fn a_create_is_refused_when_the_path_is_taken_before_and_after() {
    let env = env(0x6b03);
    let d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    // Taken when it is proposed.
    let err = create(&d, "Plan.md", "x", None).unwrap_err();
    assert!(matches!(err, crate::Error::AlreadyExists { .. }));
    let err = create(&d, "plan.MD", "x", None);
    // A case-only difference is a name collision where the storage folds case.
    assert!(
        err.is_ok()
            || matches!(
                err,
                Err(crate::Error::Invalid {
                    code: ErrorCode::NameCollision,
                    ..
                })
            )
    );
    for r in proposals(&d) {
        d.run(d.vault.reject_edit(r.id)).unwrap();
    }
    // Taken after: the user made the note meanwhile.
    let p = create(&d, "Trip.md", "agent's text\n", None).unwrap();
    d.create("Trip.md", "the user's text\n");
    let shown = d.run(d.vault.proposal(p.id)).unwrap();
    assert!(matches!(
        shown.change,
        ProposedChange::Create {
            state: HunkState::Stale,
            ..
        }
    ));
    let err = accept(&d, p.id).unwrap_err();
    assert_eq!(code(&err), ErrorCode::ProposalStale);
    assert_eq!(d.text(d.id("Trip.md")), "the user's text\n");
    // Still open: it can be rejected.
    assert!(!d.run(d.vault.proposal(p.id)).unwrap().closed);
    assert!(d.run(d.vault.reject_edit(p.id)).unwrap().closed);
}

#[test]
fn a_create_into_a_hidden_place_is_out_of_reach() {
    let env = env(0x6b04);
    let d = Device::new(&env, Backend::Memory);
    for path in [".obsidian/x.md", "a/.hidden/x.md", ".trash/x.md"] {
        let err = create(&d, path, "x", None).unwrap_err();
        assert_eq!(code(&err), ErrorCode::OutOfReach, "{path}");
    }
    let err = d
        .run(
            d.vault
                .propose_create(Device::path("a.txt"), "x".into(), None, None),
        )
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotANote);
    let big = "x".repeat(crate::vault::MAX_NEW_BYTES + 1);
    assert_eq!(
        code(&create(&d, "Big.md", &big, None).unwrap_err()),
        ErrorCode::EditTooLarge
    );
    assert_eq!(proposals(&d).len(), 0);
}

#[test]
fn a_crash_at_the_accept_of_a_create_or_a_move_is_all_or_nothing() {
    for n in 0..4 {
        let env = env(0x6b05);
        let mut d = Device::new(&env, Backend::Memory);
        d.create("Plan.md", PLAN);
        d.settle();
        let c = create(&d, "New.md", "new\n", None).unwrap();
        let m = mv(&d, "Plan.md", "Archive/Plan.md", None).unwrap();
        for p in [&c, &m] {
            d.crash_after(n);
            let _ = d.run(d.vault.accept_edit(p.id));
            d.revive();
            d.restart();
            let q = d.run(d.vault.proposal(p.id)).unwrap();
            let done = |d: &Device| {
                if p.id == c.id {
                    exists(d, "New.md")
                } else {
                    exists(d, "Archive/Plan.md") && !exists(d, "Plan.md")
                }
            };
            // Either the change is made and the proposal closed, or neither.
            assert_eq!(done(&d), q.closed, "n = {n}");
            if !q.closed {
                assert!(accept(&d, p.id).unwrap().closed);
            }
            assert!(done(&d), "n = {n}");
            d.settle();
        }
        assert_eq!(d.file("New.md").as_deref(), Some("new\n"));
        assert_eq!(d.file("Archive/Plan.md").as_deref(), Some(PLAN));
        assert!(d.file("Plan.md").is_none());
    }
}

#[test]
fn a_proposed_move_leaves_the_note_where_it_is_until_it_is_accepted() {
    let env = env(0x6b06);
    for backend in [Backend::Memory, Backend::Colocated] {
        let mut d = Device::new(&env, backend);
        let plan = d.create("Plan.md", PLAN);
        d.create("Other.md", "see [[Plan]] and [[Plan|the plan]]\n");
        d.settle();
        let before = tables(&d);
        let p = mv(&d, "Plan.md", "Archive/Roadmap.md", Some("r1/s/1/1")).unwrap();
        d.settle();
        assert_eq!(changed(&before, &tables(&d)), ["ag_hunk", "ag_proposal"]);
        assert_eq!(d.id("Plan.md"), plan);
        assert!(!exists(&d, "Archive/Roadmap.md"));
        assert_eq!(
            d.text(d.id("Other.md")),
            "see [[Plan]] and [[Plan|the plan]]\n"
        );
        assert_eq!(
            p.change,
            ProposedChange::Move {
                from: Device::path("Plan.md"),
                to: Device::path("Archive/Roadmap.md"),
                state: HunkState::Open
            }
        );
        assert_eq!(p.file_id, plan);
        assert_eq!(d.run(d.vault.proposals(Some(plan))).unwrap().len(), 1);
        d.restart();
        assert_eq!(only(&d).id, p.id);
        // Accepted: the note keeps its id, moves, and the links to it follow, in one go.
        let events = d.events(|d| {
            assert!(accept(d, p.id).unwrap().closed);
        });
        assert_eq!(d.id("Archive/Roadmap.md"), plan);
        assert!(!exists(&d, "Plan.md"));
        assert_eq!(d.text(plan), PLAN);
        assert_eq!(
            d.text(d.id("Other.md")),
            "see [[Roadmap]] and [[Roadmap|the plan]]\n"
        );
        d.settle();
        assert_eq!(d.file("Archive/Roadmap.md").as_deref(), Some(PLAN));
        assert!(d.file("Plan.md").is_none());
        assert!(events.iter().any(|e| matches!(
            e,
            Event::EntryRenamed { origin: Origin::Agent, entry, .. } if entry.path.as_str() == "Archive/Roadmap.md"
        )), "{events:?}");
        let after = d.run(d.vault.proposal(p.id)).unwrap();
        assert!(matches!(
            after.change,
            ProposedChange::Move {
                state: HunkState::Accepted,
                ..
            }
        ));
        assert_eq!(after.path.as_str(), "Archive/Roadmap.md");
        // Rejecting a move changes nothing.
        let q = mv(&d, "Archive/Roadmap.md", "Back.md", None).unwrap();
        assert!(d.run(d.vault.reject_edit(q.id)).unwrap().closed);
        assert!(exists(&d, "Archive/Roadmap.md") && !exists(&d, "Back.md"));
        assert!(accept(&d, q.id).unwrap().closed);
        assert!(!exists(&d, "Back.md"));
    }
}

#[test]
fn a_move_is_refused_when_the_target_or_the_source_changed() {
    let env = env(0x6b07);
    let d = Device::new(&env, Backend::Memory);
    let plan = d.create("Plan.md", PLAN);
    // The destination is taken after the proposal.
    let p = mv(&d, "Plan.md", "Moved.md", None).unwrap();
    d.create("Moved.md", "the user's\n");
    let shown = d.run(d.vault.proposal(p.id)).unwrap();
    assert!(matches!(
        shown.change,
        ProposedChange::Move {
            state: HunkState::Stale,
            ..
        }
    ));
    assert_eq!(
        code(&accept(&d, p.id).unwrap_err()),
        ErrorCode::ProposalStale
    );
    assert!(exists(&d, "Plan.md"));
    assert_eq!(d.text(d.id("Moved.md")), "the user's\n");
    d.run(d.vault.reject_edit(p.id)).unwrap();
    // The source moved since: not where the proposal said.
    let q = mv(&d, "Plan.md", "Elsewhere.md", None).unwrap();
    d.run(d.vault.rename(
        plan,
        Device::path("Mine.md"),
        crate::api::RenameOptions::default(),
    ))
    .unwrap();
    let shown = d.run(d.vault.proposal(q.id)).unwrap();
    assert!(matches!(
        shown.change,
        ProposedChange::Move {
            state: HunkState::Stale,
            ..
        }
    ));
    assert_eq!(
        shown.path.as_str(),
        "Mine.md",
        "the note is shown where it is now"
    );
    assert_eq!(
        code(&accept(&d, q.id).unwrap_err()),
        ErrorCode::ProposalStale
    );
    assert!(exists(&d, "Mine.md") && !exists(&d, "Elsewhere.md"));
    d.run(d.vault.reject_edit(q.id)).unwrap();
    // The source went to the trash: accept finds no note; reject still closes.
    let r = mv(&d, "Mine.md", "Gone.md", None).unwrap();
    d.run(d.vault.delete(plan, DeleteMode::Trash)).unwrap();
    assert_eq!(code(&accept(&d, r.id).unwrap_err()), ErrorCode::File);
    assert!(d.run(d.vault.proposal(r.id)).is_ok());
    assert!(d.run(d.vault.reject_edit(r.id)).unwrap().closed);
    // Deleted for good: the proposal goes with the note.
    let t = d.create("Temp.md", "t\n");
    let s = mv(&d, "Temp.md", "Temp2.md", None).unwrap();
    d.run(d.vault.delete(t, DeleteMode::Permanent)).unwrap();
    assert_eq!(
        code(&d.run(d.vault.proposal(s.id)).unwrap_err()),
        ErrorCode::Proposal
    );
}

#[test]
fn a_move_proposal_checks_its_arguments() {
    let env = env(0x6b08);
    let d = Device::new(&env, Backend::Memory);
    let plan = d.create("Plan.md", PLAN);
    d.create("Taken.md", "x\n");
    d.run(
        d.vault
            .write_file(Device::path("pic.png"), vec![1, 2, 3], false, None),
    )
    .unwrap();
    let pic = d.id("pic.png");
    let to = |p: &str| Device::path(p);
    let run = |id, p: &str| d.run(d.vault.propose_move(id, to(p), None, None));
    assert_eq!(
        code(&run(plan, ".obsidian/x.md").unwrap_err()),
        ErrorCode::OutOfReach
    );
    assert_eq!(
        code(&run(plan, "a/.x/y.md").unwrap_err()),
        ErrorCode::OutOfReach
    );
    assert_eq!(
        code(&run(plan, "Plan.md").unwrap_err()),
        ErrorCode::EditNoChange
    );
    assert!(matches!(
        run(plan, "Taken.md").unwrap_err(),
        crate::Error::AlreadyExists { .. }
    ));
    assert_eq!(
        code(&run(plan, "Plan.txt").unwrap_err()),
        ErrorCode::NotANote
    );
    assert_eq!(code(&run(pic, "pic.md").unwrap_err()), ErrorCode::NotANote);
    let missing = crate::api::FileId::parse("0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44").unwrap();
    assert_eq!(code(&run(missing, "x.md").unwrap_err()), ErrorCode::File);
    assert_eq!(proposals(&d).len(), 0);
    assert_eq!(
        d.run(d.vault.entry(pic)).unwrap().kind,
        FileKind::Attachment
    );
}

#[test]
fn the_bounds_and_a_read_only_vault_cover_the_new_kinds() {
    let env = env(0x6b09);
    let mut d = Device::new(&env, Backend::Memory);
    let plan = d.create("Plan.md", PLAN);
    // The vault's cap is shared by every kind.
    for i in 0..crate::vault::MAX_OPEN_PER_VAULT {
        create(&d, &format!("N{i}.md"), "x\n", None).unwrap();
    }
    assert_eq!(
        code(&create(&d, "More.md", "x", None).unwrap_err()),
        ErrorCode::TooManyProposals
    );
    assert_eq!(
        code(&mv(&d, "Plan.md", "M.md", None).unwrap_err()),
        ErrorCode::TooManyProposals
    );
    let first = proposals(&d)[0].id;
    d.run(d.vault.reject_edit(first)).unwrap();
    assert!(mv(&d, "Plan.md", "M.md", None).is_ok());
    // The per-note cap counts moves.
    for r in proposals(&d) {
        d.run(d.vault.reject_edit(r.id)).unwrap();
    }
    for i in 0..crate::vault::MAX_OPEN_PER_NOTE {
        mv(&d, "Plan.md", &format!("M{i}.md"), None).unwrap();
    }
    assert_eq!(
        code(&mv(&d, "Plan.md", "Mx.md", None).unwrap_err()),
        ErrorCode::TooManyProposals
    );
    // Read-only: listed, and no change.
    d.settle();
    d.restart_with(VaultOptions {
        read_only: true,
        ..VaultOptions::default()
    });
    let list: Vec<_> = proposals(&d).into_iter().filter(|p| !p.closed).collect();
    assert_eq!(list.len(), crate::vault::MAX_OPEN_PER_NOTE);
    assert_eq!(
        code(&accept(&d, list[0].id).unwrap_err()),
        ErrorCode::ReadOnlyVault
    );
    assert_eq!(
        code(&create(&d, "RO.md", "x", None).unwrap_err()),
        ErrorCode::ReadOnlyVault
    );
    assert_eq!(
        code(&mv(&d, "Plan.md", "RO.md", None).unwrap_err()),
        ErrorCode::ReadOnlyVault
    );
    assert_eq!(d.id("Plan.md"), plan);
}

// ---- vault_search and vault_read ----

#[test]
fn vault_search_finds_notes_and_hides_what_is_out_of_reach() {
    let env = env(0x6b10);
    let d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", "# Plan\nquarterly roadmap for the team\n");
    d.create("Notes/Roadmap ideas.md", "nothing about it\n");
    let gone = d.create("Old.md", "the roadmap of old\n");
    d.run(d.vault.delete(gone, DeleteMode::Trash)).unwrap();
    d.settle();
    let out = ok(&d, "vault_search", "k/1", json!({"query": "roadmap"}));
    assert!(
        out.text().starts_with("2 results for \"roadmap\":"),
        "{}",
        out.text()
    );
    assert!(out.text().contains("Plan.md: "));
    assert!(out.text().contains("Notes/Roadmap ideas.md: "));
    assert!(
        !out.text().contains("Old.md"),
        "a trashed note is under .trash/"
    );
    assert_eq!(out.sources().len(), 2);
    let one = ok(
        &d,
        "vault_search",
        "k/2",
        json!({"query": "roadmap", "limit": 1}),
    );
    assert!(one.text().starts_with("1 result for"));
    let none = ok(&d, "vault_search", "k/3", json!({"query": "zebra"}));
    assert_eq!(none.text(), "No notes match \"zebra\".");
    assert_eq!(none.sources().len(), 0);
    // No id in anything the model sees.
    assert!(!out.text().contains(&d.id("Plan.md").to_string()));
    let err = dispatch(&d, "vault_search", "k/4", json!({"query": "  "})).unwrap_err();
    assert_eq!(err, "the query is empty");
}

#[test]
fn vault_read_gives_the_note_exactly_and_says_where_it_is() {
    let env = env(0x6b11);
    let d = Device::new(&env, Backend::Memory);
    let text = "# Plan\n- [ ] call Ana\n\nÜber → ✓\nlast line, no break";
    d.create("Plan.md", text);
    // The text is separable from what the tool adds, byte for byte, and `.md` may be left out.
    for path in ["Plan.md", "Plan"] {
        let out = ok(&d, "vault_read", "k/1", json!({"path": path}));
        assert_eq!(out.body(), text);
        let header = out.text().strip_suffix(text).unwrap().trim_end();
        assert_eq!(
            header,
            "Note Plan.md, lines 1 to 5 of 5. The note's text starts on the next line."
        );
        assert_eq!(out.source(), Some(d.id("Plan.md")));
    }
    let from = ok(
        &d,
        "vault_read",
        "k/2",
        json!({"path": "Plan", "from_line": 4}),
    );
    assert_eq!(from.body(), "Über → ✓\nlast line, no break");
    assert!(from.text().starts_with("Note Plan.md, lines 4 to 5 of 5."));
    let err = dispatch(
        &d,
        "vault_read",
        "k/3",
        json!({"path": "Plan", "from_line": 9}),
    )
    .unwrap_err();
    assert!(err.contains("5 lines"), "{err}");
    // Quoting the body into `vault_propose_edit` works.
    let quoted = ok(
        &d,
        "vault_propose_edit",
        "k/4",
        json!({"path": "Plan", "edits": [{"old": "Über → ✓\n", "new": "Done\n"}]}),
    );
    assert!(quoted.text().contains("1 change"));
    // An empty note.
    d.create("Empty.md", "");
    let empty = ok(&d, "vault_read", "k/5", json!({"path": "Empty.md"}));
    assert_eq!(empty.body(), "");
    assert!(empty.text().contains("empty"));
    // A note that is not there, an attachment, a hidden path.
    assert_eq!(
        dispatch(&d, "vault_read", "k/6", json!({"path": "Nope.md"})).unwrap_err(),
        "there is no note at that path"
    );
    d.run(
        d.vault
            .write_file(Device::path("pic.png"), vec![1], false, None),
    )
    .unwrap();
    assert_eq!(
        dispatch(&d, "vault_read", "k/7", json!({"path": "pic.png"})).unwrap_err(),
        "that file is not a note"
    );
    for view in ["text", "metadata", "tree"] {
        assert_eq!(
            dispatch(
                &d,
                "vault_read",
                "k/8",
                json!({"path": ".obsidian/app.json", "view": view})
            )
            .unwrap_err(),
            "that path is out of reach",
            "{view}"
        );
    }
}

#[test]
fn a_long_note_is_read_in_parts_that_add_up_to_the_note() {
    let env = env(0x6b12);
    let d = Device::new(&env, Backend::Memory);
    let line = "0123456789 abcdefghij 0123456789 abcdefghij\n";
    let text = line.repeat(2000);
    assert!(text.len() > crate::agent::read::MAX_READ_BYTES);
    d.create("Long.md", &text);
    let mut got = String::new();
    let mut from = 1;
    for round in 0..5 {
        let out = ok(
            &d,
            "vault_read",
            "k/long",
            json!({"path": "Long", "from_line": from}),
        );
        assert!(out.body().len() <= crate::agent::read::MAX_READ_BYTES);
        assert!(out.body().ends_with('\n'));
        got.push_str(out.body());
        let more = out
            .text()
            .lines()
            .next()
            .unwrap()
            .contains("call again with from_line ");
        if !more {
            assert!(round >= 1, "the first part was cut");
            break;
        }
        let n: usize = out
            .text()
            .split("from_line ")
            .nth(1)
            .unwrap()
            .split('.')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(n, from + out.body().matches('\n').count());
        from = n;
    }
    assert_eq!(got, text);
}

#[test]
fn vault_read_lists_the_tree_and_leaves_out_what_is_hidden() {
    let env = env(0x6b13);
    let options = MemoryOptions {
        external_writers: true,
        ..MemoryOptions::default()
    };
    let d = Device::with(&env, Backend::Memory, options, VaultOptions::default());
    d.create("Root.md", "r\n");
    d.create("A/One.md", "1\n");
    d.create("A/B/Two.md", "2\n");
    d.create("A/B/C/Three.md", "3\n");
    d.run(
        d.vault
            .write_file(Device::path("A/pic.png"), vec![1], false, None),
    )
    .unwrap();
    d.write_outside(".obsidian/app.json", b"{}");
    d.write_outside(".hidden/x.md", b"x");
    d.settle();
    let root = ok(&d, "vault_read", "k/1", json!({"view": "tree"}));
    assert_eq!(root.text(), "Folder /:\nA/\nRoot.md");
    let two = ok(
        &d,
        "vault_read",
        "k/2",
        json!({"view": "tree", "path": "A", "depth": 2}),
    );
    assert_eq!(
        two.text(),
        "Folder A:\nB/\n  C/\n  Two.md\nOne.md\npic.png (attachment)"
    );
    let three = ok(&d, "vault_read", "k/3", json!({"view": "tree", "depth": 3}));
    assert_eq!(
        three.text(),
        "Folder /:\nA/\n  B/\n    C/\n    Two.md\n  One.md\n  pic.png (attachment)\nRoot.md"
    );
    assert!(!three.text().contains("Three.md"), "depth stops at 3");
    assert_eq!(three.sources().len(), 4);
    assert_eq!(
        dispatch(
            &d,
            "vault_read",
            "k/4",
            json!({"view": "tree", "path": "Nope"})
        )
        .unwrap_err(),
        "there is no folder at that path"
    );
    for i in 0..(crate::agent::read::MAX_TREE_LINES + 20) {
        d.create(&format!("Many/N{i:04}.md"), "x\n");
    }
    let many = ok(
        &d,
        "vault_read",
        "k/5",
        json!({"view": "tree", "path": "Many"}),
    );
    assert_eq!(
        many.text().lines().count(),
        1 + crate::agent::read::MAX_TREE_LINES + 1
    );
    assert!(
        many.text()
            .ends_with("read a folder of its own to see the rest")
    );
}

#[test]
fn vault_read_metadata_shows_properties_tags_headings_and_links() {
    let env = env(0x6b14);
    let d = Device::new(&env, Backend::Memory);
    d.create(
        "Plan.md",
        "---\ntitle: The plan\naliases: [Roadmap]\ntags: [work]\nstatus: open\ndue: 2026-12-10\n---\n# Plan\n## Steps\n- [ ] one\n- [x] two\nSee [[Other]] and [[Missing]] #inline\n",
    );
    d.create("Other.md", "back to [[Plan]]\n");
    d.settle();
    let out = ok(
        &d,
        "vault_read",
        "k/1",
        json!({"path": "Plan", "view": "metadata"}),
    );
    let t = out.text();
    for want in [
        "Note Plan.md\n",
        "Size: ",
        "Modified: ",
        "Title: The plan\n",
        "Aliases: Roadmap\n",
        "Tags: #work #inline\n",
        "  status: open\n",
        "  due: 2026-12-10\n",
        "Tasks: 1 open, 1 done\n",
        "  # Plan\n",
        "  ## Steps\n",
        "  Other -> Other.md\n",
        "  Missing -> (no such note)\n",
        "Linked from:\n  Other.md",
    ] {
        assert!(t.contains(want), "{want:?} is not in\n{t}");
    }
    assert!(!t.contains(&d.id("Plan.md").to_string()));
}

// ---- vault_tag ----

fn accepted_text(d: &Device, path: &str) -> String {
    let p = only(d);
    assert!(matches!(p.change, ProposedChange::Edit));
    accept(d, p.id).unwrap();
    d.text(d.id(path))
}

#[test]
fn vault_tag_adds_a_tags_property_and_leaves_the_note_alone() {
    let env = env(0x6b20);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", PLAN);
    let out = ok(
        &d,
        "vault_tag",
        "k/1",
        json!({"path": "Plan", "add": ["project", "#Q4/plan"], "summary": "file it"}),
    );
    assert!(
        out.text()
            .starts_with("Proposed an edit to Plan.md: 1 change."),
        "{}",
        out.text()
    );
    assert_eq!(d.text(id), PLAN, "nothing changes before the user accepts");
    let p = only(&d);
    assert_eq!(p.summary.as_deref(), Some("file it"));
    let text = accepted_text(&d, "Plan.md");
    let meta = parse_note(&text);
    assert_eq!(meta.frontmatter_tags, ["project", "Q4/plan"]);
    assert!(
        text.ends_with(PLAN),
        "the note's own text is kept: {text:?}"
    );
}

#[test]
fn vault_tag_edits_an_existing_property_and_skips_tags_the_note_has() {
    let env = env(0x6b21);
    let d = Device::new(&env, Backend::Memory);
    let original = "---\nstatus: open\ntags:\n  - a\n  - b\n---\nBody with #inline text\n";
    d.create("Plan.md", original);
    // `a` is there already, `INLINE` is there in the text: only `c` is new.
    ok(
        &d,
        "vault_tag",
        "k/1",
        json!({"path": "Plan.md", "add": ["A", "c", "INLINE"]}),
    );
    let text = accepted_text(&d, "Plan.md");
    assert_eq!(parse_note(&text).frontmatter_tags, ["a", "b", "c"]);
    assert!(text.starts_with("---\nstatus: open\n"), "{text}");
    assert!(text.ends_with("---\nBody with #inline text\n"));
    // Nothing to do: the tool says so.
    let err = dispatch(
        &d,
        "vault_tag",
        "k/2",
        json!({"path": "Plan.md", "add": ["c", "inline"]}),
    )
    .unwrap_err();
    assert_eq!(err, "the change leaves the note as it is");
}

#[test]
fn vault_tag_removes_tags_from_the_property_and_the_text() {
    let env = env(0x6b22);
    let d = Device::new(&env, Backend::Memory);
    d.create(
        "Plan.md",
        "---\ntags: [a, b]\n---\nBuy milk #food today\n#food starts a line\nkeep #foodie and #food/fast\n",
    );
    ok(
        &d,
        "vault_tag",
        "k/1",
        json!({"path": "Plan.md", "remove": ["food", "#a"]}),
    );
    let text = accepted_text(&d, "Plan.md");
    let meta = parse_note(&text);
    assert_eq!(meta.frontmatter_tags, ["b"]);
    assert_eq!(
        text.split("---\n").last().unwrap(),
        "Buy milk today\nstarts a line\nkeep #foodie and #food/fast\n"
    );
    // Removing the last tag takes the property out.
    ok(
        &d,
        "vault_tag",
        "k/2",
        json!({"path": "Plan.md", "remove": ["b"]}),
    );
    let text = accepted_text(&d, "Plan.md");
    assert_eq!(parse_note(&text).frontmatter_tags.len(), 0);
    assert!(!text.contains("tags"), "{text}");
}

#[test]
fn vault_tag_refuses_what_it_cannot_do() {
    let env = env(0x6b23);
    let d = Device::new(&env, Backend::Memory);
    d.create("Bad.md", "---\ntags: [a\nnot: closed: yaml\n---\nbody\n");
    d.create("Plan.md", PLAN);
    let err = dispatch(
        &d,
        "vault_tag",
        "k/1",
        json!({"path": "Bad.md", "add": ["x"]}),
    )
    .unwrap_err();
    assert!(err.contains("not valid YAML"), "{err}");
    assert!(
        dispatch(
            &d,
            "vault_tag",
            "k/2",
            json!({"path": "Plan.md", "add": ["two words"]})
        )
        .unwrap_err()
        .contains("is not a tag")
    );
    assert_eq!(
        dispatch(
            &d,
            "vault_tag",
            "k/3",
            json!({"path": ".obsidian/x.md", "add": ["a"]})
        )
        .unwrap_err(),
        "that path is out of reach"
    );
    assert_eq!(
        dispatch(
            &d,
            "vault_tag",
            "k/4",
            json!({"path": "Nope.md", "add": ["a"]})
        )
        .unwrap_err(),
        "there is no note at that path"
    );
    assert_eq!(proposals(&d).len(), 0);
}

// ---- vault_link ----

#[test]
fn vault_link_turns_text_into_a_link_or_adds_one_at_the_end() {
    let env = env(0x6b30);
    let d = Device::new(&env, Backend::Memory);
    d.create(
        "Plan.md",
        "# Plan\nCall Ana tomorrow.\nThen the other thing.\n",
    );
    d.create("People/Ana.md", "Ana\n");
    d.create("Other/Ana.md", "Another Ana\n");
    d.create("Bo.md", "Bo\n");
    d.settle();
    // The name that resolves to the note, the shortest that does.
    ok(
        &d,
        "vault_link",
        "k/1",
        json!({"path": "Plan", "target": "People/Ana", "text": "Ana"}),
    );
    assert_eq!(
        accepted_text(&d, "Plan.md"),
        "# Plan\nCall [[People/Ana|Ana]] tomorrow.\nThen the other thing.\n"
    );
    ok(
        &d,
        "vault_link",
        "k/2",
        json!({"path": "Plan", "target": "Bo", "text": "the other thing"}),
    );
    assert_eq!(
        accepted_text(&d, "Plan.md"),
        "# Plan\nCall [[People/Ana|Ana]] tomorrow.\nThen [[Bo|the other thing]].\n"
    );
    ok(
        &d,
        "vault_link",
        "k/3",
        json!({"path": "Bo", "target": "Plan"}),
    );
    assert_eq!(accepted_text(&d, "Bo.md"), "Bo\n[[Plan]]\n");
    // The name itself.
    d.create("Notes.md", "Talk to Bo about it.\n");
    ok(
        &d,
        "vault_link",
        "k/4",
        json!({"path": "Notes", "target": "Bo", "text": "Bo"}),
    );
    assert_eq!(accepted_text(&d, "Notes.md"), "Talk to [[Bo]] about it.\n");
}

#[test]
fn vault_link_refuses_what_it_cannot_do() {
    let env = env(0x6b31);
    let d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", "See [[Bo]] and Ana and Ana again. A line.\n");
    d.create("Bo.md", "b\n");
    d.create("Ana.md", "a\n");
    d.run(
        d.vault
            .write_file(Device::path("pic.png"), vec![1], false, None),
    )
    .unwrap();
    d.settle();
    let e = |args: Value| dispatch(&d, "vault_link", "k/x", args).unwrap_err();
    assert_eq!(
        e(json!({"path": "Plan", "target": "Ana", "text": "Ana"})),
        "the text is in the note more than once; add more of the text around it"
    );
    assert_eq!(
        e(json!({"path": "Plan", "target": "Ana", "text": "Zed"})),
        "the text is not in the note"
    );
    assert_eq!(
        e(json!({"path": "Plan", "target": "Ana", "text": "Bo"})),
        "that text is already part of a link"
    );
    assert_eq!(
        e(json!({"path": "Plan", "target": "Bo"})),
        "the note already links to that note"
    );
    assert_eq!(
        e(json!({"path": "Plan", "target": "Plan"})),
        "a note cannot be linked to itself"
    );
    assert_eq!(
        e(json!({"path": "Plan", "target": "pic.png"})),
        "that file is not a note"
    );
    assert_eq!(
        e(json!({"path": "Plan", "target": ".trash/x.md"})),
        "that path is out of reach"
    );
    assert_eq!(
        e(json!({"path": "Plan", "target": "Nobody"})),
        "there is no note at that path"
    );
    assert_eq!(proposals(&d).len(), 0);
}

// ---- vault_create_note and vault_move_note ----

#[test]
fn vault_create_note_proposes_a_note_the_user_accepts() {
    let env = env(0x6b40);
    let d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    let out = ok(
        &d,
        "vault_create_note",
        "k/1",
        json!({"path": "Ideas/Trip", "text": "# Trip\r\nPack.\r\n", "summary": "a note for the trip"}),
    );
    assert_eq!(
        out.text(),
        "Proposed a new note at Ideas/Trip.md: 13 characters. The note does not exist until the user accepts it."
    );
    assert!(out.sources().is_empty(), "no note, so no source");
    assert!(!exists(&d, "Ideas/Trip.md"));
    let p = only(&d);
    assert_eq!(p.summary.as_deref(), Some("a note for the trip"));
    accept(&d, p.id).unwrap();
    assert_eq!(d.text(d.id("Ideas/Trip.md")), "# Trip\nPack.\n");
    let e = |args: Value| dispatch(&d, "vault_create_note", "k/x", args).unwrap_err();
    assert_eq!(
        e(json!({"path": "Plan.md", "text": "x"})),
        "a note or folder with that name is already there"
    );
    assert_eq!(
        e(json!({"path": ".obsidian/x", "text": "x"})),
        "that path is out of reach"
    );
    assert_eq!(
        e(json!({"path": "a/.b/x", "text": "x"})),
        "that path is out of reach"
    );
    assert!(
        e(json!({"path": "Big", "text": "x".repeat(crate::vault::MAX_NEW_BYTES + 1)}))
            .contains("64 KiB")
    );
    assert!(e(json!({"path": "N", "text": "x", "summary": "s".repeat(501)})).contains("summary"));
}

#[test]
fn vault_move_note_proposes_a_move_the_user_accepts() {
    let env = env(0x6b41);
    let d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    d.create("Other.md", "see [[Plan]]\n");
    d.settle();
    let out = ok(
        &d,
        "vault_move_note",
        "k/1",
        json!({"from": "Plan", "to": "Archive/Plan 2026", "summary": "tidy"}),
    );
    assert_eq!(
        out.text(),
        "Proposed moving Plan.md to Archive/Plan 2026.md. The note stays where it is until the user accepts it; links to it are updated then."
    );
    assert_eq!(out.source(), Some(d.id("Plan.md")));
    assert!(exists(&d, "Plan.md"));
    accept(&d, only(&d).id).unwrap();
    assert!(exists(&d, "Archive/Plan 2026.md") && !exists(&d, "Plan.md"));
    assert_eq!(d.text(d.id("Other.md")), "see [[Plan 2026]]\n");
    let e = |args: Value| dispatch(&d, "vault_move_note", "k/x", args).unwrap_err();
    assert_eq!(
        e(json!({"from": "Nope", "to": "X"})),
        "there is no note at that path"
    );
    assert_eq!(
        e(json!({"from": "Other", "to": "Other.md"})),
        "the change leaves the note as it is"
    );
    assert_eq!(
        e(json!({"from": "Other", "to": "Archive/Plan 2026"})),
        "a note or folder with that name is already there"
    );
    assert_eq!(
        e(json!({"from": "Other", "to": ".trash/Other"})),
        "that path is out of reach"
    );
    assert_eq!(
        e(json!({"from": ".obsidian/x.md", "to": "Y"})),
        "that path is out of reach"
    );
}

// ---- replay: one key, one answer ----

#[test]
fn reads_replay_to_the_same_answer_also_after_a_restart() {
    let env = env(0x6b50);
    let mut d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    d.create("Notes/Ana.md", "# Ana\nlinks [[Plan]]\n");
    d.settle();
    let calls = [
        ("vault_search", json!({"query": "ana"})),
        ("vault_read", json!({"path": "Plan"})),
        ("vault_read", json!({"view": "tree", "depth": 2})),
        (
            "vault_read",
            json!({"path": "Notes/Ana", "view": "metadata"}),
        ),
    ];
    let first: Vec<ToolOutput> = calls
        .iter()
        .enumerate()
        .map(|(i, (n, a))| ok(&d, n, &format!("run/1/1/{i}"), a.clone()))
        .collect();
    for (i, (n, a)) in calls.iter().enumerate() {
        assert_eq!(
            ok(&d, n, &format!("run/1/1/{i}"), a.clone()),
            first[i],
            "{n}"
        );
    }
    d.restart();
    for (i, (n, a)) in calls.iter().enumerate() {
        assert_eq!(
            ok(&d, n, &format!("run/1/1/{i}"), a.clone()),
            first[i],
            "{n} after a restart"
        );
    }
    // A read makes no proposal and changes nothing.
    assert_eq!(proposals(&d).len(), 0);
    assert_eq!(d.text(d.id("Plan.md")), PLAN);
    assert_eq!(
        TOOLS
            .iter()
            .filter(|t| t.replay == ReplayClass::Read)
            .count(),
        5
    );
}

/// One key, one proposal: the same answer again, after a restart, once the user has
/// decided it, and when the arguments no longer find what they named; other arguments
/// under the key are refused.
fn replays(d: &mut Device, name: &str, args: Value, other: Value, settled: impl Fn(&Device)) {
    let key = format!("run/7/1/{name}");
    let first = ok(d, name, &key, args.clone());
    assert_eq!(ok(d, name, &key, args.clone()), first, "{name}: again");
    assert_eq!(proposals(d).len(), 1, "{name}: one proposal");
    let id = only(d).id;
    assert_eq!(
        dispatch(d, name, &key, other).unwrap_err(),
        "this tool call was made before with other arguments",
        "{name}"
    );
    d.settle();
    d.restart();
    assert_eq!(
        ok(d, name, &key, args.clone()),
        first,
        "{name}: after a restart"
    );
    assert_eq!(only(d).id, id);
    // The user accepts it, and the call is replayed: the first proposal, not a new one.
    accept(d, id).unwrap();
    settled(d);
    assert_eq!(
        ok(d, name, &key, args.clone()),
        first,
        "{name}: once decided"
    );
    assert_eq!(proposals(d).len(), 1, "{name}: still one");
    d.restart();
    assert_eq!(
        ok(d, name, &key, args),
        first,
        "{name}: decided, after a restart"
    );
    assert_eq!(proposals(d).len(), 1);
}

#[test]
fn a_replayed_vault_tag_returns_the_first_proposal() {
    let env = env(0x6b51);
    let mut d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    replays(
        &mut d,
        "vault_tag",
        json!({"path": "Plan.md", "add": ["work"]}),
        json!({"path": "Plan.md", "add": ["home"]}),
        |d| {
            assert_eq!(
                parse_note(&d.text(d.id("Plan.md"))).frontmatter_tags,
                ["work"]
            );
        },
    );
}

#[test]
fn a_replayed_vault_link_returns_the_first_proposal() {
    let env = env(0x6b52);
    let mut d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    d.create("Ana.md", "a\n");
    d.settle();
    replays(
        &mut d,
        "vault_link",
        json!({"path": "Plan.md", "target": "Ana", "text": "Ana"}),
        json!({"path": "Plan.md", "target": "Ana"}),
        // The text is a link now: a new call would find nothing to link.
        |d| assert!(d.text(d.id("Plan.md")).contains("[[Ana]]")),
    );
}

#[test]
fn a_replayed_vault_create_note_returns_the_first_proposal() {
    let env = env(0x6b53);
    let mut d = Device::new(&env, Backend::Memory);
    replays(
        &mut d,
        "vault_create_note",
        json!({"path": "New.md", "text": "new\n"}),
        json!({"path": "New.md", "text": "other\n"}),
        // The path is taken now: a new call would be refused.
        |d| assert!(exists(d, "New.md")),
    );
}

#[test]
fn a_replayed_vault_move_note_returns_the_first_proposal() {
    let env = env(0x6b54);
    let mut d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    replays(
        &mut d,
        "vault_move_note",
        json!({"from": "Plan.md", "to": "Archive/Plan.md"}),
        json!({"from": "Plan.md", "to": "Elsewhere.md"}),
        // `from` names no note now: a new call would find nothing.
        |d| assert!(!exists(d, "Plan.md")),
    );
}

#[test]
fn a_replayed_vault_propose_edit_is_unchanged() {
    let env = env(0x6b55);
    let mut d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    replays(
        &mut d,
        "vault_propose_edit",
        json!({"path": "Plan.md", "edits": [{"old": "Ana", "new": "Bo"}]}),
        json!({"path": "Plan.md", "edits": [{"old": "Ana", "new": "Cy"}]}),
        |d| assert!(d.text(d.id("Plan.md")).contains("Bo")),
    );
}

#[test]
fn two_calls_with_one_key_at_once_make_one_proposal() {
    let env = env(0x6b56);
    let d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", PLAN);
    let scope = ToolScope::new(d.vault.clone());
    let key = ToolCallKey::new("run/9/1/0").unwrap();
    let args = || VaultCreateNoteArgs {
        path: "New.md".to_owned(),
        text: "x\n".to_owned(),
        summary: None,
    };
    let (a, b) = d.run(super::proposals::join2(
        VaultCreateNote.call(&scope, &key, args()),
        VaultCreateNote.call(&scope, &key, args()),
    ));
    assert_eq!(a.unwrap(), b.unwrap());
    assert_eq!(proposals(&d).len(), 1);
}

#[test]
fn the_tools_name_neither_the_vault_module_nor_its_handle() {
    for (file, source) in [
        ("tools.rs", include_str!("../../agent/tools.rs")),
        ("read.rs", include_str!("../../agent/read.rs")),
        ("change.rs", include_str!("../../agent/change.rs")),
        ("anchor.rs", include_str!("../../agent/anchor.rs")),
        ("work.rs", include_str!("../../agent/work.rs")),
    ] {
        let code: String = source
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!code.contains("crate::vault"), "{file}");
        assert!(!code.contains("super::super"), "{file}");
        let mut words = code.split(|c: char| !(c.is_alphanumeric() || c == '_'));
        assert!(
            words.all(|w| w != "Vault" && w != "VaultInner" && w != "Model"),
            "{file}"
        );
    }
}

// ---- tasks, boards and queries (row P5-08) ----

const TASKS: &str = "# Plan\n\n- [ ] call Ana 📅 2026-12-10 ⏫ #work\n- [ ] call Ana 📅 2026-12-10 ⏫ #work\n- [x] done one ✅ 2026-12-01\n- [/] later 📅 2027-01-05 #home/pets\n- [-] dropped\n";

const BOARD: &str = "---\n\nkanban-plugin: board\n\n---\n\n## Todo\n\n- [ ] Write\n- [ ] Ship\n\n\n\n## Doing\n\n- [ ] Test\n\n\n\n## Done\n\n**Complete**\n\n\n\n";

fn rev_of_output(out: &ToolOutput) -> String {
    let text = out.text();
    let at = text.find("rev ").expect("rev") + 4;
    text[at..].split(',').next().unwrap().to_owned()
}

#[test]
fn schema_tasks_list() {
    agree(
        "tasks_list",
        &[
            (json!({}), true),
            (json!({"status": "todo", "limit": 100}), true),
            (json!({"due": "before", "due_date": "2026-12-31"}), true),
            (
                json!({"due": "none", "priority": "high", "tag": "#work", "path": "Plan"}),
                true,
            ),
            (json!({"status": "open"}), false),
            (json!({"due": "soon"}), false),
            (json!({"priority": "urgent"}), false),
            (json!({"limit": 0}), false),
            (json!({"limit": 101}), false),
            (json!({"limit": "ten"}), false),
            (json!({"tag": long(101)}), false),
            (json!({"path": long(1025)}), false),
            (json!({"due": "before", "due_date": "2026-1-3"}), false),
            (json!({"query": "x"}), false),
        ],
    );
    // What a schema cannot say: a date is needed with before, after and on, and only then.
    assert!(!accepts("tasks_list", &json!({"due": "on"})));
    assert!(!accepts("tasks_list", &json!({"due_date": "2026-12-01"})));
    assert!(!accepts(
        "tasks_list",
        &json!({"due": "on", "due_date": "tomorrow!!"})
    ));
}

#[test]
fn schema_board_read() {
    agree(
        "board_read",
        &[
            (json!({"path": "Board.md"}), true),
            (json!({"path": ""}), false),
            (json!({}), false),
            (json!({"path": long(1025)}), false),
            (json!({"path": "B", "lane": 1}), false),
            (json!({"path": 3}), false),
        ],
    );
}

#[test]
fn schema_vault_query() {
    agree(
        "vault_query",
        &[
            (json!({"query": "tag:#a"}), true),
            (
                json!({"query": "a", "order": "path", "limit": 50, "match_case": true}),
                true,
            ),
            (json!({"query": long(1024)}), true),
            (json!({"query": long(1025)}), false),
            (json!({"query": ""}), false),
            (json!({"query": "a", "order": "newest"}), false),
            (json!({"query": "a", "limit": 51}), false),
            (json!({"query": "a", "limit": 0}), false),
            (json!({"query": "a", "match_case": "yes"}), false),
            (json!({"limit": 5}), false),
            (json!({"query": "a", "extra": 1}), false),
        ],
    );
}

#[test]
fn schema_task_set_status() {
    let base = json!({"path": "Plan.md", "line": 3, "text": "call", "status": "x"});
    let with = |k: &str, v: Value| {
        let mut b = base.clone();
        b[k] = v;
        b
    };
    agree(
        "task_set_status",
        &[
            (base.clone(), true),
            (with("status", json!(" ")), true),
            (with("status", json!("/")), true),
            (with("text", json!("")), true),
            (with("summary", json!("done it")), true),
            (with("status", json!("")), false),
            (with("status", json!("xx")), false),
            (with("line", json!(0)), false),
            (with("line", json!("3")), false),
            (with("path", json!("")), false),
            (with("text", json!(long(4097))), false),
            (with("summary", json!(long(501))), false),
            (with("extra", json!(1)), false),
            (json!({"path": "Plan.md", "line": 3, "status": "x"}), false),
            (
                json!({"path": "Plan.md", "text": "a", "status": "x"}),
                false,
            ),
        ],
    );
    // Brackets and line breaks are not statuses; the schema cannot say it.
    for bad in ["[", "]", "\n", "\t"] {
        assert!(
            !accepts("task_set_status", &with("status", json!(bad))),
            "{bad:?}"
        );
    }
}

#[test]
fn schema_board_move_card() {
    let base = json!({"path": "B.md", "rev": "ab", "from_lane": 0, "from_card": 1, "to_lane": 2, "to_card": 0});
    let with = |k: &str, v: Value| {
        let mut b = base.clone();
        b[k] = v;
        b
    };
    agree(
        "board_move_card",
        &[
            (base.clone(), true),
            (with("summary", json!("why")), true),
            (with("to_card", json!(100_000)), true),
            (with("to_card", json!(100_001)), false),
            (with("from_lane", json!(-1)), false),
            (with("from_card", json!("1")), false),
            (with("rev", json!("")), false),
            (with("rev", json!(long(65))), false),
            (with("path", json!("")), false),
            (with("lane", json!(1)), false),
            (
                json!({"path": "B.md", "from_lane": 0, "from_card": 1, "to_lane": 2, "to_card": 0}),
                false,
            ),
            (json!({"path": "B.md", "rev": "ab", "from_lane": 0}), false),
        ],
    );
}

#[test]
fn tasks_list_filters_like_the_panel_and_hides_what_is_out_of_reach() {
    let env = env(0x6b60);
    let d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", TASKS);
    d.create(
        "Other/Misc.md",
        "- [ ] misc\n- [ ] hidden-ish 📅 2026-12-10\n",
    );
    d.create(".secret/Hid.md", "- [ ] hidden task\n");
    d.settle();
    let list = |args: Value| ok(&d, "tasks_list", "k/t", args).text().to_owned();
    let all = list(json!({}));
    assert!(all.starts_with("7 tasks match."), "{all}");
    assert!(
        !all.contains("hidden task") && !all.contains(".secret"),
        "{all}"
    );
    assert!(
        all.contains("Plan.md:3 [ ] call Ana 📅 2026-12-10 ⏫ #work"),
        "{all}"
    );
    // To do includes in progress; cancelled is only in all.
    let todo = list(json!({"status": "todo", "path": "plan"}));
    assert!(todo.starts_with("3 tasks"), "{todo}");
    assert!(
        todo.contains("[/] later") && !todo.contains("dropped"),
        "{todo}"
    );
    assert!(list(json!({"status": "done"})).starts_with("1 task matches"));
    assert!(list(json!({"due": "before", "due_date": "2027-01-01"})).starts_with("3 tasks"));
    assert!(list(json!({"due": "after", "due_date": "2026-12-10"})).contains("later"));
    assert!(list(json!({"due": "on", "due_date": "2026-12-10"})).starts_with("3 tasks"));
    assert!(list(json!({"due": "none"})).starts_with("3 tasks"));
    assert!(list(json!({"priority": "high"})).starts_with("2 tasks"));
    assert!(list(json!({"tag": "#HOME"})).contains("later"));
    assert!(list(json!({"tag": "work"})).starts_with("2 tasks"));
    let cut = list(json!({"limit": 2}));
    assert!(
        cut.contains("the first 2 are shown") && cut.lines().count() == 3,
        "{cut}"
    );
    assert_eq!(list(json!({"tag": "none"})), "No tasks match.");
    assert_eq!(proposals(&d).len(), 0);
}

#[test]
fn board_read_numbers_lanes_and_cards_and_refuses_other_notes() {
    let env = env(0x6b61);
    let d = Device::new(&env, Backend::Memory);
    d.create("Board.md", BOARD);
    d.create("Plain.md", "# hi\n");
    d.create(".hid/Board.md", BOARD);
    d.settle();
    let out = ok(&d, "board_read", "k/b", json!({"path": "Board"}));
    let t = out.text();
    assert!(t.starts_with("Board Board.md, rev "), "{t}");
    assert!(t.contains("3 lanes, 0 archived cards"), "{t}");
    assert!(
        t.contains("\nLane 0: Todo\n  0: [ ] Write\n  1: [ ] Ship"),
        "{t}"
    );
    assert!(t.contains("Lane 1: Doing\n  0: [ ] Test"), "{t}");
    assert!(
        t.contains("Lane 2: Done [complete: cards moved here are checked] - no cards"),
        "{t}"
    );
    let not = dispatch(&d, "board_read", "k/b2", json!({"path": "Plain"})).unwrap_err();
    assert_eq!(not, "that note is not a Kanban board");
    assert_eq!(
        dispatch(&d, "board_read", "k/b3", json!({"path": ".hid/Board"})).unwrap_err(),
        "that path is out of reach"
    );
}

#[test]
fn vault_query_runs_the_language_and_reports_a_bad_query() {
    let env = env(0x6b62);
    let d = Device::new(&env, Backend::Memory);
    d.create("A.md", "---\ntags: [project]\n---\nalpha beta\n");
    d.create("B.md", "alpha only\n");
    d.create(".hid/C.md", "alpha hidden\n");
    d.settle();
    let q = |args: Value| ok(&d, "vault_query", "k/q", args).text().to_owned();
    let hits = q(json!({"query": "alpha", "order": "path"}));
    assert!(hits.starts_with("2 results"), "{hits}");
    assert!(!hits.contains(".hid"), "{hits}");
    let tagged = q(json!({"query": "tag:#project alpha"}));
    assert!(
        tagged.starts_with("1 result ") && tagged.contains("A.md"),
        "{tagged}"
    );
    assert!(q(json!({"query": "nothing-like-this"})).starts_with("No notes match"));
    let bad = dispatch(&d, "vault_query", "k/q2", json!({"query": "alpha )"})).unwrap_err();
    assert!(bad.starts_with("the query does not run:"), "{bad}");
    assert_eq!(proposals(&d).len(), 0);
}

#[test]
fn task_set_status_changes_one_character_after_the_user_accepts() {
    let env = env(0x6b63);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Plan.md", TASKS);
    d.settle();
    // Two lines are the same; the line number tells them apart.
    let out = ok(
        &d,
        "task_set_status",
        "k/s1",
        json!({"path": "Plan", "line": 4, "text": "call Ana 📅 2026-12-10 ⏫ #work", "status": "x", "summary": "called"}),
    );
    assert!(
        out.text()
            .starts_with("Proposed an edit to Plan.md: 1 change."),
        "{}",
        out.text()
    );
    assert_eq!(d.text(id), TASKS, "nothing changes before the user accepts");
    let p = only(&d);
    assert_eq!(p.hunks.len(), 1);
    let text = accepted_text(&d, "Plan.md");
    let want = TASKS.replace(
        "#work\n- [ ] call Ana 📅 2026-12-10 ⏫ #work\n- [x]",
        "#work\n- [x] call Ana 📅 2026-12-10 ⏫ #work\n- [x]",
    );
    assert_eq!(text, want);
    // Reopen it, and put a custom status on another: each touches its one character.
    ok(
        &d,
        "task_set_status",
        "k/s2",
        json!({"path": "Plan.md", "line": 6, "text": "later 📅 2027-01-05 #home/pets", "status": " "}),
    );
    let text = accepted_text(&d, "Plan.md");
    assert_eq!(text, want.replace("- [/] later", "- [ ] later"));
}

#[test]
fn task_set_status_refuses_a_stale_line_and_a_no_op() {
    let env = env(0x6b64);
    let d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", TASKS);
    d.settle();
    let stale = "no task with that line number and text is in the note now; read the tasks again with tasks_list";
    // The text is not on that line, the line is not a task, the note changed since.
    for (line, text) in [
        (3, "call Bo"),
        (1, "Plan"),
        (99, "call Ana 📅 2026-12-10 ⏫ #work"),
    ] {
        let e = dispatch(
            &d,
            "task_set_status",
            "k/x",
            json!({"path": "Plan.md", "line": line, "text": text, "status": "x"}),
        )
        .unwrap_err();
        assert_eq!(e, stale, "{line} {text}");
    }
    let e = dispatch(
        &d,
        "task_set_status",
        "k/y",
        json!({"path": "Plan.md", "line": 5, "text": "done one ✅ 2026-12-01", "status": "x"}),
    )
    .unwrap_err();
    assert_eq!(e, "the change leaves the note as it is");
    // The note changes under the model: the task moves down a line.
    let id = d.id("Plan.md");
    d.insert(id, 0, "new line\n");
    let e = dispatch(&d, "task_set_status", "k/z", json!({"path": "Plan.md", "line": 3, "text": "call Ana 📅 2026-12-10 ⏫ #work", "status": "x"})).unwrap_err();
    assert_eq!(e, stale);
    assert_eq!(proposals(&d).len(), 0);
    assert_eq!(
        dispatch(
            &d,
            "task_set_status",
            "k/h",
            json!({"path": ".hid/P.md", "line": 1, "text": "a", "status": "x"})
        )
        .unwrap_err(),
        "that path is out of reach"
    );
}

/// The board as the lanes and cards the view draws.
fn lanes(text: &str) -> Vec<(String, Vec<(String, bool)>)> {
    crate::kanban::parse_board(text)
        .expect("a board")
        .lanes
        .iter()
        .map(|l| {
            (
                l.title.clone(),
                l.cards
                    .iter()
                    .map(|c| (c.text.clone(), c.checked()))
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn board_move_card_changes_only_the_lines_of_the_card_and_the_board_still_parses() {
    let env = env(0x6b65);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Board.md", BOARD);
    d.settle();
    let rev = rev_of_output(&ok(&d, "board_read", "k/r", json!({"path": "Board.md"})));
    // Ship (lane 0, card 1) to the complete lane: checked on the way.
    let out = ok(
        &d,
        "board_move_card",
        "k/m1",
        json!({"path": "Board.md", "rev": rev, "from_lane": 0, "from_card": 1, "to_lane": 2, "to_card": 0, "summary": "shipped"}),
    );
    assert!(
        out.text().starts_with("Proposed an edit to Board.md"),
        "{}",
        out.text()
    );
    assert_eq!(d.text(id), BOARD, "nothing changes before the user accepts");
    let p = only(&d);
    assert!(matches!(p.change, ProposedChange::Edit));
    // Only the card's own lines are in the hunks.
    for h in &p.hunks {
        let touched = format!("{}{}", h.removed, h.inserted);
        assert!(
            touched.contains("Ship") || touched.trim().is_empty(),
            "{touched:?}"
        );
    }
    let text = accepted_text(&d, "Board.md");
    let board = crate::kanban::parse_board(BOARD).unwrap();
    let want = crate::kanban::apply_edits(BOARD, &board.move_card(0, 1, 2, 0).unwrap());
    assert_eq!(text, want, "the same text the board's own move makes");
    assert_eq!(
        lanes(&text),
        [
            ("Todo".to_owned(), vec![("Write".to_owned(), false)]),
            ("Doing".to_owned(), vec![("Test".to_owned(), false)]),
            ("Done".to_owned(), vec![("Ship".to_owned(), true)]),
        ]
    );
    // Within a lane: the new rev reads the board as it is now.
    let rev = rev_of_output(&ok(&d, "board_read", "k/r2", json!({"path": "Board.md"})));
    assert_ne!(rev, "");
    let before = d.text(id);
    ok(
        &d,
        "board_move_card",
        "k/m2",
        json!({"path": "Board.md", "rev": rev, "from_lane": 2, "from_card": 0, "to_lane": 0, "to_card": 0}),
    );
    let text = accepted_text(&d, "Board.md");
    assert_ne!(text, before);
    assert_eq!(
        lanes(&text)[0].1,
        [("Ship".to_owned(), false), ("Write".to_owned(), false)]
    );
    assert_eq!(lanes(&text)[2].1.len(), 0);
}

#[test]
fn board_move_card_refuses_a_changed_board_and_a_bad_move() {
    let env = env(0x6b66);
    let d = Device::new(&env, Backend::Memory);
    let id = d.create("Board.md", BOARD);
    d.create("Plain.md", "# hi\n");
    d.settle();
    let rev = rev_of_output(&ok(&d, "board_read", "k/r", json!({"path": "Board.md"})));
    let mv = |key: &str, rev: &str, fl: u32, fc: u32, tl: u32, tc: u32| {
        dispatch(
            &d,
            "board_move_card",
            key,
            json!({"path": "Board.md", "rev": rev, "from_lane": fl, "from_card": fc, "to_lane": tl, "to_card": tc}),
        )
    };
    assert_eq!(
        mv("k/1", &rev, 9, 0, 0, 0).unwrap_err(),
        "no lane 9; read the board again with board_read"
    );
    assert_eq!(
        mv("k/2", &rev, 0, 5, 1, 0).unwrap_err(),
        "no card 5 in lane 0; read the board again with board_read"
    );
    assert_eq!(
        mv("k/3", &rev, 0, 0, 7, 0).unwrap_err(),
        "no lane 7; read the board again with board_read"
    );
    assert_eq!(
        mv("k/4", &rev, 0, 0, 0, 0).unwrap_err(),
        "the change leaves the note as it is"
    );
    assert_eq!(
        dispatch(&d, "board_move_card", "k/5", json!({"path": "Plain.md", "rev": rev, "from_lane": 0, "from_card": 0, "to_lane": 1, "to_card": 0})).unwrap_err(),
        "that note is not a Kanban board"
    );
    // The board changes after it was read: the move is refused, nothing is proposed.
    d.append(id, "- [ ] Late\n");
    let stale =
        "the board changed since it was read; call board_read again and use the rev it gives";
    assert_eq!(mv("k/6", &rev, 0, 0, 1, 0).unwrap_err(), stale);
    assert_eq!(proposals(&d).len(), 0);
}

#[test]
fn a_replayed_task_set_status_returns_the_first_proposal() {
    let env = env(0x6b67);
    let mut d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", TASKS);
    d.settle();
    replays(
        &mut d,
        "task_set_status",
        json!({"path": "Plan.md", "line": 3, "text": "call Ana 📅 2026-12-10 ⏫ #work", "status": "x"}),
        json!({"path": "Plan.md", "line": 3, "text": "call Ana 📅 2026-12-10 ⏫ #work", "status": "-"}),
        // The task is done now: a new call would be a no-op.
        |d| {
            assert!(
                d.text(d.id("Plan.md"))
                    .contains("- [x] call Ana 📅 2026-12-10 ⏫ #work\n- [ ]")
            );
        },
    );
}

#[test]
fn a_replayed_board_move_card_returns_the_first_proposal() {
    let env = env(0x6b68);
    let mut d = Device::new(&env, Backend::Memory);
    d.create("Board.md", BOARD);
    d.settle();
    let rev = rev_of_output(&ok(&d, "board_read", "k/r", json!({"path": "Board.md"})));
    replays(
        &mut d,
        "board_move_card",
        json!({"path": "Board.md", "rev": rev, "from_lane": 0, "from_card": 0, "to_lane": 1, "to_card": 0}),
        json!({"path": "Board.md", "rev": rev, "from_lane": 0, "from_card": 0, "to_lane": 2, "to_card": 0}),
        // The board has another rev now: a new call would be refused as stale.
        |d| assert_eq!(lanes(&d.text(d.id("Board.md")))[1].1[0].0, "Write"),
    );
}

#[test]
fn the_new_reads_replay_to_the_same_answer_also_after_a_restart() {
    let env = env(0x6b69);
    let mut d = Device::new(&env, Backend::Memory);
    d.create("Plan.md", TASKS);
    d.create("Board.md", BOARD);
    d.settle();
    let calls = [
        ("tasks_list", json!({"status": "todo"})),
        ("board_read", json!({"path": "Board"})),
        ("vault_query", json!({"query": "call"})),
    ];
    let first: Vec<ToolOutput> = calls
        .iter()
        .enumerate()
        .map(|(i, (n, a))| ok(&d, n, &format!("run/2/1/{i}"), a.clone()))
        .collect();
    d.restart();
    for (i, (n, a)) in calls.iter().enumerate() {
        assert_eq!(
            ok(&d, n, &format!("run/2/1/{i}"), a.clone()),
            first[i],
            "{n} after a restart"
        );
    }
    assert_eq!(proposals(&d).len(), 0);
}
