//! `wasm-bindgen` bindings of `robsidian-core` for the web.
//!
//! [`codec`] converts protocol messages to and from `JsValue` with the serializer settings
//! of `docs/design/core-api.md`. [`worker::CoreWorker`] runs the core's dispatcher on top of it.

use wasm_bindgen::prelude::wasm_bindgen;

pub mod codec;
#[cfg(target_family = "wasm")]
pub mod env;
pub mod worker;

pub use worker::CoreWorker;

/// Placeholder that returns the core crate name to JavaScript.
#[must_use]
#[wasm_bindgen]
pub fn core_name() -> String {
    robsidian_core::crate_name().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_core_name() {
        assert_eq!(core_name(), "robsidian-core");
    }
}
