//! Link resolution as the index sees it: the index finds the candidates, a
//! [`LinkResolver`] picks one.
//!
//! P1-03 owns Obsidian's resolution rules. Until it lands, [`BasenameResolver`] stands in:
//! it matches by file name, then by the path written in the link.

use super::keys::text_key;
use crate::api::VaultPath;
use crate::env::{MaybeSend, MaybeSync};

/// Picks the file a link points to.
///
/// The index calls it with every visible file whose [`name_key`](super::name_key) equals
/// the target's [`link_key`](super::link_key), so a resolver never sees the whole vault.
/// It must be a pure function of its arguments: the index re-resolves a link only when
/// the candidates under its key change or its note moves.
pub trait LinkResolver: MaybeSend + MaybeSync + 'static {
    /// The index into `candidates` of the file `target` points to from the note at
    /// `from`, or `None` for an unresolved link. `target` is the link's path part as
    /// written, never empty. `candidates` is sorted by path and never empty.
    fn resolve(&self, from: &VaultPath, target: &str, candidates: &[&VaultPath]) -> Option<usize>;
}

/// The stand-in until P1-03's rules: a target with a folder part matches a file whose
/// path ends with it; a bare name prefers a file in the linking note's folder, then the
/// shortest path, then the first path in order.
#[derive(Clone, Copy, Debug, Default)]
pub struct BasenameResolver;

/// `path` folded for comparison, a note's `.md` removed.
fn folded(path: &VaultPath) -> String {
    let key = text_key(path.as_str());
    if path.is_note() {
        key[..key.len() - 3].to_owned()
    } else {
        key
    }
}

impl LinkResolver for BasenameResolver {
    fn resolve(&self, from: &VaultPath, target: &str, candidates: &[&VaultPath]) -> Option<usize> {
        let target = target.trim_start_matches("./").trim_start_matches('/');
        if candidates.len() == 1 && !target.contains('/') {
            // The key matched and there is no folder part to check.
            return Some(0);
        }
        let want = text_key(target);
        let want = want.strip_suffix(".md").unwrap_or(&want);
        if want.contains('/') {
            let suffix = format!("/{want}");
            return candidates.iter().position(|c| {
                let f = folded(c);
                f == want || f.ends_with(&suffix)
            });
        }
        let here = from.parent();
        if let Some(i) = candidates.iter().position(|c| c.parent() == here) {
            return Some(i);
        }
        candidates
            .iter()
            .enumerate()
            .min_by_key(|(_, c)| c.as_str().matches('/').count())
            .map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap()
    }

    #[test]
    fn basename_resolver_prefers_the_folder_then_the_shortest_path() {
        let r = BasenameResolver;
        let a = p("A/Note.md");
        let b = p("B/C/Note.md");
        let root = p("Note.md");
        let from_b = p("B/C/Other.md");
        let from_x = p("X/Other.md");
        assert_eq!(r.resolve(&from_b, "Note", &[&a, &b, &root]), Some(1));
        assert_eq!(r.resolve(&from_x, "note", &[&a, &b, &root]), Some(2));
        assert_eq!(r.resolve(&from_x, "note", &[&a, &b]), Some(0));
        assert_eq!(r.resolve(&from_x, "C/Note", &[&a, &b, &root]), Some(1));
        assert_eq!(r.resolve(&from_x, "B/C/Note.md", &[&a, &b]), Some(1));
        assert_eq!(r.resolve(&from_x, "D/Note", &[&a, &b]), None);
    }
}
