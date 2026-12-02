//! What the editor asks while a note is being written (row P1-06c): where the links in the
//! text point, and what to offer after `[[`.
//!
//! - [`Vault::resolve_targets`] resolves many link targets written in one note with one table of
//!   paths, and says which part of the target note a heading or block link names, so that an
//!   embed can show it.
//! - [`Vault::suggest_links`] answers the autocomplete: notes and other files by name, aliases,
//!   and, after a `#` in the link, the headings or block ids of the note the link names. Every
//!   suggestion carries the text to put between `[[` and `]]`, in the shortest form that still
//!   resolves to the file from the note being written (`docs/design/link-resolution.md`).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::fragment::{find_heading, heading_key, heading_parts};
use super::vault::Resolver;
use super::{Fragment, LinkIndex, Resolution};
use crate::Vault;
use crate::api::{AliasRef, FileId, VaultPath, fold};
use crate::error::Result;
use crate::markdown::{LinkTarget, NoteMetadata, Span, offsets_to_utf16, parse_note};

/// Most suggestions one request returns.
const MAX_SUGGESTIONS: usize = 200;
/// Longest text of a block suggestion's `detail`, in characters.
const DETAIL_CHARS: usize = 80;

/// One link target resolved: the file, and for a heading or block link that exists, the part of
/// the note it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ResolvedTarget {
    /// What the target names.
    pub resolution: Resolution,
    /// For a heading that exists: the heading and everything under it, up to the next heading
    /// of the same or a higher level. For a block that exists: the paragraph or list item the
    /// id labels, without the id. A range in the target note's text, in UTF-16 code units, as
    /// `readText` returns it; `null` for every other link.
    pub range: Option<Span>,
}

/// What a suggestion is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum SuggestionKind {
    /// A note or another file, by its name.
    Note,
    /// A note, by one of its aliases.
    Alias,
    /// A heading of a note.
    Heading,
    /// A block id of a note.
    Block,
}

/// One entry of the list offered after `[[`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct LinkSuggestion {
    /// What it is.
    pub kind: SuggestionKind,
    /// The file the link would point to.
    pub id: FileId,
    /// Where that file is, for the list to tell notes of one name apart.
    pub path: VaultPath,
    /// The main text of the entry: the file's name (a note's without `.md`), the alias, the
    /// heading's text or the block id.
    pub label: String,
    /// The text to put between `[[` and `]]`: `Name`, `Folder/Name` where the name alone would
    /// name another file, `Name|Alias`, `Name#Heading` or `Name#^block`. Resolved from the note
    /// being written, it names `path`.
    pub insert: String,
    /// The heading's level (1 to 6).
    pub level: Option<u8>,
    /// For a block, the start of the text it labels.
    pub detail: Option<String>,
}

// ---- Resolving ---------------------------------------------------------------------------

impl Vault {
    /// Resolves link targets written in the note `from`, all against one table of the vault's
    /// paths (`O(files)` once, not per link). Answers come in the order of `targets`.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed); [`Error::NotFound`](crate::Error::NotFound)
    /// when `from` is not a file of the vault.
    pub async fn resolve_targets(
        &self,
        from: FileId,
        targets: &[LinkTarget],
    ) -> Result<Vec<ResolvedTarget>> {
        let from = self.entry(from).await?.path;
        let mut resolver = Resolver::new(self).await?;
        // Text and metadata of the notes a heading or block link named, read once each.
        let mut notes: HashMap<VaultPath, Option<(String, NoteMetadata)>> = HashMap::new();
        let mut out = Vec::with_capacity(targets.len());
        for target in targets {
            let resolution = resolver.resolve(&from, target).await;
            let range = match &resolution {
                Resolution::Resolved {
                    id,
                    path,
                    fragment: Fragment::Heading | Fragment::Block,
                } => {
                    if !notes.contains_key(path) {
                        let read = self
                            .read_text(*id)
                            .await
                            .ok()
                            .map(|text| (parse_note(&text), text))
                            .map(|(meta, text)| (text, meta));
                        notes.insert(path.clone(), read);
                    }
                    notes
                        .get(path)
                        .and_then(Option::as_ref)
                        .and_then(|(text, meta)| range_of(text, meta, target))
                }
                _ => None,
            };
            out.push(ResolvedTarget { resolution, range });
        }
        Ok(out)
    }
}

/// The range a heading or block link names, in UTF-16 code units.
fn range_of(text: &str, meta: &NoteMetadata, target: &LinkTarget) -> Option<Span> {
    let (mut start, mut end) = if let Some(heading) = &target.heading {
        section(text, meta, find_heading(meta, &heading_parts(heading))?)
    } else {
        let wanted = fold(target.block.as_deref()?);
        let marker = meta.block_ids.iter().find(|b| fold(&b.id) == wanted)?;
        block_text(text, marker.span.start)
    };
    let line = text[..start].matches('\n').count() + 1;
    offsets_to_utf16(text, &mut [&mut start, &mut end]);
    Some(Span { start, end, line })
}

/// The bytes of heading number `at` and what is under it.
fn section(text: &str, meta: &NoteMetadata, at: usize) -> (usize, usize) {
    let heading = &meta.headings[at];
    let end = meta.headings[at + 1..]
        .iter()
        .find(|next| next.level <= heading.level)
        .map_or(text.len(), |next| next.span.start);
    (
        heading.span.start,
        heading.span.start + text[heading.span.start..end].trim_end().len(),
    )
}

/// Whether a line starts a list item.
fn is_list_item(line: &str) -> bool {
    let line = line.trim_start();
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        return matches!(line.as_bytes().get(digits), Some(b'.' | b')'))
            && line[digits + 1..].starts_with([' ', '\t']);
    }
    line.starts_with(['-', '*', '+']) && line[1..].starts_with([' ', '\t'])
}

/// The bytes of the block a `^id` marker at `marker` labels, without the marker. A marker at
/// the end of a line labels that line's paragraph, or that list item; a marker alone on its
/// line labels the paragraph (quote, table) above it.
fn block_text(text: &str, marker: usize) -> (usize, usize) {
    let line_start = text[..marker].rfind('\n').map_or(0, |i| i + 1);
    let (end, mut start) = if text[line_start..marker].trim().is_empty() {
        let above = text[..line_start].trim_end();
        (above.len(), above.rfind('\n').map_or(0, |i| i + 1))
    } else {
        let before = text[..marker].trim_end();
        (before.len(), line_start)
    };
    // Up to the blank line before it, but a list item is its own line.
    if !is_list_item(&text[start..]) {
        while start > 0 {
            let before = &text[..start - 1];
            let prev = before.rfind('\n').map_or(0, |i| i + 1);
            if text[prev..start - 1].trim().is_empty() {
                break;
            }
            start = prev;
        }
    }
    (start, end.max(start))
}

// ---- Suggesting --------------------------------------------------------------------------

/// A candidate before its text is made: ordered by `(score, kind, gap, length, path)`.
struct Ranked {
    score: u8,
    gap: usize,
    chars: usize,
    alias: bool,
    path: VaultPath,
    id: FileId,
    label: String,
}

impl Ranked {
    fn key(&self) -> (u8, bool, usize, usize, &VaultPath, &str) {
        (
            self.score,
            self.alias,
            self.gap,
            self.chars,
            &self.path,
            &self.label,
        )
    }
}

impl Vault {
    /// What to offer after `[[`: `query` is the text typed since the brackets.
    ///
    /// - Without `#` or `|`: notes and other files whose name or path matches, and the aliases
    ///   that match, best first (exact name, name prefix, a word of the name, anywhere in the
    ///   name, in the path, then letters in order). An empty query lists the vault in path
    ///   order. Hidden files are never offered.
    /// - With `#`: the headings of the note the text before it names (this note when empty).
    ///   With `#^`: its block ids.
    /// - With `|`: nothing; the alias is being typed.
    ///
    /// At most `limit` entries (200 at most). A heading or block of a file that is not a note,
    /// or of a target that does not resolve, gives an empty list.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`](crate::Error::Closed); [`Error::NotFound`](crate::Error::NotFound)
    /// when `from` is not a file of the vault.
    pub async fn suggest_links(
        &self,
        from: FileId,
        query: &str,
        limit: u32,
    ) -> Result<Vec<LinkSuggestion>> {
        let from = self.entry(from).await?.path;
        let limit = usize::try_from(limit).map_or(MAX_SUGGESTIONS, |l| l.min(MAX_SUGGESTIONS));
        if limit == 0 || query.contains(['|', '\n']) {
            return Ok(Vec::new());
        }
        let resolver = Resolver::new(self).await?;
        if let Some((target, fragment)) = query.split_once('#') {
            return self
                .suggest_fragments(&resolver, &from, target, fragment, limit)
                .await;
        }
        let aliases = self.aliases(None).await?;
        Ok(suggest_files(&resolver, &from, query, &aliases, limit))
    }

    async fn suggest_fragments(
        &self,
        resolver: &Resolver<'_>,
        from: &VaultPath,
        target: &str,
        fragment: &str,
        limit: usize,
    ) -> Result<Vec<LinkSuggestion>> {
        let path = if target.trim().is_empty() {
            from.clone()
        } else if let Some(path) = resolver.index.resolve(from, target) {
            path.clone()
        } else {
            return Ok(Vec::new());
        };
        let Some(id) = resolver.ids.get(&path).copied().filter(|_| path.is_note()) else {
            return Ok(Vec::new());
        };
        let Ok(text) = self.read_text(id).await else {
            return Ok(Vec::new());
        };
        let meta = parse_note(&text);
        let mut out = Vec::new();
        if let Some(block) = fragment.strip_prefix('^') {
            let wanted = fold(block.trim());
            for marker in &meta.block_ids {
                if !fold(&marker.id).contains(&wanted) {
                    continue;
                }
                let (start, end) = block_text(&text, marker.span.start);
                out.push(LinkSuggestion {
                    kind: SuggestionKind::Block,
                    id,
                    path: path.clone(),
                    label: marker.id.clone(),
                    insert: format!("{target}#^{}", marker.id),
                    level: None,
                    detail: Some(excerpt(&text[start..end])).filter(|d| !d.is_empty()),
                });
            }
        } else {
            // `Note#A#B`: what is typed after the last `#` filters, the rest is kept.
            let (kept, typed) = fragment.rsplit_once('#').unwrap_or(("", fragment));
            let wanted = heading_key(typed);
            let cleaned: Vec<String> = meta
                .headings
                .iter()
                .map(|h| clean_heading(&h.text))
                .collect();
            let keys: Vec<String> = meta.headings.iter().map(|h| heading_key(&h.text)).collect();
            for (at, heading) in meta.headings.iter().enumerate() {
                let (Some(text), Some(key)) = (cleaned.get(at), keys.get(at)) else {
                    continue;
                };
                if text.is_empty() || !key.contains(&wanted) {
                    continue;
                }
                let name = if kept.is_empty() && keys.iter().filter(|k| *k == key).count() > 1 {
                    // The same heading twice: name it through its parents.
                    ancestors(&meta, &cleaned, at)
                } else if kept.is_empty() {
                    text.clone()
                } else {
                    format!("{kept}#{text}")
                };
                out.push(LinkSuggestion {
                    kind: SuggestionKind::Heading,
                    id,
                    path: path.clone(),
                    label: text.clone(),
                    insert: format!("{target}#{name}"),
                    level: Some(heading.level),
                    detail: None,
                });
            }
        }
        out.truncate(limit);
        Ok(out)
    }
}

/// A heading as it is written in a link: the characters that cannot be in one (`# | ^ : [ ]`)
/// become spaces, runs of white space become one space.
fn clean_heading(text: &str) -> String {
    text.chars()
        .map(|c| {
            if matches!(c, '#' | '|' | '^' | ':' | '[' | ']') {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `A#B#C`: the heading `at` and the headings it is under, outermost first.
fn ancestors(meta: &NoteMetadata, cleaned: &[String], at: usize) -> String {
    let mut chain = vec![cleaned[at].clone()];
    let mut level = meta.headings[at].level;
    for i in (0..at).rev() {
        if meta.headings[i].level < level {
            level = meta.headings[i].level;
            if !cleaned[i].is_empty() {
                chain.push(cleaned[i].clone());
            }
        }
    }
    chain.reverse();
    chain.join("#")
}

/// The start of a block's text on one line.
fn excerpt(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= DETAIL_CHARS {
        return flat;
    }
    let cut: String = flat.chars().take(DETAIL_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// How well `query` (folded, trimmed) matches a name: the score (lower is better) and, for
/// letters in order, how far apart they are.
fn score(query: &str, name: &str, path: &str) -> Option<(u8, usize)> {
    if query.is_empty() {
        return Some((0, 0));
    }
    if name == query {
        return Some((0, 0));
    }
    if name.starts_with(query) {
        return Some((1, 0));
    }
    let word_start = name.match_indices(query).any(|(at, _)| {
        name[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric())
    });
    if word_start {
        return Some((2, 0));
    }
    if name.contains(query) {
        return Some((3, 0));
    }
    if path.contains(query) || query.split_whitespace().all(|w| path.contains(w)) {
        return Some((4, 0));
    }
    if let Some(gap) = in_order(query, name) {
        return Some((5, gap));
    }
    in_order(query, path).map(|gap| (6, gap))
}

/// The span of the shortest run of `text` that holds the letters of `query` in order, if
/// `text` holds them at all (greedy from the first match; a measure, not an optimum).
fn in_order(query: &str, text: &str) -> Option<usize> {
    let mut want = query.chars().filter(|c| !c.is_whitespace()).peekable();
    let mut first = None;
    let mut last = 0;
    for (at, c) in text.chars().enumerate() {
        if want.peek() == Some(&c) {
            first.get_or_insert(at);
            last = at;
            want.next();
        }
    }
    if want.peek().is_some() {
        return None;
    }
    first.map(|f| last - f)
}

/// A file's name as the list shows it: a note without `.md`, anything else as it is.
fn display_name(path: &VaultPath) -> &str {
    let name = path.file_name();
    if path.is_note() {
        &name[..name.len() - 3]
    } else {
        name
    }
}

/// The shortest text that names `path` from the note `from`: the name alone when that finds
/// the file, else the fewest folders that do (`Folder/Name`), else the whole path. A note
/// loses its `.md`; any other file keeps its extension.
fn link_text(index: &LinkIndex, from: &VaultPath, path: &VaultPath) -> String {
    let strip = |text: &str| {
        if path.is_note() {
            text[..text.len() - 3].to_owned()
        } else {
            text.to_owned()
        }
    };
    let segments: Vec<&str> = path.as_str().split('/').collect();
    for take in 1..=segments.len() {
        let text = strip(&segments[segments.len() - take..].join("/"));
        if index.resolve(from, &text) == Some(path) {
            return text;
        }
    }
    strip(path.as_str())
}

fn suggest_files(
    resolver: &Resolver<'_>,
    from: &VaultPath,
    query: &str,
    aliases: &[AliasRef],
    limit: usize,
) -> Vec<LinkSuggestion> {
    let query = fold(query.trim());
    let mut ranked: Vec<Ranked> = Vec::new();
    for (path, id) in &resolver.ids {
        if path.is_hidden() {
            continue;
        }
        let name = display_name(path);
        if let Some((score, gap)) = score(&query, &fold(name), &fold(path.as_str())) {
            ranked.push(Ranked {
                score,
                gap,
                chars: name.chars().count(),
                alias: false,
                path: path.clone(),
                id: *id,
                label: name.to_owned(),
            });
        }
    }
    for alias in aliases {
        let name = display_name(&alias.path);
        let usable = !alias.alias.is_empty()
            && !alias.alias.contains(['[', ']', '|', '\n', '#', '^'])
            && fold(&alias.alias) != fold(name)
            && resolver.ids.get(&alias.path) == Some(&alias.id);
        if !usable {
            continue;
        }
        if let Some((score, gap)) = score(&query, &fold(&alias.alias), &fold(&alias.alias)) {
            ranked.push(Ranked {
                score,
                gap,
                chars: alias.alias.chars().count(),
                alias: true,
                path: alias.path.clone(),
                id: alias.id,
                label: alias.alias.clone(),
            });
        }
    }
    ranked.sort_by(|a, b| a.key().cmp(&b.key()));
    ranked.truncate(limit);
    ranked
        .into_iter()
        .map(|r| {
            let target = link_text(&resolver.index, from, &r.path);
            LinkSuggestion {
                kind: if r.alias {
                    SuggestionKind::Alias
                } else {
                    SuggestionKind::Note
                },
                insert: if r.alias {
                    format!("{target}|{}", r.label)
                } else {
                    target
                },
                id: r.id,
                path: r.path,
                label: r.label,
                level: None,
                detail: None,
            }
        })
        .collect()
}
