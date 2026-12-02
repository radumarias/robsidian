//! Desktop shell. GPUI is added in a later plan row.

/// Placeholder greeting; replaced by the real shell.
fn greeting() -> String {
    format!("{} desktop", robsidian_core::crate_name())
}

fn main() {
    println!("{}", greeting());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greets() {
        assert_eq!(greeting(), "robsidian-core desktop");
    }
}
