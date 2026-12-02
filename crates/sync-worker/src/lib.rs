//! Sync relay. It will become a workers-rs Durable Object that stores and relays
//! ciphertext only. Stub for now.

/// Placeholder that names the relay's role.
#[must_use]
pub fn role() -> &'static str {
    "ciphertext relay"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_role() {
        assert_eq!(role(), "ciphertext relay");
    }
}
