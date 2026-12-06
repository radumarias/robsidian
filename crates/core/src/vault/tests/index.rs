//! The index kept in step with the vault (P1-04a): built at open, updated by edits,
//! creates, renames, deletes, outside changes and sync, rebuilt on reopen.

use std::collections::BTreeSet;

use super::*;
use crate::api::{DeleteMode, Event, FileId};
use crate::index::synthetic::synthetic_vault;
use crate::vault::testkit::exchange;

/// Where each link of note `id` resolves, in order (through the query seam).
fn links(d: &Device, id: FileId) -> Vec<(String, Option<String>)> {
    d.run(d.vault.query_index(move |c| {
        c.prepare(
            "SELECT link.target, d.path FROM link JOIN file s ON s.id = link.note
                 LEFT JOIN file d ON d.id = link.dst
                 WHERE s.file_id = ?1 ORDER BY link.start",
        )?
        .query_map([id.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
    }))
    .unwrap()
}

fn headings(d: &Device, id: FileId) -> Vec<String> {
    d.vault
        .index()
        .read(|c| {
            c.prepare(
                "SELECT heading.text FROM heading JOIN file ON file.id = heading.note
                 WHERE file.file_id = ?1 ORDER BY heading.start",
            )?
            .query_map([id.to_string()], |r| r.get(0))?
            .collect()
        })
        .unwrap()
}

fn updated(events: &[Event]) -> BTreeSet<FileId> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::IndexUpdated { ids, all: false } => Some(ids.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn edits_creates_renames_and_deletes_update_the_index() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(40);
        let d = Device::new(&env, backend);
        let a = d.create("A.md", "# A\n\nSee [[B]] and [[C]].\n");
        let b = d.create("Notes/B.md", "# B\n");
        d.settle();
        assert_eq!(
            links(&d, a),
            vec![
                ("B".to_owned(), Some("Notes/B.md".to_owned())),
                ("C".to_owned(), None)
            ]
        );

        // An edit: only the edited note's rows are written; the event names it.
        d.vault.index().log_writes().unwrap();
        let events = d.events(|d| d.append(b, "\n## More\n"));
        assert_eq!(headings(&d, b), vec!["B", "More"]);
        let writes = d.vault.index().take_writes().unwrap();
        assert!(
            !writes.is_empty() && writes.iter().all(|(_, id)| *id == Some(b)),
            "{writes:?}"
        );
        assert_eq!(updated(&events), BTreeSet::from([b]));

        // A note named like the unresolved link: the link resolves.
        let c = d.create("C.md", "");
        d.settle();
        assert_eq!(links(&d, a)[1].1.as_deref(), Some("C.md"));

        // Renamed: the link to its old name is unresolved; renamed back, it resolves.
        let events = d.events(|d| {
            d.run(
                d.vault
                    .rename(b, Device::path("Notes/B2.md"), RenameOptions::default()),
            )
            .unwrap();
        });
        assert_eq!(links(&d, a)[0].1, None);
        assert_eq!(updated(&events), BTreeSet::from([a, b]));
        d.run(
            d.vault
                .rename(b, Device::path("Other/B.md"), RenameOptions::default()),
        )
        .unwrap();
        d.settle();
        assert_eq!(links(&d, a)[0].1.as_deref(), Some("Other/B.md"));

        // Deleted (to the trash): gone from the index, the link unresolved.
        d.run(d.vault.delete(c, DeleteMode::Trash)).unwrap();
        d.settle();
        assert!(!d.vault.index().contains(c).unwrap());
        assert_eq!(links(&d, a)[1].1, None);

        // An outside change is indexed once merged.
        d.write_outside("A.md", b"# A changed\n\nSee [[B]].\n");
        d.run(d.vault.check_path(Device::path("A.md"))).unwrap();
        d.settle();
        assert_eq!(headings(&d, a), vec!["A changed"]);
        assert_eq!(links(&d, a).len(), 1);
    }
}

#[test]
fn a_reopened_vault_rebuilds_the_same_index() {
    for backend in [Backend::Memory, Backend::Colocated] {
        let env = env(41);
        let mut d = Device::new(&env, backend);
        let vault = synthetic_vault(60, 3);
        for (path, text) in &vault.notes {
            d.write_outside(path.as_str(), text.as_bytes());
        }
        d.write_outside("Attachments/image-1.png", b"\x89PNG");
        d.run(d.vault.rescan()).unwrap();
        d.settle();
        let id = d.id(vault.notes[5].0.as_str());
        d.append(id, "\nan unsaved edit [[Note 1]]\n");
        let before = d.vault.index().dump().unwrap();
        assert_eq!(before.len(), 61);
        d.restart();
        d.run(d.vault.ready()).unwrap();
        assert_eq!(d.vault.index().dump().unwrap(), before);
    }
}

#[test]
fn received_changes_are_indexed() {
    let env = env(42);
    let (a, b) = pair(&env, Backend::Memory);
    let id = a.create("N.md", "# One\n");
    exchange(&a, &b);
    assert_eq!(headings(&b, id), vec!["One"]);
    a.append(id, "## Two\n");
    exchange(&a, &b);
    assert_eq!(headings(&b, id), vec!["One", "Two"]);
}

/// The budget of docs/design/index.md for the whole vault, natively: a reopened
/// 5,000-note vault (scan, every stored document decoded, the index built) is `Ready`
/// within `NATIVE_REOPEN_MS`. A timing test: run alone, optimized (see the index's own
/// budget test).
#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(debug_assertions, ignore = "a timing test: run alone with --release")]
fn a_five_thousand_note_vault_reopens_within_the_budget() {
    use std::time::Instant;

    const NATIVE_REOPEN_MS: u128 = 3_000;

    let env = env(43);
    let mut d = Device::new(&env, Backend::Colocated);
    let vault = synthetic_vault(5_000, 42);
    for (path, text) in &vault.notes {
        d.write_outside(path.as_str(), text.as_bytes());
    }
    let start = Instant::now();
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    let import = start.elapsed();
    let start = Instant::now();
    d.restart();
    d.run(d.vault.ready()).unwrap();
    let reopen = start.elapsed();
    assert_eq!(d.vault.index().counts().unwrap().notes, 5_000);
    eprintln!(
        "vault: 5,000 notes imported in {} ms, reopened with the index rebuilt in {} ms",
        import.as_millis(),
        reopen.as_millis()
    );
    assert!(
        reopen.as_millis() <= NATIVE_REOPEN_MS,
        "reopen took {reopen:?}"
    );
}

/// P1-16b (docs/design/performance.md): `create_note` one note at a time, as the app's
/// `createNote` request does, into a vault that grows to 5,000 notes. Reports the time per
/// call by thousands, to show whether it grows with the vault. P1-02f: the last thousand
/// take under 5 ms a call, with the checks against a full recompute turned off. Run alone,
/// optimized (`cargo test --release -p robsidian-core --lib -- --test-threads=1
/// five_thousand --nocapture`).
#[cfg(not(target_family = "wasm"))]
#[test]
#[cfg_attr(debug_assertions, ignore = "a measurement: run alone with --release")]
fn five_thousand_notes_created_one_by_one() {
    use std::time::Instant;

    // A test build checks every step against a full recompute; the timing is without it.
    crate::model::incview::set_checks(false);
    let env = env(44);
    let d = Device::new(&env, Backend::Colocated);
    let vault = synthetic_vault(
        std::env::var("PERF_NOTES").map_or(5_000, |n| n.parse().unwrap()),
        42,
    );
    for folder in 0..50 {
        d.run(
            d.vault
                .create_folder(Device::path(&format!("Folder {folder}"))),
        )
        .unwrap();
    }
    let mut per_thousand = Vec::new();
    let mut start = Instant::now();
    for (i, (path, text)) in vault.notes.iter().enumerate() {
        d.run(d.vault.create_note(path.clone(), text.clone()))
            .unwrap();
        if (i + 1) % 1_000 == 0 {
            per_thousand.push(start.elapsed().as_micros() / 1_000);
            start = Instant::now();
        }
    }
    d.settle();
    eprintln!("vault: create_note, us per call for each thousand notes: {per_thousand:?}");
    if per_thousand.len() == 5 {
        assert!(
            per_thousand[4] < 5_000,
            "create_note at 5,000 notes took {} us a call",
            per_thousand[4]
        );
    }
}

/// Row P5-09h: in a vault whose files and state share one SQLite database, no statement of
/// the storage, the vault's state or the index is prepared again after its first run
/// (`sqlite3_stmt_status(SQLITE_STMTSTATUS_REPREPARE)`, read after each run): outside writes
/// and a rescan, creates, edits, renames and deletes. The log starts after a first note, as
/// in `index::tests::the_index_prepares_each_statement_once`.
#[test]
fn no_statement_is_prepared_again() {
    let env = env(43);
    let d = Device::new(&env, Backend::Colocated);
    let warm = d.create("Warm.md", "# Warm\n\n会議 [[Note 1]] #edited\n");
    d.append(warm, "\nmore\n");
    d.settle();
    let storage = d.sqlite().unwrap().record_statements().unwrap();
    let index = d.vault.index().record_statements().unwrap();
    let vault = synthetic_vault(60, 4);
    for (path, text) in &vault.notes {
        d.write_outside(path.as_str(), text.as_bytes());
    }
    d.run(d.vault.rescan()).unwrap();
    d.settle();
    for (i, (path, _)) in vault.notes.iter().enumerate().take(20) {
        let id = d.id(path.as_str());
        d.append(id, &format!("\nEdit {i} [[Note 1]] #edited\n"));
        let new = d.create(
            &format!("New/N{i}.md"),
            &format!("# N{i}\n[[{}]]\n", path.as_str()),
        );
        d.run(d.vault.rename(
            new,
            Device::path(&format!("Moved/N{i}.md")),
            RenameOptions::default(),
        ))
        .unwrap();
        d.run(d.vault.delete(new, DeleteMode::Trash)).unwrap();
    }
    d.settle();
    assert_eq!(storage.reprepared(), Vec::new());
    assert_eq!(index.reprepared(), Vec::new());
    assert!(
        storage.repeated_runs() >= 500 && index.repeated_runs() >= 500,
        "storage {}, index {}",
        storage.repeated_runs(),
        index.repeated_runs()
    );
}
