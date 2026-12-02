//! Native FFI bindings of `robsidian-core`. `UniFFI` is added in a later plan row.

/// Placeholder that returns the core crate name.
#[must_use]
pub fn core_name() -> &'static str {
    robsidian_core::crate_name()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_core_name() {
        assert_eq!(core_name(), "robsidian-core");
    }
}
