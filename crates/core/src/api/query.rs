//! Records the index queries return (row P1-04b, `docs/design/index.md`, "Queries").
//!
//! Every position is a UTF-16 code unit, as the editor counts them, and every `line` is
//! 1-based. A [`Span`] is a range in the note's text; a [`SnippetMark`] is a range in the
//! snippet's own text.

use serde::{Deserialize, Serialize};

use super::{FileId, Heading, LinkKind, LinkOrigin, LinkTarget, Span, Task, VaultPath};
use crate::markdown::{StatusType, TaskFields};

/// A file by id and where it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FileRef {
    /// The file.
    pub id: FileId,
    /// Where it is.
    pub path: VaultPath,
}

/// One link, embed or property link of a note and what it resolves to.
///
/// A row of [`Vault::backlinks`](crate::Vault::backlinks),
/// [`Vault::outgoing_links`](crate::Vault::outgoing_links) and
/// [`Vault::unresolved_links`](crate::Vault::unresolved_links).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LinkRef {
    /// The note that holds the link.
    pub from: FileId,
    /// Where that note is.
    pub from_path: VaultPath,
    /// A body link, an embed, or a wikilink in a property.
    pub origin: LinkOrigin,
    /// The syntax it was written in. A property link is always `wiki`.
    pub syntax: LinkKind,
    /// The target as written: the path part, and the heading or block after it.
    pub target: LinkTarget,
    /// The display text after the pipe of a wikilink, the text of a Markdown link, or the
    /// size of an embed.
    pub alias: Option<String>,
    /// The top-level property a property link is under; `null` for body links.
    pub property: Option<String>,
    /// The file it resolves to; `null` when it is unresolved.
    pub to: Option<FileId>,
    /// Where that file is.
    pub to_path: Option<VaultPath>,
    /// The whole link in the note's text, brackets included; `null` for a property link
    /// (the index does not keep a position inside the properties).
    pub span: Option<Span>,
}

/// A tag and how often it is used.
///
/// Tags compare without case, and a nested tag counts under every parent: `a/b/c` is also
/// an occurrence of `a/b` and of `a`, as in Obsidian's tag pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TagCount {
    /// The tag without `#`, spelled the way it is spelled most often (ties: the smaller
    /// spelling).
    pub name: String,
    /// Occurrences in the vault: frontmatter and inline, the tag's own and its children's.
    pub count: u32,
    /// Notes that use the tag or a child of it.
    pub notes: u32,
}

/// An alias of a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct AliasRef {
    /// The alias as written in the note's `aliases` property.
    pub alias: String,
    /// The note that has it.
    pub id: FileId,
    /// Where that note is.
    pub path: VaultPath,
}

/// A task and the note it is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TaskRef {
    /// The note.
    pub id: FileId,
    /// Where it is.
    pub path: VaultPath,
    /// The task; its span is in the note's text.
    pub task: Task,
}

/// A task with what its line says (row P5-03b): a [`TaskRef`] and the Tasks plugin's fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TaskRow {
    /// The note.
    pub id: FileId,
    /// Where it is.
    pub path: VaultPath,
    /// The task; its span is in the note's text.
    pub task: Task,
    /// What the status character means.
    pub status_type: StatusType,
    /// The dates, priority, tags and recurrence of the line.
    pub fields: TaskFields,
}

/// A range of a [`Snippet`]'s text that matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SnippetMark {
    /// First UTF-16 unit.
    pub start: u32,
    /// One past the last.
    pub end: u32,
}

/// A piece of a note's text around a hit. The text has no markup, and a `…` at an end
/// means the text was cut there. Line breaks are replaced by spaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    /// The text.
    pub text: String,
    /// The matched ranges, in order and without overlap.
    pub marks: Vec<SnippetMark>,
}

/// A mention of a note's name or alias in another note's text, outside links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct Mention {
    /// The note that mentions.
    pub id: FileId,
    /// Where it is.
    pub path: VaultPath,
    /// The name or alias that was found, as the mentioned note spells it.
    pub name: String,
    /// The mention in the note's text.
    pub span: Span,
    /// The line around it, with the mention marked.
    pub context: Snippet,
}

/// A note that matches a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    /// The note.
    pub id: FileId,
    /// Where it is.
    pub path: VaultPath,
    /// The note's name: its file name without `.md`, which is what the title column of
    /// the full-text index holds.
    pub title: String,
    /// Text around the match, with the matched words marked.
    pub snippet: Snippet,
}

/// What the graph shows and hides: Obsidian's graph filters that cost nothing to apply.
///
/// Every filter acts on the nodes that would be shown; a note left with no edge after the
/// others have run is an orphan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GraphOptions {
    /// Keep nodes that have no edge. Obsidian's "Orphans".
    pub show_orphans: bool,
    /// Show link targets that are no file, as nodes of their own. The opposite of
    /// Obsidian's "Existing files only".
    pub show_unresolved: bool,
    /// Show attachments that notes link or embed. Obsidian's "Attachments".
    pub show_attachments: bool,
    /// Only notes that use this tag (with or without `#`) or a tag nested under it, and
    /// what they link to. `null` for every note.
    pub tag: Option<String>,
}

impl Default for GraphOptions {
    /// Obsidian's defaults: orphans and unresolved links shown, attachments hidden.
    fn default() -> Self {
        Self {
            show_orphans: true,
            show_unresolved: true,
            show_attachments: false,
            tag: None,
        }
    }
}

/// What a [`GraphNode`] stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum GraphNodeKind {
    /// A note.
    Note,
    /// A file that is not a note, linked or embedded by a note.
    Attachment,
    /// A link target that no file answers to. Several links to one name are one node.
    Unresolved,
}

/// One node of the vault graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GraphNode {
    /// What the node is.
    pub kind: GraphNodeKind,
    /// The file; `null` for an unresolved target.
    pub id: Option<FileId>,
    /// Where it is; `null` for an unresolved target.
    pub path: Option<VaultPath>,
    /// The name to draw: a note's file name without `.md`, an attachment's file name, or
    /// the target as written (the smallest spelling in path order when several are alike).
    pub label: String,
}

/// A directed edge: one note's links to one target, counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct GraphEdge {
    /// The index in [`VaultGraph::nodes`] of the note that links.
    pub source: u32,
    /// The index of what it links to.
    pub target: u32,
    /// Links and property links from `source` to `target`.
    pub links: u32,
    /// Embeds (`![[...]]`) from `source` to `target`.
    pub embeds: u32,
}

/// The vault as a graph: the answer to `graph`.
///
/// Nodes are the vault's files in path order, then the unresolved targets by name; edges
/// are in `(source, target)` order. A note's link to itself is not an edge. The same
/// vault and options always give the same graph.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VaultGraph {
    /// The nodes.
    pub nodes: Vec<GraphNode>,
    /// The edges, by index into `nodes`.
    pub edges: Vec<GraphEdge>,
}

/// What `outline` returns: the headings of a note, in order.
pub type Outline = Vec<Heading>;
