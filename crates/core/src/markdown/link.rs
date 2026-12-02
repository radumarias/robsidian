//! Parsing of link targets, for wikilinks and for Markdown links.

use super::model::LinkTarget;

/// Splits `path#heading` or `path#^block` into its parts. Returns `None` when nothing is left.
fn split_target(path: &str, fragment: Option<&str>) -> Option<LinkTarget> {
    let path = path.trim().to_string();
    let (heading, block) = match fragment.map(str::trim) {
        Some(f) if f.starts_with('^') => (None, Some(f[1..].trim().to_string())),
        Some(f) => (Some(f.to_string()), None),
        None => (None, None),
    };
    let heading = heading.filter(|h| !h.is_empty());
    let block = block.filter(|b| !b.is_empty());
    if path.is_empty() && heading.is_none() && block.is_none() {
        return None;
    }
    Some(LinkTarget {
        path,
        heading,
        block,
    })
}

/// Parses the text between `[[` and `]]`: `target`, `target|alias`, `target#heading`,
/// `target#^block`. A pipe escaped for a table cell (`\|`) counts as a pipe.
pub(crate) fn parse_wikilink(inner: &str) -> Option<(LinkTarget, Option<String>)> {
    let (target, alias) = match inner.find('|') {
        Some(i) => {
            let target = inner[..i].strip_suffix('\\').unwrap_or(&inner[..i]);
            let alias = inner[i + 1..].trim();
            (target, (!alias.is_empty()).then(|| alias.to_string()))
        }
        None => (inner, None),
    };
    let (path, fragment) = match target.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (target, None),
    };
    split_target(path, fragment).map(|t| (t, alias))
}

/// True for destinations that leave the vault: `https://`, `mailto:`, `//host`, and so on.
pub(crate) fn is_external(url: &str) -> bool {
    let url = url.trim();
    if url.starts_with("//") {
        return true;
    }
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    // A single letter before the colon is a Windows drive, not a scheme.
    scheme.len() > 1
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Decodes `%20` and friends. Leaves the input alone when the result is not valid UTF-8.
pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parses the destination of a Markdown link. `None` for external links and empty ones.
pub(crate) fn parse_destination(url: &str) -> Option<LinkTarget> {
    if is_external(url) {
        return None;
    }
    let (path, fragment) = match url.trim().split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (url.trim(), None),
    };
    split_target(
        &percent_decode(path),
        fragment.map(percent_decode).as_deref(),
    )
}
