//! Snapshot tests: one snapshot per note of the sample vault in `fixtures/vaults/sample`.

use robsidian_core::markdown::{NoteMetadata, parse_note};
use std::fs;
use std::path::{Path, PathBuf};

fn vault_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/vaults/sample")
}

/// Every `.md` file of the vault, sorted, outside the `.obsidian` folder.
fn notes(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("read vault dir")
        .map(|e| e.expect("dir entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != ".obsidian") {
                notes(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "md") {
            out.push(path);
        }
    }
}

fn snapshot_name(relative: &str) -> String {
    relative
        .trim_end_matches(".md")
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect()
}

#[test]
fn every_note_of_the_sample_vault_matches_its_snapshot() {
    let root = vault_root();
    let mut files = Vec::new();
    notes(&root, &mut files);
    assert!(
        files.len() >= 15,
        "the fixture vault should hold 15 or more notes"
    );

    for path in files {
        let relative = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let source = fs::read_to_string(&path).expect("read note");
        let meta = parse_note(&source);

        check_spans(&relative, &source, &meta);

        let mut settings = insta::Settings::clone_current();
        settings.set_snapshot_path("snapshots/vault");
        settings.set_prepend_module_to_snapshot(false);
        settings.set_input_file(&path);
        settings.set_omit_expression(true);
        settings.bind(|| {
            insta::assert_snapshot!(snapshot_name(&relative), render(&meta));
        });
    }
}

/// JSON, indented, with any object or array of plain values kept on one line so that spans
/// and short lists do not take five lines each. Easier to review than `serde_json` pretty.
fn render(meta: &NoteMetadata) -> String {
    let value = serde_json::to_value(meta).expect("serialize");
    let mut out = String::new();
    write_value(&value, 0, &mut out);
    out.push('\n');
    out
}

/// One-line JSON with a space after each comma and colon.
fn inline_json(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(inline_json).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", Value::from(k.as_str()), inline_json(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        scalar => scalar.to_string(),
    }
}

fn write_value(value: &serde_json::Value, indent: usize, out: &mut String) {
    use serde_json::Value;
    let flat = |v: &Value| !matches!(v, Value::Array(_) | Value::Object(_));
    let inline = match value {
        Value::Array(items) => items.iter().all(flat),
        Value::Object(map) => map.values().all(flat),
        _ => true,
    };
    let one_line = inline_json(value);
    if !matches!(
        value,
        serde_json::Value::Array(_) | serde_json::Value::Object(_)
    ) || (inline && one_line.chars().count() <= 100)
    {
        out.push_str(&one_line);
        return;
    }
    let pad = "  ".repeat(indent + 1);
    let (open, close) = if value.is_array() {
        ('[', ']')
    } else {
        ('{', '}')
    };
    out.push(open);
    out.push('\n');
    let entries: Vec<(Option<&String>, &Value)> = match value {
        Value::Array(items) => items.iter().map(|v| (None, v)).collect(),
        Value::Object(map) => map.iter().map(|(k, v)| (Some(k), v)).collect(),
        _ => Vec::new(),
    };
    for (i, (key, v)) in entries.iter().enumerate() {
        out.push_str(&pad);
        if let Some(k) = key {
            out.push_str(&serde_json::to_string(k).expect("key"));
            out.push_str(": ");
        }
        write_value(v, indent + 1, out);
        out.push_str(if i + 1 < entries.len() { ",\n" } else { "\n" });
    }
    out.push_str(&"  ".repeat(indent));
    out.push(close);
}

/// Every span must point at the text it claims to, in every note.
fn check_spans(note: &str, source: &str, meta: &NoteMetadata) {
    let at = |s: &robsidian_core::markdown::Span| -> &str {
        source
            .get(s.start..s.end)
            .unwrap_or_else(|| panic!("{note}: bad span {s:?}"))
    };
    for t in &meta.tags {
        assert_eq!(at(&t.span), format!("#{}", t.name), "{note}: tag span");
    }
    for l in meta.links.iter().chain(&meta.embeds) {
        let text = at(&l.span);
        assert!(text.starts_with(['[', '!']), "{note}: link span {text:?}");
        assert!(text.ends_with([']', ')']), "{note}: link span {text:?}");
    }
    for b in &meta.block_ids {
        assert_eq!(at(&b.span), format!("^{}", b.id), "{note}: block id span");
    }
    for t in &meta.tasks {
        let text = at(&t.span);
        assert!(!text.contains('\n'), "{note}: task span {text:?}");
        assert!(
            text.contains(&format!("[{}]", t.status)),
            "{note}: task span {text:?}"
        );
        assert!(
            text.ends_with(&t.text),
            "{note}: task text {:?} span {:?} text {text:?} src_len {}",
            t.text,
            t.span,
            source.len()
        );
    }
    for c in &meta.callouts {
        let text = at(&c.span);
        assert!(text.starts_with('>'), "{note}: callout span {text:?}");
    }
    for h in &meta.headings {
        assert!(!at(&h.span).is_empty(), "{note}: heading span");
    }
    if let Some(f) = &meta.frontmatter {
        let text = at(&f.span);
        assert!(text.starts_with("---"), "{note}: frontmatter span");
        assert!(
            text.ends_with("---") || text.ends_with("..."),
            "{note}: frontmatter span"
        );
    }
}

/// No prefix of any note, cut at any character, may panic or yield a span that does not
/// slice the text. Editors parse half-typed notes all the time.
#[test]
fn every_prefix_of_every_note_parses_with_valid_spans() {
    let mut files = Vec::new();
    notes(&vault_root(), &mut files);
    for path in files {
        let source = fs::read_to_string(&path).expect("read note");
        let name = path.display().to_string();
        for (i, _) in source.char_indices().step_by(11) {
            let prefix = &source[..i];
            let meta = parse_note(prefix);
            check_spans(&name, prefix, &meta);
        }
        // The same note with Windows line endings must give the same findings.
        let crlf = source.replace('\n', "\r\n");
        let lf_meta = parse_note(&source);
        let crlf_meta = parse_note(&crlf);
        check_spans(&name, &crlf, &crlf_meta);
        assert_eq!(lf_meta.tags.len(), crlf_meta.tags.len(), "{name}: tags");
        assert_eq!(lf_meta.links.len(), crlf_meta.links.len(), "{name}: links");
        assert_eq!(lf_meta.tasks.len(), crlf_meta.tasks.len(), "{name}: tasks");
        assert_eq!(
            lf_meta.headings.len(),
            crlf_meta.headings.len(),
            "{name}: headings"
        );
        assert_eq!(
            lf_meta.callouts.len(),
            crlf_meta.callouts.len(),
            "{name}: callouts"
        );
        assert_eq!(
            lf_meta.block_ids.len(),
            crlf_meta.block_ids.len(),
            "{name}: block ids"
        );
        assert_eq!(
            lf_meta.frontmatter_tags, crlf_meta.frontmatter_tags,
            "{name}: fm tags"
        );
        let texts = |m: &NoteMetadata| m.tasks.iter().map(|t| t.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&lf_meta), texts(&crlf_meta), "{name}: task text");
    }
}
