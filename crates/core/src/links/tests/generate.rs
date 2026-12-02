//! Random vaults for the link-rewriting property tests (P1-08a): files in a few folders
//! with colliding names, notes linking each other in every syntax, and the moves made on
//! them. Shared by `links::tests::rewrite_prop` (pure) and `vault::tests::relink_prop`
//! (through the vault).

#![allow(clippy::unwrap_used, clippy::format_push_string, reason = "tests")]

use std::collections::BTreeSet;

use proptest::prelude::*;

use crate::api::{VaultPath, fold};
use crate::markdown::parse_note;

/// Folders a file can be in (`""` is the root).
pub(crate) const FOLDERS: &[&str] = &["", "A", "B", "A/C", "B/D", "A/C/E"];
/// Note names: two pairs equal but for case, a space, a dot, a non-ASCII letter.
pub(crate) const NAMES: &[&str] = &["Foo", "foo", "Bar", "Café", "Note 1", "v1.2", "Plan", "Zed"];
/// Attachment names.
pub(crate) const ATTACHMENTS: &[&str] = &["pic.png", "Pic.png", "doc.pdf"];
/// Folder names a folder can be moved to.
pub(crate) const FOLDER_NAMES: &[&str] = &["A", "B", "C", "Q", "a", "New Dir"];

/// One link to write: which file (an index taken modulo the files; `None` for a name no
/// file has), how its path is written, its fragment and display text, and its syntax.
#[derive(Clone, Debug)]
pub(crate) struct LinkSpec {
    pub(crate) target: Option<usize>,
    pub(crate) form: u8,
    pub(crate) deco: u8,
    pub(crate) syntax: u8,
}

/// One note's links, in the body and in its properties.
#[derive(Clone, Debug)]
pub(crate) struct NoteSpec {
    pub(crate) body: Vec<LinkSpec>,
    pub(crate) props: Vec<LinkSpec>,
}

/// One file: folder, name, whether it is a note.
#[derive(Clone, Debug)]
pub(crate) struct FileSpec {
    pub(crate) folder: usize,
    pub(crate) name: usize,
    pub(crate) note: bool,
    pub(crate) links: NoteSpec,
}

/// One move.
#[derive(Clone, Debug)]
pub(crate) enum MoveSpec {
    /// A file to a folder and name (a note keeps `.md`, an attachment its name); with
    /// `flip`, a case-only rename of its name instead.
    File {
        file: usize,
        folder: usize,
        name: usize,
        flip: bool,
    },
    /// A folder under another folder (`parent` in [`FOLDERS`]) with a new name.
    Folder {
        folder: usize,
        parent: usize,
        name: usize,
    },
}

fn link_spec() -> impl Strategy<Value = LinkSpec> {
    (
        prop::option::weighted(0.9, 0usize..64),
        0u8..8,
        0u8..5,
        0u8..5,
    )
        .prop_map(|(target, form, deco, syntax)| LinkSpec {
            target,
            form,
            deco,
            syntax,
        })
}

fn note_spec() -> impl Strategy<Value = NoteSpec> {
    (
        prop::collection::vec(link_spec(), 0..6),
        prop::collection::vec(link_spec(), 0..3),
    )
        .prop_map(|(body, props)| NoteSpec { body, props })
}

/// A vault of 3 to 9 files.
pub(crate) fn files() -> impl Strategy<Value = Vec<FileSpec>> {
    prop::collection::vec(
        (
            0..FOLDERS.len(),
            0usize..16,
            prop::bool::weighted(0.8),
            note_spec(),
        )
            .prop_map(|(folder, name, note, links)| FileSpec {
                folder,
                name,
                note,
                links,
            }),
        3..10,
    )
}

pub(crate) fn move_spec() -> impl Strategy<Value = MoveSpec> {
    prop_oneof![
        3 => (0usize..64, 0..FOLDERS.len(), 0usize..16, prop::bool::weighted(0.15)).prop_map(
            |(file, folder, name, flip)| MoveSpec::File { file, folder, name, flip }
        ),
        1 => (0..FOLDERS.len(), 0..FOLDERS.len(), 0..FOLDER_NAMES.len())
            .prop_map(|(folder, parent, name)| MoveSpec::Folder { folder, parent, name }),
    ]
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

/// The file's path: a note's name with `.md`, an attachment's from [`ATTACHMENTS`].
pub(crate) fn file_name(name: usize, note: bool) -> String {
    if note {
        format!("{}.md", NAMES[name % NAMES.len()])
    } else {
        ATTACHMENTS[name % ATTACHMENTS.len()].to_owned()
    }
}

/// The paths of `files`, leaving out one whose key a sibling already holds (the API
/// refuses it); the kept indices with their paths.
pub(crate) fn paths(files: &[FileSpec]) -> Vec<(usize, VaultPath)> {
    let mut keys = BTreeSet::new();
    let mut out = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let path = join(FOLDERS[f.folder], &file_name(f.name, f.note));
        // A folder may not share a key with a file either.
        let clash = FOLDERS.iter().any(|d| fold(d) == fold(&path));
        if !clash && keys.insert(fold(&path)) {
            out.push((i, VaultPath::new(path).unwrap()));
        }
    }
    out
}

fn encode_md(path: &str) -> String {
    path.replace('%', "%25")
        .replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
}

/// `target` relative to the folder of `from`.
fn relative(from: &VaultPath, target: &str) -> String {
    let dir = from.parent();
    let d: Vec<&str> = dir
        .as_ref()
        .map_or_else(Vec::new, |d| d.as_str().split('/').collect());
    let t: Vec<&str> = target.split('/').collect();
    let mut c = 0;
    while c < d.len() && c + 1 < t.len() && d[c] == t[c] {
        c += 1;
    }
    let rest = t[c..].join("/");
    if d.len() == c {
        format!("./{rest}")
    } else {
        format!("{}{rest}", "../".repeat(d.len() - c))
    }
}

/// The path text of `link`, written in the note at `from`, among `paths`.
fn written(link: &LinkSpec, from: &VaultPath, paths: &[VaultPath], n: usize) -> String {
    let Some(target) = link.target.filter(|_| !paths.is_empty()) else {
        return format!("Nowhere {n}");
    };
    let path = &paths[target % paths.len()];
    let full = path.as_str();
    let no_md = if path.is_note() {
        &full[..full.len() - 3]
    } else {
        full
    };
    let name = path.file_name();
    let bare = if path.is_note() {
        &name[..name.len() - 3]
    } else {
        name
    };
    match link.form {
        0 => bare.to_owned(),
        1 => name.to_owned(),
        2 => {
            let segs: Vec<&str> = no_md.split('/').collect();
            segs[segs.len().saturating_sub(2)..].join("/")
        }
        3 => no_md.to_owned(),
        4 => format!("/{no_md}"),
        5 => relative(from, full),
        6 => bare.to_lowercase(),
        _ => format!("Nowhere {n}"),
    }
}

/// The text of a note at `from` with the links of `spec`, resolved against `paths`.
pub(crate) fn render(spec: &NoteSpec, from: &VaultPath, paths: &[VaultPath]) -> String {
    let mut text = String::new();
    if !spec.props.is_empty() {
        text.push_str("---\ntitle: x\nrelated:\n");
        for (n, link) in spec.props.iter().enumerate() {
            let fragment = match link.deco {
                1 => "#Heading",
                2 => "#^blk",
                _ => "",
            };
            let alias = if link.deco >= 3 { "|shown" } else { "" };
            let path = written(link, from, paths, n);
            text.push_str(&format!("  - \"[[{path}{fragment}{alias}]]\"\n"));
        }
        text.push_str("---\n");
    }
    text.push_str("# Heading\n\nSome words, `[[Foo]]` in code, and [[Foo]]] text.\n\n");
    for (n, link) in spec.body.iter().enumerate() {
        let path = written(link, from, paths, n + 10);
        let (fragment, alias) = match link.deco {
            1 => ("#Heading", None),
            2 => ("#^blk", None),
            3 => ("", Some("shown")),
            4 => ("#Heading", Some("shown")),
            _ => ("", None),
        };
        let line = match link.syntax {
            0 | 3 => {
                let bang = if link.syntax == 3 { "!" } else { "" };
                let alias = alias.map_or_else(String::new, |a| format!("|{a}"));
                format!("{bang}[[{path}{fragment}{alias}]]")
            }
            1 | 4 => {
                let bang = if link.syntax == 4 { "!" } else { "" };
                let alias = alias.unwrap_or("text");
                format!("{bang}[{alias}]({}{fragment})", encode_md(&path))
            }
            _ => {
                let alias = alias.unwrap_or("text");
                format!("[{alias}](<{path}{fragment}>)")
            }
        };
        text.push_str(&format!("Line {n}: {line} end.\n"));
    }
    text.push_str("\nLast paragraph. ^blk\n");
    text
}

/// What must not change when links are rewritten: the text with every link's path part
/// cut out (body links by their spans, property links by their brackets), and each link's
/// kind, heading, block and display text.
pub(crate) fn skeleton(text: &str) -> String {
    let meta = parse_note(text);
    let mut body: Vec<_> = meta.links.iter().chain(&meta.embeds).collect();
    body.sort_by_key(|l| l.span.start);
    let mut out = String::new();
    let mut at = 0;
    let fm_end = meta.frontmatter.as_ref().map_or(0, |f| f.span.end);
    // Property links: every `[[…]]` of the properties block, its path cut out.
    let yaml = &text[..fm_end];
    let mut rest = yaml;
    while let Some(open) = rest.find("[[") {
        out.push_str(&rest[..open + 2]);
        let after = &rest[open + 2..];
        let close = after.find("]]").unwrap_or(after.len());
        let inner = &after[..close];
        let cut = inner.find(['#', '|']).unwrap_or(inner.len());
        out.push_str("<P>");
        out.push_str(&inner[cut..]);
        rest = &after[close..];
    }
    out.push_str(rest);
    at = at.max(fm_end);
    for link in body {
        out.push_str(&text[at..link.span.start]);
        out.push_str(&format!(
            "<L {:?} {} {:?} {:?} {:?}>",
            link.kind,
            text[link.span.start..].starts_with('!'),
            link.target.heading,
            link.target.block,
            link.alias
        ));
        at = link.span.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The path part of each link of `text`: body links and embeds in order, then property
/// links.
pub(crate) fn link_paths(text: &str) -> Vec<String> {
    let meta = parse_note(text);
    let mut body: Vec<_> = meta.links.iter().chain(&meta.embeds).collect();
    body.sort_by_key(|l| l.span.start);
    body.iter()
        .map(|l| l.target.path.clone())
        .chain(meta.property_links.iter().map(|l| l.target.path.clone()))
        .collect()
}

/// The moves `spec` makes on the files at `paths`, or `None` when the vault would refuse
/// it (a name or key already taken, a folder moved into itself, nothing to move).
pub(crate) fn moves(paths: &[VaultPath], spec: &MoveSpec) -> Option<Vec<(VaultPath, VaultPath)>> {
    let moves: Vec<(VaultPath, VaultPath)> = match spec {
        MoveSpec::File {
            file,
            folder,
            name,
            flip,
        } => {
            let old = paths.get(file % paths.len().max(1))?;
            let new = if *flip {
                let name = old.file_name();
                let flipped: String = if name.starts_with(char::is_uppercase) {
                    name.to_lowercase()
                } else {
                    let mut c = name.chars();
                    c.next().map(|f| f.to_uppercase().chain(c).collect())?
                };
                old.parent()
                    .map_or_else(|| flipped.clone(), |d| join(d.as_str(), &flipped))
            } else {
                join(FOLDERS[*folder], &file_name(*name, old.is_note()))
            };
            vec![(old.clone(), VaultPath::new(new).ok()?)]
        }
        MoveSpec::Folder {
            folder,
            parent,
            name,
        } => {
            let from = FOLDERS[*folder];
            let to = join(FOLDERS[*parent], FOLDER_NAMES[*name]);
            let prefix = format!("{from}/");
            if from.is_empty() || to == from || to.starts_with(&prefix) {
                return None;
            }
            // The destination folder must not exist yet (the vault refuses its name).
            let taken = paths.iter().any(|p| {
                fold(p.as_str()).starts_with(&format!("{}/", fold(&to)))
                    || fold(p.as_str()) == fold(&to)
            });
            if taken {
                return None;
            }
            paths
                .iter()
                .filter_map(|p| {
                    let rest = p.as_str().strip_prefix(&prefix)?;
                    Some((p.clone(), VaultPath::new(join(&to, rest)).ok()?))
                })
                .collect()
        }
    };
    if moves.is_empty() {
        return None;
    }
    // Every file and folder key stays unique, and no file takes a folder's key.
    let after: Vec<String> = paths
        .iter()
        .map(|p| {
            let new = moves.iter().find(|(a, _)| a == p).map_or(p, |(_, b)| b);
            fold(new.as_str())
        })
        .collect();
    let unique: BTreeSet<&String> = after.iter().collect();
    let folders: BTreeSet<String> = after
        .iter()
        .flat_map(|p| {
            let segs: Vec<&str> = p.split('/').collect();
            (1..segs.len())
                .map(move |k| segs[..k].join("/"))
                .collect::<Vec<_>>()
        })
        .collect();
    (unique.len() == after.len() && !after.iter().any(|p| folders.contains(p))).then_some(moves)
}
