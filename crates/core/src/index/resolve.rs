//! Link resolution as the index sees it: the index finds the candidates, a
//! [`LinkResolver`] picks one.
//!
//! The vault's resolver is [`ObsidianResolver`], P1-03's rules
//! ([`LinkIndex`](crate::links::LinkIndex), docs/design/link-resolution.md) run over the
//! candidates.

use crate::api::VaultPath;
use crate::env::{MaybeSend, MaybeSync};
use crate::links::LinkIndex;

/// Picks the file a link points to.
///
/// The index calls it with every visible file whose [`name_key`](super::name_key) equals
/// the target's [`link_key`](super::link_key), so a resolver never sees the whole vault.
/// It must be a pure function of its arguments: the index re-resolves a link only when
/// the candidates under its key change or its note moves.
pub trait LinkResolver: MaybeSend + MaybeSync + 'static {
    /// The index into `candidates` of the file `target` points to from the note at
    /// `from`, or `None` for an unresolved link. `target` is the link's path part as
    /// written, never blank. `candidates` is sorted by path and never empty.
    fn resolve(&self, from: &VaultPath, target: &str, candidates: &[&VaultPath]) -> Option<usize>;
}

/// Obsidian's rules, as P1-03 wrote them in [`LinkIndex`].
///
/// Every file `LinkIndex::resolve` can return for a target has the target's last segment
/// as its file name, `.md` added or not, so it is among the candidates under the target's
/// key; running the rules over the candidates alone gives the same answer as over the
/// whole vault. The one exception is a target whose last segment is `.` or `..` (`[[..]]`),
/// which names a folder's note through the folder's name; such a link stays unresolved
/// in the index.
#[derive(Clone, Copy, Debug, Default)]
pub struct ObsidianResolver;

impl LinkResolver for ObsidianResolver {
    fn resolve(&self, from: &VaultPath, target: &str, candidates: &[&VaultPath]) -> Option<usize> {
        let index = LinkIndex::new(candidates.iter().copied());
        let found = index.resolve(from, target)?;
        candidates.iter().position(|c| *c == found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> VaultPath {
        VaultPath::new(s).unwrap()
    }

    #[test]
    fn the_obsidian_rules_pick_among_the_candidates() {
        let r = ObsidianResolver;
        let a = p("A/Note.md");
        let b = p("B/C/Note.md");
        let root = p("Note.md");
        let from_b = p("B/C/Other.md");
        let from_x = p("X/Other.md");
        // The note's own folder, then the vault root, then the shortest path.
        assert_eq!(r.resolve(&from_b, "Note", &[&a, &b, &root]), Some(1));
        assert_eq!(r.resolve(&from_x, "note", &[&a, &b, &root]), Some(2));
        assert_eq!(r.resolve(&from_x, "note", &[&a, &b]), Some(0));
        // A folder part matches the end of a path.
        assert_eq!(r.resolve(&from_x, "C/Note", &[&a, &b, &root]), Some(1));
        assert_eq!(r.resolve(&from_x, "B/C/Note.md", &[&a, &b]), Some(1));
        assert_eq!(r.resolve(&from_x, "D/Note", &[&a, &b]), None);
        // Relative and rooted paths match exactly.
        assert_eq!(r.resolve(&from_b, "../../A/Note", &[&a, &b]), Some(0));
        assert_eq!(r.resolve(&from_b, "/Note", &[&a, &b, &root]), Some(2));
        // `x.md` names a note, not an attachment called `x`.
        let bare = p("x");
        let note = p("x.md");
        assert_eq!(r.resolve(&from_x, "x.md", &[&bare]), None);
        assert_eq!(r.resolve(&from_x, "x.md", &[&bare, &note]), Some(1));
    }
}
