//! The `#heading` and `#^block` part of a link.

use super::Fragment;
use crate::api::fold;
use crate::markdown::{LinkTarget, NoteMetadata};

/// A heading as Obsidian compares it: the characters that cannot appear in a link
/// (`# | ^ : [ ]`) count as spaces, runs of white space are one space, case is ignored.
pub(crate) fn heading_key(text: &str) -> String {
    let spaced: String = text
        .chars()
        .map(|c| {
            if matches!(c, '#' | '|' | '^' | ':' | '[' | ']') {
                ' '
            } else {
                c
            }
        })
        .collect();
    fold(&spaced.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The index in `meta.headings` of the heading `wanted` (the parts of `A#B#C`, in order)
/// names: the last part is the heading, and each earlier part is one of its ancestors, in
/// order. The first such heading wins.
pub(crate) fn find_heading(meta: &NoteMetadata, wanted: &[String]) -> Option<usize> {
    let (last, parents) = wanted.split_last()?;
    let mut stack: Vec<(u8, String)> = Vec::new();
    for (at, heading) in meta.headings.iter().enumerate() {
        while stack
            .last()
            .is_some_and(|(level, _)| *level >= heading.level)
        {
            stack.pop();
        }
        let key = heading_key(&heading.text);
        if key == *last {
            let mut ancestors = stack.iter().map(|(_, k)| k);
            if parents.iter().all(|p| ancestors.any(|a| a == p)) {
                return Some(at);
            }
        }
        stack.push((heading.level, key));
    }
    None
}

/// The parts of a link's `heading` (`A#B#C`) as comparison keys; empty parts are dropped.
pub(crate) fn heading_parts(heading: &str) -> Vec<String> {
    heading
        .split('#')
        .map(heading_key)
        .filter(|k| !k.is_empty())
        .collect()
}

/// What the heading or block of `target` came to, in the note described by `meta`. Call it
/// for a link that resolved to a note; a link to anything else is [`Fragment::Ignored`].
///
/// Headings match without regard to case and to the characters Obsidian drops from links;
/// `A#B` means a heading `B` under a heading `A`. Block ids match without regard to case.
#[must_use]
pub fn check_fragment(meta: &NoteMetadata, target: &LinkTarget) -> Fragment {
    if let Some(heading) = &target.heading {
        if find_heading(meta, &heading_parts(heading)).is_some() {
            Fragment::Heading
        } else {
            Fragment::MissingHeading
        }
    } else if let Some(block) = &target.block {
        let wanted = fold(block);
        if meta.block_ids.iter().any(|b| fold(&b.id) == wanted) {
            Fragment::Block
        } else {
            Fragment::MissingBlock
        }
    } else {
        Fragment::None
    }
}
