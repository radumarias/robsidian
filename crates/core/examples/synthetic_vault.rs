//! Writes the synthetic vault of the budget tests (`index::synthetic`) to a folder, for the
//! web performance script (`apps/web/e2e/perf-5000.mjs`, docs/design/performance.md).
//!
//! ```sh
//! cargo run --release -p robsidian-core --example synthetic_vault -- <dir> [notes] [seed]
//! ```
//!
//! The defaults are 5,000 notes and seed 42, as in the budget tests. Attachments are written
//! as small placeholder files so that embeds resolve.

use std::path::PathBuf;

use robsidian_core::index::synthetic::synthetic_vault;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(
        args.next()
            .expect("usage: synthetic_vault <dir> [notes] [seed]"),
    );
    let notes = args.next().map_or(5_000, |n| n.parse().expect("notes"));
    let seed = args.next().map_or(42, |s| s.parse().expect("seed"));
    let vault = synthetic_vault(notes, seed);
    let mut bytes = 0;
    for (path, text) in &vault.notes {
        let file = dir.join(path.as_str());
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("create the folder");
        std::fs::write(&file, text).expect("write a note");
        bytes += text.len();
    }
    for path in &vault.attachments {
        let file = dir.join(path.as_str());
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("create the folder");
        std::fs::write(&file, path.as_str().as_bytes()).expect("write an attachment");
    }
    println!(
        "{} notes ({} KB) and {} attachments in {}",
        vault.notes.len(),
        bytes / 1024,
        vault.attachments.len(),
        dir.display()
    );
}
