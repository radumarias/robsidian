//! The data types that make up a note's metadata.
//!
//! Every type derives `Serialize` and `Deserialize` so the metadata can cross the Wasm
//! boundary as plain data, and `ts_rs::TS` with feature `ts`. They are re-exported from
//! [`crate::api`], since `NoteMetadata` is the reply to `ParseMarkdown` and `Metadata`.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// A range of the note's source text.
///
/// `start` and `end` are offsets into the string that was parsed, with `end` exclusive.
/// [`parse_note`](super::parse_note) gives UTF-8 byte offsets, so
/// `&source[span.start..span.end]` is the matched text. What crosses a boundary (the
/// `parseMarkdown` and `metadata` replies) is UTF-16 code units, converted in place by
/// [`NoteMetadata::to_utf16`], so the editor can use a range directly. `line` is the
/// 1-based line the range starts on and is the same in both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Span {
    /// Offset of the first unit: a UTF-8 byte, or a UTF-16 code unit after conversion.
    pub start: usize,
    /// Offset one past the last unit.
    pub end: usize,
    /// 1-based line number of `start`.
    pub line: usize,
}

/// A value in the note's YAML properties (frontmatter).
///
/// Serializes untagged, so it reads as ordinary JSON: `null`, a boolean, a number, a
/// string, an array, or an object. YAML dates and timestamps stay strings, as they do in
/// Obsidian's property editor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(untagged)]
pub enum PropertyValue {
    /// YAML `null`, `~`, or an empty value.
    Null,
    /// A YAML boolean.
    Bool(bool),
    /// A YAML integer that fits in `i64`.
    Integer(#[cfg_attr(feature = "ts", ts(type = "number"))] i64),
    /// A YAML float, or an integer too large for `i64`.
    Float(f64),
    /// A YAML string, date or timestamp.
    String(String),
    /// A YAML sequence.
    List(Vec<PropertyValue>),
    /// A YAML mapping, in source order.
    Map(IndexMap<String, PropertyValue>),
}

/// The YAML block at the very start of a note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Frontmatter {
    /// The block including its `---` fences.
    pub span: Span,
    /// The properties in source order. Empty when `error` is set.
    pub properties: IndexMap<String, PropertyValue>,
    /// Why the YAML could not be read, if it could not. The note is still parsed.
    pub error: Option<String>,
}

/// Where a link points, split into the parts Obsidian understands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LinkTarget {
    /// The note or file part, as written (wikilinks) or percent-decoded (Markdown links).
    /// Empty for a link into the same note such as `[[#Heading]]`.
    pub path: String,
    /// The text after `#`, for a link to a heading. Nested headings keep their `#`.
    pub heading: Option<String>,
    /// The id after `#^`, for a link to a block, without the caret.
    pub block: Option<String>,
}

/// Which syntax a link was written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    /// `[[target]]` or `![[target]]`.
    Wiki,
    /// `[text](target)` or `![alt](target)`.
    Markdown,
}

/// A link or an embed in the note body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Link {
    /// The syntax used.
    pub kind: LinkKind,
    /// Where it points.
    pub target: LinkTarget,
    /// The display text after the pipe of a wikilink, or the text of a Markdown link.
    /// For an embed this is the size or alt text, such as `100x50`.
    pub alias: Option<String>,
    /// The whole link including `!`, brackets and destination.
    pub span: Span,
}

/// A wikilink found inside a string property such as `related: "[[Note]]"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct PropertyLink {
    /// The top-level property the link was found under.
    pub key: String,
    /// Where it points.
    pub target: LinkTarget,
    /// The display text after the pipe, if any.
    pub alias: Option<String>,
}

/// An inline `#tag` in the note body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Tag {
    /// The tag without `#`; nested tags keep their slashes, as in `project/alpha`.
    pub name: String,
    /// The tag including `#`.
    pub span: Span,
}

/// A heading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Heading {
    /// 1 to 6.
    pub level: u8,
    /// The heading as plain text: inline markup removed, link text kept.
    pub text: String,
    /// The heading line, or both lines for a setext heading.
    pub span: Span,
}

/// A block identifier such as `^quote-1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct BlockId {
    /// The id without the caret.
    pub id: String,
    /// The `^id` marker.
    pub span: Span,
}

/// Whether a callout can be folded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Fold {
    /// `[!type]+`: foldable, starts open.
    Expanded,
    /// `[!type]-`: foldable, starts closed.
    Collapsed,
}

/// A callout: a block quote that starts with `[!type]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Callout {
    /// The type in lower case, such as `note` or `warning`.
    pub kind: String,
    /// `None` when the callout cannot be folded.
    pub fold: Option<Fold>,
    /// The custom title as plain text. `None` when the callout has no title.
    pub title: Option<String>,
    /// The text after a `|` in the type, such as `[!note|wide]`.
    pub metadata: Option<String>,
    /// The whole block quote.
    pub span: Span,
}

/// A task list item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Task {
    /// The character between the brackets. A space means open; `x`, `/`, `-` and any other
    /// character are custom statuses.
    pub status: char,
    /// True for any status other than a space, which is how Obsidian ticks a checkbox.
    pub checked: bool,
    /// The rest of the first line, untouched: emoji dates, priorities, links and tags
    /// included. Parsing those is the job of the Tasks row.
    pub text: String,
    /// How many list items this one is nested inside.
    pub depth: usize,
    /// The first line of the item, from its list marker.
    pub span: Span,
}

/// Everything the core knows about one note after parsing it.
///
/// Fields are in source order unless noted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NoteMetadata {
    /// The YAML properties block, if the note starts with one.
    pub frontmatter: Option<Frontmatter>,
    /// The `title` property, if it is a string.
    pub title: Option<String>,
    /// The `aliases` (or legacy `alias`) property, as a list.
    pub aliases: Vec<String>,
    /// The `tags` (or legacy `tag`) property, without `#`, valid names only.
    pub frontmatter_tags: Vec<String>,
    /// Inline `#tags` in the body.
    pub tags: Vec<Tag>,
    /// Links in the body: wikilinks and Markdown links to local files.
    pub links: Vec<Link>,
    /// Embeds in the body: `![[...]]` and `![](...)` of local files.
    pub embeds: Vec<Link>,
    /// Wikilinks inside string properties.
    pub property_links: Vec<PropertyLink>,
    /// Headings.
    pub headings: Vec<Heading>,
    /// Block identifiers.
    pub block_ids: Vec<BlockId>,
    /// Callouts, outer ones before the ones nested in them.
    pub callouts: Vec<Callout>,
    /// Task list items, nested ones included.
    pub tasks: Vec<Task>,
}

impl NoteMetadata {
    /// Every tag on the note, frontmatter first then inline, without `#` and without
    /// duplicates. Parents of nested tags are not added.
    #[must_use]
    pub fn all_tags(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        self.frontmatter_tags
            .iter()
            .cloned()
            .chain(self.tags.iter().map(|t| t.name.clone()))
            .filter(|t| seen.insert(t.clone()))
            .collect()
    }
}
