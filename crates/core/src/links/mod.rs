//! Link resolution, as Obsidian does it (row P1-03; the rules are written out in
//! `docs/design/link-resolution.md`).
//!
//! Three layers:
//!
//! - [`LinkIndex`] is the pure part: a table of the vault's file paths that answers "which
//!   file does this link path name, written in this note?". No I/O, no ids.
//! - [`check_fragment`] decides whether the `#Heading` or `#^block` part of a link exists in
//!   the target note's [`NoteMetadata`](crate::markdown::NoteMetadata).
//! - [`Vault::resolve_link`](crate::Vault::resolve_link),
//!   [`Vault::resolve_target`](crate::Vault::resolve_target) and
//!   [`Vault::resolve_all_links`](crate::Vault::resolve_all_links) put the two together on an
//!   open vault, with file ids.
//! - [`Relinker`] (P1-08a) rewrites the links of a note when files move, so that each link
//!   still names the file it named; `Vault::rename` with `update_links` applies it.
//!
//! Summary of the rules (every one has a test, and the fixture vault's `expected-links.json`
//! pins them end to end):
//!
//! - A link names a file, never an alias. `aliases` in the properties feed autocomplete and
//!   unlinked mentions in Obsidian, not resolution, so `[[Ada]]` stays unresolved when only
//!   `Ada Lovelace.md` lists the alias `Ada`.
//! - Matching ignores case and Unicode normalization (NFC plus lower case, like
//!   [`PathKey`](crate::api::PathKey)).
//! - `.md` may be left out. The text is tried as written first, then with `.md` added, so
//!   `[[Welcome]]`, `[[Welcome.md]]` and `[[v1.2 notes]]` (a dot is not an extension) work, and
//!   `[[pixel.png]]` finds an attachment anywhere in the vault.
//! - A path with folders matches the end of a file's path: `[[Archive/Old Project]]` finds
//!   `Projects/Archive/Old Project.md`.
//! - Several files match: the one in the note's own folder, then the one at exactly that path
//!   from the vault root, then the shortest path (fewest folders, then fewest bytes, then
//!   path order).
//! - `./x` and `../x` are relative to the note's folder and match exactly; one that climbs
//!   out of the vault is unresolved. A leading `/` means from the vault root.
//! - Markdown links resolve by the same rules (their destination is percent-decoded by the
//!   parser first), so `[x](Twin.md)` and `[x](../Index.md)` both work.
//! - A heading or block that does not exist does not make the link unresolved. The file
//!   is found and [`Fragment`] says the heading or block is missing.
//! - Files and folders whose path has a segment starting with `.` are not link targets.

mod editor;
mod fragment;
mod index;
mod rewrite;
mod vault;

#[cfg(test)]
pub(crate) mod tests;

pub use editor::{LinkSuggestion, ResolvedTarget, SuggestionKind};
pub use fragment::check_fragment;
pub use index::LinkIndex;
pub use rewrite::{NoteRewrite, Relinker, TextEdit};
pub(crate) use rewrite::{link_at, named, names, refill, remap};

use serde::{Deserialize, Serialize};

use crate::api::{FileId, VaultPath};
use crate::markdown::LinkTarget;

/// What became of the `#heading` or `#^block` part of a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum Fragment {
    /// The link has no heading or block.
    #[default]
    None,
    /// The heading exists in the target note.
    Heading,
    /// The block id exists in the target note.
    Block,
    /// The target note has no such heading.
    MissingHeading,
    /// The target note has no such block id.
    MissingBlock,
    /// The target is not a note (`file.pdf#page=2`): the part after `#` is for the viewer.
    Ignored,
}

/// Where a link points.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum Resolution {
    /// A file in the vault.
    Resolved {
        /// The file.
        id: FileId,
        /// Where it is now.
        path: VaultPath,
        /// What became of the heading or block part.
        fragment: Fragment,
    },
    /// No file in the vault has that name.
    Unresolved,
}

impl Resolution {
    /// The file's path, if the link resolved.
    #[must_use]
    pub fn path(&self) -> Option<&VaultPath> {
        match self {
            Self::Resolved { path, .. } => Some(path),
            Self::Unresolved => None,
        }
    }

    /// Whether a file was found.
    #[must_use]
    pub fn is_resolved(&self) -> bool {
        matches!(self, Self::Resolved { .. })
    }
}

/// Where in a note a link was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum LinkOrigin {
    /// A link in the body.
    Link,
    /// An embed in the body.
    Embed,
    /// A wikilink inside a property.
    Property,
}

/// One link of one note and what it resolves to: a row of
/// [`Vault::resolve_all_links`](crate::Vault::resolve_all_links).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedLink {
    /// The note that holds the link.
    pub from: VaultPath,
    /// Body link, embed or property.
    pub origin: LinkOrigin,
    /// The link as written, such as `[[Welcome|home]]`; for a property `key: [[target]]`.
    pub raw: String,
    /// The parsed target.
    pub target: LinkTarget,
    /// What it resolves to.
    pub resolution: Resolution,
}

/// The target as it is written after `[[`: `path#heading` or `path#^block`.
pub(crate) fn target_text(target: &LinkTarget) -> String {
    let mut text = target.path.clone();
    if let Some(heading) = &target.heading {
        text.push('#');
        text.push_str(heading);
    }
    if let Some(block) = &target.block {
        text.push_str("#^");
        text.push_str(block);
    }
    text
}
