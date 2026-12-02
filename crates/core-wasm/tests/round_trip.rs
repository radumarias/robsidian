//! Round trip of every protocol message through `serde-wasm-bindgen` and the structured
//! clone that `postMessage` and `BroadcastChannel` apply, in Node:
//!
//! ```text
//! cargo test -p robsidian-core-wasm --target wasm32-unknown-unknown
//! ```
//!
//! `.cargo/config.toml` sets `wasm-bindgen-test-runner` as the runner.

#![cfg(target_arch = "wasm32")]

use std::fmt::Debug;

use js_sys::{Array, Function, Reflect, Uint8Array};
use robsidian_core::api::{
    ClientMessage, FileEntry, Outcome, Reply, Request, RequestId, ServerMessage, TabMessage,
};
use robsidian_core::protocol::{Decoded, Dispatcher, samples};
use robsidian_core_wasm::codec::{decode, from_js, to_js};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::wasm_bindgen_test;

/// `structuredClone(value)`: what `postMessage` (W) and `BroadcastChannel` (T) do to a
/// message.
fn structured_clone(value: &JsValue) -> JsValue {
    let clone: Function = Reflect::get(&js_sys::global(), &"structuredClone".into())
        .expect("structuredClone")
        .dyn_into()
        .expect("a function");
    clone.call1(&JsValue::NULL, value).expect("clonable")
}

fn get(value: &JsValue, path: &[&str]) -> JsValue {
    path.iter().fold(value.clone(), |v, key| {
        Reflect::get(&v, &(*key).into()).unwrap_or_else(|_| panic!("no {key}"))
    })
}

fn round_trip<T>(messages: &[T])
where
    T: Serialize + DeserializeOwned + PartialEq + Debug,
{
    for message in messages {
        let js = to_js(message).unwrap_or_else(|e| panic!("{message:?}: {e}"));
        let back: T = from_js(js.clone()).unwrap_or_else(|e| panic!("{message:?}: {e}"));
        assert_eq!(&back, message);
        let cloned: T =
            from_js(structured_clone(&js)).unwrap_or_else(|e| panic!("{message:?}: {e}"));
        assert_eq!(&cloned, message);
    }
}

#[wasm_bindgen_test]
fn every_client_message_round_trips() {
    round_trip(&samples::client_messages());
}

#[wasm_bindgen_test]
fn every_server_message_round_trips() {
    round_trip(&samples::server_messages());
}

#[wasm_bindgen_test]
fn every_tab_and_control_message_round_trips() {
    round_trip(&samples::tab_messages());
    round_trip(&samples::control_messages());
}

fn assert_bytes(value: &JsValue) {
    let array = value
        .dyn_ref::<Uint8Array>()
        .unwrap_or_else(|| panic!("expected a Uint8Array, got {value:?}"));
    assert_eq!(array.to_vec(), samples::bytes());
}

/// The note's open question: bytes inside internally tagged enums stay `Uint8Array` on the
/// way out, survive a structured clone, and come back as bytes through serde's buffering of
/// tagged content, at every depth the protocol nests them.
#[wasm_bindgen_test]
fn bytes_in_tagged_enums_are_uint8_arrays() {
    let write = ClientMessage::Request {
        id: RequestId(1),
        request: Request::WriteFile {
            path: samples::path("Media/image.png"),
            bytes: samples::bytes(),
            overwrite: false,
            modified: None,
        },
    };
    let js = structured_clone(&to_js(&write).unwrap());
    assert_bytes(&get(&js, &["request", "bytes"]));
    assert!(get(&js, &["request", "modified"]).is_null(), "None is null");
    assert_eq!(from_js::<ClientMessage>(js).unwrap(), write);

    // Deliver → reply → outcome → bytes: four internally tagged levels.
    let deliver = TabMessage::Deliver {
        to: samples::client_id(),
        message: ServerMessage::Reply {
            id: RequestId(2),
            outcome: Outcome::Ok {
                value: Reply::Bytes {
                    value: samples::bytes(),
                },
            },
        },
    };
    let js = structured_clone(&to_js(&deliver).unwrap());
    assert_bytes(&get(&js, &["message", "outcome", "value", "value"]));
    assert_eq!(from_js::<TabMessage>(js).unwrap(), deliver);

    // A document snapshot inside a reset inside a doc message.
    let reset = samples::server_messages()
        .into_iter()
        .find(|m| {
            matches!(m, ServerMessage::Doc { .. })
                && to_js(m).is_ok_and(|js| {
                    get(&js, &["event", "type"]).as_string().as_deref() == Some("reset")
                })
        })
        .expect("a reset sample");
    let js = structured_clone(&to_js(&reset).unwrap());
    assert_bytes(&get(&js, &["event", "snapshot", "update"]));
    assert_eq!(from_js::<ServerMessage>(js).unwrap(), reset);
}

/// A message built by JavaScript, not by this codec: a plain object with a `Uint8Array`,
/// read with two-stage parsing.
#[wasm_bindgen_test]
fn a_message_built_in_javascript_decodes() {
    let request = js_sys::Object::new();
    Reflect::set(&request, &"type".into(), &"applyUpdate".into()).unwrap();
    Reflect::set(&request, &"session".into(), &7.into()).unwrap();
    Reflect::set(
        &request,
        &"lineage".into(),
        &samples::lineage_id().to_string().into(),
    )
    .unwrap();
    let update = Uint8Array::from(samples::bytes().as_slice());
    Reflect::set(&request, &"update".into(), &update).unwrap();
    let message = js_sys::Object::new();
    Reflect::set(&message, &"type".into(), &"request".into()).unwrap();
    Reflect::set(&message, &"id".into(), &5.into()).unwrap();
    Reflect::set(&message, &"request".into(), &request).unwrap();
    Reflect::set(&message, &"fromTheFuture".into(), &Array::new()).unwrap();

    let dispatcher = Dispatcher::new(samples::epoch());
    let decoded = decode(&dispatcher, &message.into());
    let Decoded::Message(ClientMessage::Request { id, request }) = decoded else {
        panic!("expected a request, got {decoded:?}");
    };
    assert_eq!(id, RequestId(5));
    assert_eq!(
        request,
        Request::ApplyUpdate {
            session: robsidian_core::api::SessionId(7),
            lineage: samples::lineage_id(),
            update: samples::bytes(),
        }
    );

    // A known request with a bad body is answered with its id.
    let bad = js_sys::Object::new();
    Reflect::set(&bad, &"type".into(), &"request".into()).unwrap();
    Reflect::set(&bad, &"id".into(), &6.into()).unwrap();
    let body = request_object_with("readText");
    Reflect::set(&body, &"id".into(), &Uint8Array::new_with_length(2)).unwrap();
    Reflect::set(&bad, &"request".into(), &body).unwrap();
    match decode(&dispatcher, &bad.into()) {
        Decoded::Answer(ServerMessage::Reply {
            id,
            outcome: Outcome::Err { error },
        }) => {
            assert_eq!(id, RequestId(6));
            assert_eq!(error.fields().code.as_str(), "badMessage");
        }
        other => panic!("expected badMessage, got {other:?}"),
    }
}

fn request_object_with(kind: &str) -> js_sys::Object {
    let object = js_sys::Object::new();
    Reflect::set(&object, &"type".into(), &kind.into()).unwrap();
    object
}

#[wasm_bindgen_test]
fn numbers_above_two_to_the_53_fail() {
    let entry = FileEntry {
        size: (1 << 53) + 1,
        ..samples::file_entry()
    };
    assert!(to_js(&entry).is_err());
    assert!(to_js(&samples::file_entry()).is_ok());
}
