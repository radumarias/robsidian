//! Walks the `comrak` syntax tree and collects what the metadata needs.

use super::frontmatter::Block;
use super::link::{parse_destination, parse_wikilink};
use super::model::{BlockId, Callout, Fold, Heading, Link, LinkKind, LinkTarget, Span, Tag, Task};
use super::source::{Mask, SourceMap};
use super::tags;
use comrak::nodes::{AstNode, CalloutFold, NodeCallout, NodeValue};

/// What the walk found in the body.
#[derive(Default)]
pub(crate) struct Body {
    pub tags: Vec<Tag>,
    pub links: Vec<Link>,
    pub embeds: Vec<Link>,
    pub headings: Vec<Heading>,
    pub block_ids: Vec<BlockId>,
    pub callouts: Vec<Callout>,
    pub tasks: Vec<Task>,
    /// For each task, the index in `tasks` of the nearest task it is nested in.
    pub task_parents: Vec<Option<usize>>,
}

/// The text of a node and its children with inline markup removed.
fn plain_text<'a>(node: &'a AstNode<'a>, out: &mut String) {
    match &node.data().value {
        NodeValue::Text(t) => out.push_str(t),
        NodeValue::Code(c) => out.push_str(&c.literal),
        NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
        NodeValue::Math(m) => out.push_str(&m.literal),
        NodeValue::HtmlInline(_)
        | NodeValue::CommentInline(_)
        | NodeValue::FootnoteReference(_)
        | NodeValue::BlockId(_) => {}
        _ => node.children().for_each(|c| plain_text(c, out)),
    }
}

fn text_of<'a>(node: &'a AstNode<'a>) -> String {
    let mut s = String::new();
    plain_text(node, &mut s);
    s.trim().to_string()
}

fn is_block_id(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Where a Markdown link's destination starts inside `raw`, so that `#` inside it is not
/// read as a tag. Bare and angle-bracket autolinks are all destination.
fn destination_offset(raw: &str) -> usize {
    if !raw.starts_with('[') && !raw.starts_with("![") {
        return 0;
    }
    raw.rfind("](")
        .or_else(|| raw.rfind("]["))
        .or_else(|| raw.rfind('['))
        .unwrap_or(0)
}

struct Walker<'m, 't> {
    map: &'m SourceMap<'t>,
    text: &'t str,
    mask: Mask,
    body: Body,
}

pub(crate) fn extract<'a>(
    root: &'a AstNode<'a>,
    map: &SourceMap<'_>,
    frontmatter: Option<&Block>,
) -> Body {
    let text = map.text();
    let mut walker = Walker {
        map,
        text,
        mask: Mask::new(text.len()),
        body: Body::default(),
    };
    if let Some(b) = frontmatter {
        walker.mask.set(b.start, b.end);
    }
    for node in root.descendants() {
        walker.visit(node);
    }
    walker.body.tags = tags::scan(map, &walker.mask);
    walker.body
}

impl Walker<'_, '_> {
    fn visit<'a>(&mut self, node: &'a AstNode<'a>) {
        let data = node.data();
        let Some((start, end)) = self.map.range(data.sourcepos) else {
            return;
        };
        let span = self.map.span_of(start, end);
        match &data.value {
            // Code, markup that is not prose, and comments never yield tags or links.
            NodeValue::CodeBlock(_)
            | NodeValue::HtmlBlock(_)
            | NodeValue::HtmlInline(_)
            | NodeValue::MathBlock(_)
            | NodeValue::Math(_)
            | NodeValue::Code(_)
            | NodeValue::CommentInline(_)
            | NodeValue::MultilineComment(_)
            | NodeValue::FootnoteReference(_)
            | NodeValue::Raw(_) => self.mask.set(start, end),
            NodeValue::WikiLink(w) => self.wikilink(w.embed, span),
            NodeValue::Link(l) => self.markdown_link(node, &l.url, false, span),
            NodeValue::Image(l) => self.markdown_link(node, &l.url, true, span),
            NodeValue::Heading(h) => self.body.headings.push(Heading {
                level: h.level,
                text: text_of(node),
                span,
            }),
            NodeValue::BlockId(b) => self.body.block_ids.push(BlockId {
                id: b.name.clone(),
                span,
            }),
            NodeValue::Paragraph => self.trailing_block_id(node),
            NodeValue::Callout(c) => self.callout(node, c, span),
            NodeValue::TaskItem(t) => self.task(node, t.symbol, span),
            _ => {}
        }
    }

    fn wikilink(&mut self, embed: bool, span: Span) {
        self.mask.set(span.start, span.end);
        let raw = &self.text[span.start..span.end];
        let inner = if embed {
            raw.strip_prefix('!')
        } else {
            Some(raw)
        }
        .and_then(|r| r.strip_prefix("[["))
        .and_then(|r| r.strip_suffix("]]"));
        // Obsidian does not read a wikilink that spans lines.
        if let Some(inner) = inner.filter(|i| !i.contains('\n'))
            && let Some((target, alias)) = parse_wikilink(inner)
        {
            self.push_link(embed, LinkKind::Wiki, target, alias, span);
        }
    }

    fn markdown_link<'a>(&mut self, node: &'a AstNode<'a>, url: &str, embed: bool, span: Span) {
        let raw = &self.text[span.start..span.end];
        self.mask
            .set(span.start + destination_offset(raw), span.end);
        if let Some(target) = parse_destination(url) {
            let alias = Some(text_of(node)).filter(|a| !a.is_empty());
            self.push_link(embed, LinkKind::Markdown, target, alias, span);
        }
    }

    fn push_link(
        &mut self,
        embed: bool,
        kind: LinkKind,
        target: LinkTarget,
        alias: Option<String>,
        span: Span,
    ) {
        let link = Link {
            kind,
            target,
            alias,
            span,
        };
        if embed {
            self.body.embeds.push(link);
        } else {
            self.body.links.push(link);
        }
    }

    /// `^id` alone on the last line of a paragraph labels that paragraph, as it does after a
    /// block quote or a table. `comrak` only reads it after a space.
    fn trailing_block_id<'a>(&mut self, paragraph: &'a AstNode<'a>) {
        if let Some(last) = paragraph.last_child()
            && let NodeValue::Text(t) = &last.data().value
            && let Some(id) = t.strip_prefix('^')
            && is_block_id(id)
            && last.previous_sibling().is_none_or(|p| {
                matches!(p.data().value, NodeValue::SoftBreak | NodeValue::LineBreak)
            })
            && let Some(span) = self.map.span(last.data().sourcepos)
        {
            self.body.block_ids.push(BlockId {
                id: id.to_string(),
                span,
            });
        }
    }

    fn callout<'a>(&mut self, node: &'a AstNode<'a>, c: &NodeCallout, span: Span) {
        let title = node
            .first_child()
            .filter(|t| matches!(t.data().value, NodeValue::CalloutTitle))
            .map(text_of)
            .filter(|t| !t.is_empty());
        self.body.callouts.push(Callout {
            kind: c.callout_type.to_lowercase(),
            fold: match c.fold {
                CalloutFold::None => None,
                CalloutFold::Expanded => Some(Fold::Expanded),
                CalloutFold::Collapsed => Some(Fold::Collapsed),
            },
            title,
            metadata: c.metadata.clone(),
            span,
        });
    }

    fn task<'a>(&mut self, node: &'a AstNode<'a>, symbol: Option<char>, span: Span) {
        let status = symbol.unwrap_or(' ');
        let line_end = self.map.line_end(span.line);
        let text_start = node
            .children()
            .find(|c| matches!(c.data().value, NodeValue::Paragraph))
            .and_then(|p| self.map.range(p.data().sourcepos))
            .map(|(s, _)| s.min(line_end));
        let task_text = text_start.map_or("", |s| self.text[s..line_end].trim());
        let first_line = &self.text[span.start.min(line_end)..line_end];
        let depth = node
            .ancestors()
            .skip(1)
            .filter(|a| matches!(a.data().value, NodeValue::Item(_) | NodeValue::TaskItem(_)))
            .count();
        // An enclosing task is always seen first, and starts on its own line.
        let parent = node
            .ancestors()
            .skip(1)
            .find(|a| matches!(a.data().value, NodeValue::TaskItem(_)))
            .and_then(|a| {
                let line = self
                    .map
                    .range(a.data().sourcepos)
                    .map(|(s, _)| self.map.line_of(s))?;
                self.body.tasks.iter().rposition(|t| t.span.line == line)
            });
        self.body.task_parents.push(parent);
        self.body.tasks.push(Task {
            status,
            checked: status != ' ',
            text: task_text.to_string(),
            depth,
            span: Span {
                end: span.start + first_line.trim_end().len(),
                ..span
            },
        });
    }
}
