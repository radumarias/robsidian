//! Shared Rust core for every Robsidian client.
//!
//! Builds natively and for `wasm32-unknown-unknown`. This is a placeholder; the real API
//! is designed in later plan rows.

pub mod markdown;

/// Placeholder that returns the crate name. Replaced when the core API is designed.
#[must_use]
pub fn crate_name() -> &'static str {
    "robsidian-core"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_itself() {
        assert_eq!(crate_name(), "robsidian-core");
    }
}
