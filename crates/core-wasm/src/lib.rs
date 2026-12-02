//! `wasm-bindgen` bindings of `robsidian-core` for the web. Placeholder until the API
//! is designed in later plan rows.

use wasm_bindgen::prelude::wasm_bindgen;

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
