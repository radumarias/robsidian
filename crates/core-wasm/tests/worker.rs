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
    let worker = CoreWorker::new(post.as_ref().unchecked_ref::<Function>().clone());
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
