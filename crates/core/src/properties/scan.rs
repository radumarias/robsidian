//! Finds each top-level property's lines in the frontmatter, so that an edit can replace
//! exactly them. A scan is checked against the YAML parser before any edit is made (the
//! keys must be the same, in the same order), so a frontmatter this scanner does not
//! understand is refused, never rewritten wrongly.

use std::ops::Range;

/// A line of the text: where it starts, where its content ends (before `\r\n` or `\n`), and
/// where the next line starts.
#[derive(Debug, Clone, Copy)]
pub(super) struct Line {
    pub start: usize,
    pub end: usize,
    pub next: usize,
}

pub(super) fn lines(text: &str, from: usize, to: usize) -> Vec<Line> {
    let mut out = Vec::new();
    let mut pos = from;
    while pos < to {
        let (end, next) = match text[pos..to].find('\n') {
            Some(n) => {
                let nl = pos + n;
                (
                    if nl > pos && text.as_bytes()[nl - 1] == b'\r' {
                        nl - 1
                    } else {
                        nl
                    },
                    nl + 1,
                )
            }
            None => (to, to),
        };
        out.push(Line {
            start: pos,
            end,
            next,
        });
        pos = next;
    }
    out
}

/// One top-level property.
#[derive(Debug, Clone)]
pub(super) struct Slot {
    /// The key, unquoted.
    pub key: String,
    /// The key as written, quotes included.
    pub key_span: Range<usize>,
    /// The key's line and the lines of its value, without the comments and blank lines
    /// that trail them. Ends after the last line break.
    pub region: Range<usize>,
    /// The text after the key's colon on its line.
    pub rest: Range<usize>,
    /// The value lines after the key's line, as lines.
    pub tail: Vec<Line>,
}

/// The key of a line, when the line starts a top-level property: its text, the span of the
/// token in the line, and where the text after the colon starts.
fn key_line(line: &str) -> Option<(String, Range<usize>, usize)> {
    let first = line.chars().next()?;
    if first.is_whitespace() || "#[{&*!|>%@`".contains(first) {
        return None;
    }
    let after_first = line[first.len_utf8()..].chars().next();
    if (first == '-' || first == '?') && after_first.is_none_or(char::is_whitespace) {
        return None;
    }
    let bytes = line.as_bytes();
    let (key, end) = if first == '"' {
        let mut i = 1;
        loop {
            match bytes.get(i)? {
                b'\\' => i += 2,
                b'"' => break,
                _ => i += 1,
            }
        }
        let token = &line[..=i];
        (serde_yaml_ng::from_str::<String>(token).ok()?, i + 1)
    } else if first == '\'' {
        let mut i = 1;
        loop {
            match bytes.get(i)? {
                b'\'' if bytes.get(i + 1) == Some(&b'\'') => i += 2,
                b'\'' => break,
                _ => i += 1,
            }
        }
        (line[1..i].replace("''", "'"), i + 1)
    } else {
        let mut at = None;
        for (i, b) in bytes.iter().enumerate() {
            if *b == b':' && bytes.get(i + 1).is_none_or(|n| *n == b' ' || *n == b'\t') {
                at = Some(i);
                break;
            }
        }
        let colon = at?;
        let key = line[..colon].trim_end();
        if key.is_empty() {
            return None;
        }
        return Some((key.to_owned(), 0..key.len(), colon + 1));
    };
    let rest = &line[end..];
    let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    let colon = end + spaces;
    if bytes.get(colon) != Some(&b':')
        || bytes
            .get(colon + 1)
            .is_some_and(|b| *b != b' ' && *b != b'\t')
    {
        return None;
    }
    Some((key, 0..end, colon + 1))
}

fn is_blank(s: &str) -> bool {
    s.trim().is_empty()
}

fn is_comment(s: &str) -> bool {
    s.trim_start().starts_with('#')
}

/// Splits what follows a key's colon into the value and its trailing comment (with the
/// white space before the `#`). A `#` starts a comment at the start or after white space,
/// outside quotes.
pub(super) fn split_comment(rest: &str) -> (&str, &str) {
    let mut quote: Option<char> = None;
    let mut prev: Option<char> = None;
    let mut chars = rest.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if let Some(q) = quote {
            if c == '\\' && q == '"' {
                chars.next();
            } else if c == q {
                if q == '\'' && chars.peek().is_some_and(|(_, n)| *n == '\'') {
                    chars.next();
                } else {
                    quote = None;
                }
            }
        } else {
            let opens = prev.is_none_or(|p| p.is_whitespace() || "[,{".contains(p));
            if (c == '"' || c == '\'') && opens {
                quote = Some(c);
            } else if c == '#' && prev.is_none_or(char::is_whitespace) {
                let value = rest[..i].trim_end();
                return (value.trim_start(), &rest[value.len()..]);
            }
        }
        prev = Some(c);
    }
    (rest.trim(), "")
}

/// The top-level properties between `from` and `to`.
pub(super) fn scan(text: &str, from: usize, to: usize) -> Vec<Slot> {
    let all = lines(text, from, to);
    let starts: Vec<(usize, String, Range<usize>, usize)> = all
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            key_line(&text[l.start..l.end]).map(|(k, span, colon)| (i, k, span, colon))
        })
        .collect();
    let mut out = Vec::new();
    for (n, (i, key, span, colon)) in starts.iter().enumerate() {
        let limit = starts.get(n + 1).map_or(all.len(), |s| s.0);
        let head = all[*i];
        let rest = head.start + colon..head.end;
        let block_scalar = {
            let (value, _) = split_comment(&text[rest.clone()]);
            value.starts_with(['|', '>'])
        };
        let mut stop = limit;
        while stop > i + 1 {
            let l = all[stop - 1];
            let s = &text[l.start..l.end];
            if is_blank(s)
                || (if block_scalar {
                    s.starts_with('#')
                } else {
                    is_comment(s)
                })
            {
                stop -= 1;
            } else {
                break;
            }
        }
        out.push(Slot {
            key: key.clone(),
            key_span: head.start + span.start..head.start + span.end,
            region: head.start..all[stop - 1].next,
            rest,
            tail: all[i + 1..stop].to_vec(),
        });
    }
    out
}
