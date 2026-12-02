//! Importing an Obsidian vault changes no bytes (row P1-03).
//!
//! A vault is imported when its files are on storage and the core scans them. The scan
//! tracks every visible file and writes nothing: not a note, not an attachment, not the
//! `.obsidian/` folder, and not the time of any file.

use std::collections::BTreeSet;

use super::*;
use crate::api::FileKind;
use crate::model::envelope::{self, Decoded};

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Files that stress the byte-exact promise: line endings, a BOM, no final newline, a note
/// that is not UTF-8, an empty file, a big binary, a hidden folder, names in NFD.
fn edge_files() -> Vec<(String, Vec<u8>)> {
    let big: Vec<u8> = (0..=255u8).cycle().take(300_000).collect();
    let mut with_bom = BOM.to_vec();
    with_bom.extend_from_slice("# Bom\n\nText with [[Welcome]]\n".as_bytes());
    vec![
        (
            "Edge/crlf.md".into(),
            b"# Windows\r\n\r\nSee [[Welcome]]\r\n".to_vec(),
        ),
        ("Edge/bom.md".into(), with_bom),
        (
            "Edge/mixed endings.md".into(),
            b"a\r\nb\nc\r\n\r\nd\n".to_vec(),
        ),
        ("Edge/old mac.md".into(), b"a\rb\r".to_vec()),
        (
            "Edge/no final newline.md".into(),
            b"# No newline at the end".to_vec(),
        ),
        (
            "Edge/trailing blank lines.md".into(),
            b"# Blank\n\n\n\n".to_vec(),
        ),
        (
            "Edge/not utf8.md".into(),
            vec![0xff, 0xfe, 0x00, b'a', 0xc3],
        ),
        ("Edge/UPPER.MD".into(), b"# Upper case extension\n".to_vec()),
        (
            "Edge/Cafe\u{301} NFD.md".into(),
            "# NFD name\n".as_bytes().to_vec(),
        ),
        ("Edge/empty.bin".into(), Vec::new()),
        ("Edge/blob.bin".into(), big),
        (
            "Edge/.hidden/note.md".into(),
            b"# In a hidden folder\n".to_vec(),
        ),
        (".trash/Old.md".into(), b"# Trashed in Obsidian\n".to_vec()),
        (".git/HEAD".into(), b"ref: refs/heads/main\n".to_vec()),
    ]
}

/// The fixture vault and the edge files, each with its own time.
fn everything() -> Vec<SourceFile> {
    let mut all: Vec<(String, Vec<u8>)> = fixture_files()
        .into_iter()
        .map(|f| (f.path, f.bytes))
        .collect();
    all.extend(edge_files());
    all.sort();
    stamp(all)
}

/// Asserts that storage holds exactly `source`: the same files, the same bytes, the same
/// sizes and times, and no folder that is not on the way to one of them.
fn assert_storage_is(opened: &Opened, source: &[SourceFile], what: &str) {
    let listing = opened.listing();
    let mut want_files: Vec<String> = source.iter().map(|f| f.path.clone()).collect();
    want_files.sort();
    assert_eq!(file_paths(&listing), want_files, "{what}: the file list");

    let mut want_dirs = BTreeSet::new();
    for f in source {
        let mut dir = path(&f.path).parent();
        while let Some(d) = dir {
            dir = d.parent();
            want_dirs.insert(d.as_str().to_owned());
        }
    }
    let dirs: BTreeSet<String> = listing
        .iter()
        .filter(|e| e.stat.kind == EntryKind::Dir)
        .map(|e| e.path.as_str().to_owned())
        .collect();
    assert_eq!(dirs, want_dirs, "{what}: the folder list");

    for file in source {
        let p = path(&file.path);
        let bytes = opened.run(opened.files.read(&p)).expect("read");
        assert!(bytes == file.bytes, "{what}: bytes of {}", file.path);
        let stat = opened
            .run(opened.files.stat(&p))
            .expect("stat")
            .expect("exists");
        assert_eq!(
            stat.size,
            file.bytes.len() as u64,
            "{what}: size of {}",
            file.path
        );
        assert_eq!(
            stat.modified, file.modified,
            "{what}: time of {}",
            file.path
        );
    }
}

/// What the vault itself says about each visible file: tracked, the same bytes, size and
/// time, and for a note that is UTF-8 its text.
fn assert_vault_serves(opened: &Opened, source: &[SourceFile]) {
    for file in source {
        let p = path(&file.path);
        let tracked = opened
            .run(opened.vault.id_for_path(&p))
            .expect("id_for_path");
        if p.is_hidden() {
            assert!(tracked.is_none(), "{} is hidden and not tracked", file.path);
            continue;
        }
        let id = tracked.unwrap_or_else(|| panic!("{} is not tracked", file.path));
        let entry = opened.run(opened.vault.entry(id)).expect("entry");
        assert_eq!(entry.path, p);
        assert_eq!(entry.size, file.bytes.len() as u64, "size of {}", file.path);
        assert_eq!(entry.modified, file.modified, "time of {}", file.path);
        assert_eq!(
            entry.kind,
            if p.is_note() {
                FileKind::Note
            } else {
                FileKind::Attachment
            },
            "kind of {}",
            file.path
        );
        let bytes = opened.run(opened.vault.read_bytes(id)).expect("read_bytes");
        assert!(bytes == file.bytes, "read_bytes of {}", file.path);
        if p.is_note()
            && let Decoded::Text { text, .. } = envelope::decode(&file.bytes)
        {
            assert_eq!(opened.run(opened.vault.read_text(id)).unwrap(), text);
        }
    }
}

#[test]
fn importing_the_fixture_vault_changes_no_bytes() {
    let source = everything();
    for backend in BACKENDS {
        let mut opened = open_with(backend, &source);
        let what = format!("{backend:?}");
        assert_storage_is(&opened, &source, &format!("{what}, after the scan"));
        assert_vault_serves(&opened, &source);

        // Reading did not write either, and neither does closing, which flushes.
        assert_storage_is(&opened, &source, &format!("{what}, after reading"));
        opened.reopen();
        assert_storage_is(&opened, &source, &format!("{what}, after a restart"));
        assert_vault_serves(&opened, &source);
        opened.run(opened.vault.close()).unwrap();
        opened.settle();
        assert_storage_is(&opened, &source, &format!("{what}, after close"));
    }
}

#[test]
fn the_fixture_vault_is_what_is_on_disk() {
    // The fixture is part of the check: byte-exact, no line-ending conversion, and it
    // holds what an Obsidian vault holds.
    let files = fixture_files();
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    for needed in [
        ".obsidian/app.json",
        ".obsidian/core-plugins.json",
        "Attachments/pixel.png",
        "Attachments/whitepaper.pdf",
        "Welcome.md",
        "Resolution/Alpha/Twin.md",
        "Resolution/Beta/Deep/Twin.md",
    ] {
        assert!(paths.contains(&needed), "the fixture has {needed}");
    }
    let png = files
        .iter()
        .find(|f| f.path == "Attachments/pixel.png")
        .unwrap();
    assert!(
        png.bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "the PNG signature survived checkout"
    );
}

#[test]
fn every_imported_note_has_the_metadata_obsidian_would_show() {
    // Properties, tags, aliases, headings and tasks of an imported note come from the
    // same bytes the file holds.
    let opened = open_with(Backend::Memory, &fixture_files());
    let id = opened.id("Welcome.md");
    let text = opened.run(opened.vault.read_text(id)).unwrap();
    let meta = crate::markdown::parse_note(&text);
    assert_eq!(meta.title.as_deref(), Some("Welcome to the vault"));
    assert_eq!(meta.aliases, ["Home", "Start here"]);
    assert_eq!(meta.frontmatter_tags, ["meta", "index"]);
    assert!(meta.tags.iter().any(|t| t.name == "index"));
    assert_eq!(meta.embeds.len(), 1);
}

#[test]
fn importing_by_writing_each_file_keeps_the_bytes() {
    // The other way in: an empty vault and one `write_file` per file, as the web's import
    // does. Visible files only: the core never writes into `.obsidian/` or other hidden
    // folders through a note API; their copy is the storage-level import above (P1-15b
    // adds the path-addressed write for them). The file time of `write_file` is applied by
    // P1-15b, so only bytes are compared here.
    let source: Vec<SourceFile> = everything()
        .into_iter()
        .filter(|f| !path(&f.path).is_hidden())
        .collect();
    for backend in BACKENDS {
        let opened = open_with(backend, &[]);
        for file in &source {
            opened
                .run(opened.vault.write_file(
                    path(&file.path),
                    file.bytes.clone(),
                    false,
                    Some(file.modified),
                ))
                .unwrap_or_else(|e| panic!("{backend:?}: write {}: {e}", file.path));
        }
        opened.run(opened.vault.close()).unwrap();
        opened.settle();
        let on_storage: Vec<String> = file_paths(&opened.listing());
        let want: Vec<String> = source.iter().map(|f| f.path.clone()).collect();
        assert_eq!(on_storage, want, "{backend:?}: the file list");
        for file in &source {
            let bytes = opened.run(opened.files.read(&path(&file.path))).unwrap();
            assert!(bytes == file.bytes, "{backend:?}: bytes of {}", file.path);
        }
    }
}
