//! Markdown baseline: turns a note's text into [`NoteMetadata`].
//!
//! The note is parsed once with `comrak` (`CommonMark` plus GitHub tables, strikethrough,
//! task lists and footnotes, and Obsidian wikilinks, callouts, comments and block ids).
//! Properties are read with `serde_yaml_ng`. Inline `#tags` are found with a scanner that
//! follows Obsidian's rules, because `comrak` has no tag syntax.
//!
//! Obsidian rules that hold throughout:
//!
//! - Tags, links, tasks and block ids inside code spans, code blocks, math, HTML and
//!   `%%comments%%` do not count.
//! - A tag cannot be only digits, and cannot start in the middle of a word.
//! - A property block that is not valid YAML is reported in
//!   [`Frontmatter::error`] and the rest of the note is still parsed.
//!
//! The API cannot fail: any text is a note.
//!
//! ```
//! let meta = robsidian_core::markdown::parse_note("# Hi\n\nSee [[Other note]] #todo\n");
//! assert_eq!(meta.headings[0].text, "Hi");
//! assert_eq!(meta.links[0].target.path, "Other note");
//! assert_eq!(meta.tags[0].name, "todo");
//! ```

mod extract;
mod frontmatter;
mod link;
mod model;
mod source;
mod tags;
mod tasks;
mod utf16;

#[cfg(test)]
mod tasks_tests;
#[cfg(test)]
mod tests;

pub(crate) use frontmatter::{Block as FrontmatterBlock, find as find_frontmatter, parse_yaml};
pub use model::{
    BlockId, Callout, Fold, Frontmatter, Heading, Link, LinkKind, LinkTarget, NoteMetadata,
    PropertyLink, PropertyValue, Span, Tag, Task,
};
pub use tasks::{
    OnCompletion, ParsedTask, Priority, StatusType, TaskFields, parse_task_text, parse_tasks,
};
pub(crate) use utf16::offsets_to_utf16;

pub(crate) use link::{parse_wikilink, percent_decode};

use comrak::{Arena, Options, parse_document};
use source::SourceMap;

/// The `comrak` options every note is parsed with.
fn options() -> Options<'static> {
    let mut options = Options::default();
    let ext = &mut options.extension;
    ext.strikethrough = true;
    ext.table = true;
    ext.tasklist = true;
    ext.footnotes = true;
    ext.autolink = true;
    ext.highlight = true;
    ext.math_dollars = true;
    ext.math_dollars_block = true;
    ext.wikilinks_title_after_pipe = true;
    ext.ofm_callouts = true;
    ext.ofm_comments = true;
    ext.ofm_block_ids = true;
    // Task items may use any status character, as the Tasks and Kanban plugins do.
    options.parse.relaxed_tasklist_matching = true;
    options
}

/// Parses one note.
///
/// `source` is the whole file. Offsets in the result are UTF-8 byte offsets into it, so
/// `&source[span.start..span.end]` is the matched text. What crosses a boundary is UTF-16
/// code units: call [`NoteMetadata::to_utf16`] once, when building the reply.
#[must_use]
pub fn parse_note(source: &str) -> NoteMetadata {
    parse_inner(source).0
}

/// Parses one note. Also gives, for each of `tasks`, the index of the task it is nested in.
fn parse_inner(source: &str) -> (NoteMetadata, Vec<Option<usize>>) {
    let bom = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let block = frontmatter::find(source, bom);
    let map = SourceMap::new(source, bom);

    // The properties block is blanked, not cut, so that positions stay true.
    let mut body = source.as_bytes()[bom..].to_vec();
    if let Some(b) = &block {
        for byte in &mut body[b.start - bom..b.end - bom] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    let body = String::from_utf8(body).unwrap_or_default();

    let arena = Arena::new();
    let root = parse_document(&arena, &body, &options());
    let found = extract::extract(root, &map, block.as_ref());

    let frontmatter = block.as_ref().map(|b| frontmatter::parse(&map, b));
    let props = frontmatter.as_ref().map(|f| &f.properties);
    let meta = NoteMetadata {
        title: props.and_then(frontmatter::title),
        aliases: props.map_or_else(Vec::new, frontmatter::aliases),
        frontmatter_tags: props.map_or_else(Vec::new, frontmatter::tags),
        property_links: props.map_or_else(Vec::new, frontmatter::links),
        frontmatter,
        tags: found.tags,
        links: found.links,
        embeds: found.embeds,
        headings: found.headings,
        block_ids: found.block_ids,
        callouts: found.callouts,
        tasks: found.tasks,
    };
    (meta, found.task_parents)
}
