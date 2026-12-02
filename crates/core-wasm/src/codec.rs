//! Protocol messages as `JsValue`s, through `serde-wasm-bindgen`.
//!
//! The settings are the ones `docs/design/core-api.md` fixes and
//! `docs/design/worker-protocol.md` keeps:
//!
//! - `Option::None` is `null`, as the generated TypeScript declares it.
//! - Maps become plain objects (the properties of a note's frontmatter are one).
//! - Bytes stay `Uint8Array`, also inside internally tagged enums.
//! - `u64` and `i64` stay numbers and fail above 2^53.

use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::JsValue;

use robsidian_core::protocol::{Decoded, Dispatcher};

/// The serializer every message goes through.
pub const SERIALIZER: serde_wasm_bindgen::Serializer = serde_wasm_bindgen::Serializer::new()
    .serialize_missing_as_null(true)
    .serialize_maps_as_objects(true);

/// Converts a message to a `JsValue`.
///
/// # Errors
///
/// A number outside ±2^53, which the protocol does not allow.
pub fn to_js<T: Serialize + ?Sized>(value: &T) -> Result<JsValue, serde_wasm_bindgen::Error> {
    value.serialize(&SERIALIZER)
}

/// Converts a `JsValue` to a message, in one stage. Incoming client messages go through
/// [`decode`] instead.
///
/// # Errors
///
/// When the value does not have the message's shape.
pub fn from_js<T: DeserializeOwned>(value: JsValue) -> Result<T, serde_wasm_bindgen::Error> {
    serde_wasm_bindgen::from_value(value)
}

/// Two-stage parsing of an incoming client message (see [`Dispatcher::decode`]). The
/// `JsValue` is cloned per stage, which copies a handle, not the object.
pub fn decode(dispatcher: &Dispatcher, value: &JsValue) -> Decoded {
    dispatcher.decode(|| serde_wasm_bindgen::Deserializer::from(value.clone()))
}
