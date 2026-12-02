//! The path table: which file does a link path name.

use std::collections::HashMap;

use crate::api::VaultPath;
use crate::api::fold;

struct Entry {
    path: VaultPath,
    /// The folded path.
    key: String,
}

/// The vault's file paths, indexed for link resolution. Build one from the visible files
/// and ask [`resolve`](Self::resolve) for each link. Paths with a hidden segment (`.obsidian/`,
/// `.trash/`) are left out.
///
/// ```
/// # use robsidian_core::{api::VaultPath, links::LinkIndex};
/// let paths: Vec<VaultPath> = ["Welcome.md", "Projects/Archive/Old Project.md", "Attachments/pixel.png"]
///     .into_iter()
///     .map(|p| VaultPath::new(p).unwrap())
///     .collect();
/// let index = LinkIndex::new(&paths);
/// let from = VaultPath::new("Welcome.md").unwrap();
/// let found = |target| index.resolve(&from, target).map(|p| p.as_str());
/// assert_eq!(found("welcome"), Some("Welcome.md"));
/// assert_eq!(found("Archive/Old Project"), Some("Projects/Archive/Old Project.md"));
/// assert_eq!(found("pixel.png"), Some("Attachments/pixel.png"));
/// assert_eq!(found("pixel"), None);
/// ```
pub struct LinkIndex {
    entries: Vec<Entry>,
    /// Folded path to entries (several on case-sensitive storage).
    by_key: HashMap<String, Vec<usize>>,
    /// Folded file name to entries.
    by_name: HashMap<String, Vec<usize>>,
}

/// The names to try for a link path, in order: as written, then with `.md`.
fn variants(text: &str) -> Vec<String> {
    let mut out = vec![text.to_owned()];
    if !text.to_lowercase().ends_with(".md") {
        out.push(format!("{text}.md"));
    }
    out
}

fn name_of(key: &str) -> &str {
    key.rsplit_once('/').map_or(key, |(_, name)| name)
}

fn depth(key: &str) -> usize {
    key.matches('/').count()
}

/// `base` plus `rel`, with `.` and `..` applied. `None` when it climbs out of the vault or
/// nothing is left.
fn normalize(base: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

impl LinkIndex {
    /// Indexes `paths`.
    pub fn new<'a>(paths: impl IntoIterator<Item = &'a VaultPath>) -> Self {
        let mut entries: Vec<Entry> = paths
            .into_iter()
            .filter(|p| !p.is_hidden())
            .map(|p| Entry {
                key: fold(p.as_str()),
                path: p.clone(),
            })
            .collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        entries.dedup_by(|a, b| a.path == b.path);
        let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            by_key.entry(e.key.clone()).or_default().push(i);
            by_name
                .entry(name_of(&e.key).to_owned())
                .or_default()
                .push(i);
        }
        Self {
            entries,
            by_key,
            by_name,
        }
    }

    /// How many files are indexed.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no file is indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The file a link written in the note `from` names, or `None`. `target` is the path
    /// part of the link (no `#heading`): as written for a wikilink, percent-decoded for a
    /// Markdown link. An empty `target` is the note itself.
    #[must_use]
    pub fn resolve(&self, from: &VaultPath, target: &str) -> Option<&VaultPath> {
        let target = target.trim();
        if target.is_empty() {
            let key = fold(from.as_str());
            return self.pick(self.by_key.get(&key)?, from.as_str());
        }
        let rooted = target.starts_with('/');
        let text = target.trim_start_matches('/');
        if text.is_empty() {
            return None;
        }
        let dir = from.parent();
        let dir = dir.as_ref().map_or("", VaultPath::as_str);

        // `.` and `..` segments: relative to the note's folder when the link starts with
        // one, to the vault root otherwise. Exact matches only.
        if text.split('/').any(|s| s == "." || s == "..") {
            let relative = !rooted && (text.starts_with("./") || text.starts_with("../"));
            let path = normalize(if relative { dir } else { "" }, text)?;
            return variants(&path).iter().find_map(|v| self.exact(&fold(v), v));
        }

        for variant in variants(text) {
            let key = fold(&variant);
            if !rooted {
                // Tier 1: the note's own folder.
                if !dir.is_empty() {
                    let own = format!("{dir}/{variant}");
                    if let Some(found) = self.exact(&fold(&own), &own) {
                        return Some(found);
                    }
                }
            }
            // Tier 2: exactly that path from the vault root.
            if let Some(found) = self.exact(&key, &variant) {
                return Some(found);
            }
            if rooted {
                continue;
            }
            // Tier 3: the end of a path; the shortest wins.
            let suffix = format!("/{key}");
            let best = self
                .by_name
                .get(name_of(&key))
                .into_iter()
                .flatten()
                .map(|&i| &self.entries[i])
                .filter(|e| e.key.ends_with(&suffix))
                .min_by(|a, b| {
                    depth(&a.key)
                        .cmp(&depth(&b.key))
                        .then(a.key.len().cmp(&b.key.len()))
                        .then(a.path.cmp(&b.path))
                });
            if let Some(entry) = best {
                return Some(&entry.path);
            }
        }
        None
    }

    /// The file whose folded path is `key`; on case-sensitive storage with two such files,
    /// the one spelled like `written`, else the first by path.
    fn exact(&self, key: &str, written: &str) -> Option<&VaultPath> {
        self.pick(self.by_key.get(key)?, written)
    }

    fn pick(&self, found: &[usize], written: &str) -> Option<&VaultPath> {
        found
            .iter()
            .map(|&i| &self.entries[i].path)
            .find(|p| p.as_str() == written)
            .or_else(|| found.first().map(|&i| &self.entries[i].path))
    }
}
