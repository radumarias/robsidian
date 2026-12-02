//! Inline `#tag` scanning with Obsidian's rules.

use super::model::Tag;
use super::source::{Mask, SourceMap};

fn is_emoji(c: char) -> bool {
    matches!(c as u32,
        0x200D | 0xFE0F | 0x2300..=0x23FF | 0x2600..=0x27BF | 0x2B00..=0x2BFF
        | 0x1F000..=0x1FAFF)
}

fn is_tag_char(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/')
    } else {
        c.is_alphanumeric() || is_emoji(c)
    }
}

/// True when `name` (without `#`) is a legal tag: made of tag characters and not only
/// digits, so `1984` is not a tag but `y1984` is.
pub(crate) fn is_valid_tag(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with('/')
        && name.chars().all(is_tag_char)
        && name.chars().any(|c| !c.is_ascii_digit() && c != '/')
}

/// Finds the tags in `source`, skipping bytes set in `mask`.
pub(crate) fn scan(map: &SourceMap<'_>, mask: &Mask) -> Vec<Tag> {
    let text = map.text();
    let mut tags = Vec::new();
    let mut prev: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let before = prev.replace(c);
        if c != '#' || mask.is_set(i) {
            continue;
        }
        // A tag cannot start in the middle of a word, a path, an entity or an escape.
        if before.is_some_and(|p| p.is_alphanumeric() || matches!(p, '_' | '/' | '#' | '&' | '\\'))
        {
            continue;
        }
        let body_start = i + 1;
        let mut end = body_start;
        for (j, ch) in text[body_start..].char_indices() {
            if !is_tag_char(ch) || mask.is_set(body_start + j) {
                break;
            }
            end = body_start + j + ch.len_utf8();
        }
        let name = text[body_start..end].trim_end_matches('/');
        if is_valid_tag(name) {
            let stop = body_start + name.len();
            tags.push(Tag {
                name: name.to_string(),
                span: map.span_of(i, stop),
            });
            // Resume after the tag so its own characters are not read as a new start.
            while chars.peek().is_some_and(|&(j, _)| j < stop) {
                chars.next();
            }
            prev = name.chars().last();
        }
    }
    tags
}
