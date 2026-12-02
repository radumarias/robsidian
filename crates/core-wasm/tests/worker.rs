//! `CoreWorker` driven the way the worker glue drives it, in Node:
//!
//! ```text
//! cargo test -p robsidian-core-wasm --target wasm32-unknown-unknown
//! ```

#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::rc::Rc;

use js_sys::{Array, Function, Promise, Reflect};
use robsidian_core_wasm::CoreWorker;
use robsidian_core_wasm::codec::to_js;
use wasm_bindgen::prelude::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::wasm_bindgen_test;

type Posted = Rc<RefCell<Vec<(String, JsValue, u32)>>>;

fn worker() -> (
    CoreWorker,
    Posted,
    Closure<dyn FnMut(String, JsValue, Array)>,
) {
    let posted: Posted = Rc::default();
    let sink = Rc::clone(&posted);
    let post = Closure::<dyn FnMut(String, JsValue, Array)>::new(
        move |to: String, message: JsValue, transfer: Array| {
            sink.borrow_mut().push((to, message, transfer.length()));
        },
    );
    let worker = CoreWorker::new(post.as_ref().unchecked_ref::<Function>().clone(), None);
    (worker, posted, post)
}

fn get(value: &JsValue, path: &[&str]) -> JsValue {
    path.iter().fold(value.clone(), |v, key| {
        Reflect::get(&v, &(*key).into()).unwrap_or_else(|_| panic!("no {key}"))
    })
}

fn text(value: &JsValue, path: &[&str]) -> String {
    get(value, path).as_string().unwrap_or_default()
}

fn json(text: &str) -> JsValue {
    js_sys::JSON::parse(text).expect("json")
}

async fn tick() {
    JsFuture::from(Promise::resolve(&JsValue::NULL))
        .await
        .expect("microtask");
}

#[wasm_bindgen_test]
async fn hello_is_answered_with_ready_and_the_epoch() {
    let (worker, posted, _post) = worker();
    assert_eq!(worker.epoch().len(), 16);
    worker.receive(
        "tab".into(),
        &json(r#"{"type":"hello","protocolVersion":1}"#),
    );
    tick().await;
    let posted = posted.borrow();
    assert_eq!(posted.len(), 1);
    let (to, message, transfer) = &posted[0];
    assert_eq!(to, "tab");
    assert_eq!(*transfer, 0);
    assert_eq!(text(message, &["type"]), "ready");
    assert_eq!(text(message, &["role"]), "leader");
    assert_eq!(text(message, &["epoch"]), worker.epoch());
}

#[wasm_bindgen_test]
async fn parse_markdown_replies_with_utf16_ranges_and_the_rest_is_unsupported() {
    let (worker, posted, _post) = worker();
    let note = "😀 #tag [[Other]]\n";
    let parse = json(r#"{"type":"request","id":7,"request":{"type":"parseMarkdown","text":""}}"#);
    Reflect::set(&get(&parse, &["request"]), &"text".into(), &note.into()).unwrap();
    worker.receive("tab".into(), &parse);
    worker.receive(
        "tab".into(),
        &json(r#"{"type":"request","id":8,"request":{"type":"vaultInfo"}}"#),
    );
    tick().await;
    let posted = posted.borrow();
    assert_eq!(posted.len(), 2);

    let ok = &posted[0].1;
    assert_eq!(text(ok, &["type"]), "reply");
    assert_eq!(get(ok, &["id"]).as_f64(), Some(7.0));
    assert_eq!(text(ok, &["outcome", "status"]), "ok");
    assert_eq!(text(ok, &["outcome", "value", "type"]), "noteMetadata");
    let tag = get(ok, &["outcome", "value", "value", "tags"]);
    let tag = Array::from(&tag).get(0);
    assert_eq!(text(&tag, &["name"]), "tag");
    // "😀 " is 3 UTF-16 units (a surrogate pair and a space), 5 UTF-8 bytes.
    assert_eq!(get(&tag, &["span", "start"]).as_f64(), Some(3.0));
    assert_eq!(get(&tag, &["span", "end"]).as_f64(), Some(7.0));
    // Absent values are null, not undefined.
    assert!(get(ok, &["outcome", "value", "value", "frontmatter"]).is_null());

    let err = &posted[1].1;
    assert_eq!(text(err, &["outcome", "status"]), "err");
    assert_eq!(text(err, &["outcome", "error", "kind"]), "unsupported");
    assert_eq!(text(err, &["outcome", "error", "code"]), "capability");
}

#[wasm_bindgen_test]
async fn bad_messages_are_answered_or_counted_and_never_throw() {
    let (worker, posted, _post) = worker();
    worker.receive(
        "tab".into(),
        &json(r#"{"type":"request","id":3,"request":{"type":"parseMarkdown","text":5}}"#),
    );
    worker.receive(
        "tab".into(),
        &json(r#"{"type":"request","id":4,"request":{"type":"nope"}}"#),
    );
    worker.receive("tab".into(), &json(r#"{"type":"request"}"#));
    worker.receive("tab".into(), &to_js(&"just a string").unwrap());
    worker.receive("tab".into(), &JsValue::UNDEFINED);
    worker.client_gone("tab");
    tick().await;
    let posted = posted.borrow();
    assert_eq!(posted.len(), 2);
    assert_eq!(
        text(&posted[0].1, &["outcome", "error", "code"]),
        "badMessage"
    );
    assert_eq!(
        text(&posted[1].1, &["outcome", "error", "code"]),
        "unknownRequest"
    );
    assert_eq!(worker.dropped(), 3);
}

/// The glue's host object, in JavaScript: a registry in an array and locks in a set.
fn glue() -> js_sys::Object {
    let make = Function::new_no_args(
        r#"
        const rows = [{ vaultId: "0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44", name: "Kept",
                        createdAt: 5, lastOpenedAt: null, status: "ready" }];
        const held = new Set();
        return {
          rows, held,
          registryList: async () => rows.map((r) => ({ ...r })),
          registryPut: async (row) => {
            const i = rows.findIndex((r) => r.vaultId === row.vaultId);
            if (i >= 0) rows[i] = row; else rows.push(row);
          },
          registryRemove: async (id) => {
            const i = rows.findIndex((r) => r.vaultId === id);
            if (i >= 0) rows.splice(i, 1);
          },
          lockVault: async (id) => { if (held.has(id)) return false; held.add(id); return true; },
          unlockVault: (id) => { held.delete(id); },
        };
        "#,
    );
    make.call0(&JsValue::NULL).unwrap().unchecked_into()
}

async fn settle() {
    // Enough turns of the event loop for spawned tasks and `setTimeout(0)` yields.
    for _ in 0..20 {
        let promise = Promise::new(&mut |resolve, _| {
            let set: Function = Reflect::get(&js_sys::global(), &"setTimeout".into())
                .unwrap()
                .unchecked_into();
            set.call2(&JsValue::NULL, &resolve, &JsValue::from(0))
                .unwrap();
        });
        JsFuture::from(promise).await.unwrap();
    }
}

#[wasm_bindgen_test]
async fn with_a_host_the_worker_serves_the_registry_and_a_memory_vault() {
    let posted: Posted = Rc::default();
    let sink = Rc::clone(&posted);
    let post = Closure::<dyn FnMut(String, JsValue, Array)>::new(
        move |to: String, message: JsValue, transfer: Array| {
            sink.borrow_mut().push((to, message, transfer.length()));
        },
    );
    let glue = glue();
    let worker = CoreWorker::new(
        post.as_ref().unchecked_ref::<Function>().clone(),
        Some(glue.clone()),
    );
    let send = |id: u32, request: &str| {
        worker.receive(
            "tab".into(),
            &json(&format!(
                r#"{{"type":"request","id":{id},"request":{request}}}"#
            )),
        );
    };
    send(1, r#"{"type":"listVaults"}"#);
    send(
        2,
        r#"{"type":"openVault","spec":{"type":"browser","vaultId":"0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44"},"options":{"readOnly":false,"writeDebounceMs":500}}"#,
    );
    settle().await;
    {
        let posted = posted.borrow();
        let reply = |id: f64| {
            posted
                .iter()
                .map(|(_, m, _)| m)
                .find(|m| get(m, &["id"]).as_f64() == Some(id))
                .cloned()
                .unwrap_or_else(|| panic!("no reply {id}"))
        };
        let list = reply(1.0);
        assert_eq!(text(&list, &["outcome", "value", "type"]), "vaultList");
        let first = Array::from(&get(&list, &["outcome", "value", "value"])).get(0);
        assert_eq!(text(&first, &["name"]), "Kept");
        // Node has no OPFS: the open fails as a storage error, and the lock is let go.
        let open = reply(2.0);
        assert_eq!(text(&open, &["outcome", "status"]), "err", "{open:?}");
        let held = get(&glue.clone().into(), &["held", "size"]);
        assert_eq!(held.as_f64(), Some(0.0));
    }
    posted.borrow_mut().clear();

    send(
        3,
        r#"{"type":"openVault","spec":{"type":"memory"},"options":{"readOnly":false,"writeDebounceMs":500}}"#,
    );
    send(4, r#"{"type":"subscribe"}"#);
    send(
        5,
        r#"{"type":"createNote","path":"Hello.md","text":"Hi there"}"#,
    );
    settle().await;
    let id = {
        let posted = posted.borrow();
        let types: Vec<String> = posted.iter().map(|(_, m, _)| text(m, &["type"])).collect();
        let created = posted
            .iter()
            .position(|(_, m, _)| {
                text(m, &["type"]) == "event" && text(m, &["event", "type"]) == "entryCreated"
            })
            .expect("an entryCreated event");
        let reply5 = posted
            .iter()
            .position(|(_, m, _)| get(m, &["id"]).as_f64() == Some(5.0))
            .expect("the createNote reply");
        assert!(
            created < reply5,
            "the event comes before the reply: {types:?}"
        );
        text(&posted[reply5].1, &["outcome", "value", "value", "id"])
    };
    posted.borrow_mut().clear();
    send(6, &format!(r#"{{"type":"readText","id":"{id}"}}"#));
    settle().await;
    let posted = posted.borrow();
    assert_eq!(
        text(&posted[0].1, &["outcome", "value", "value"]),
        "Hi there"
    );
}
