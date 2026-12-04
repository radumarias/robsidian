//! The YAML properties block at the start of a note.

use super::link::parse_wikilink;
use super::model::{Frontmatter, PropertyLink, PropertyValue};
use super::source::SourceMap;
use super::tags::is_valid_tag;
use indexmap::IndexMap;
use serde_yaml_ng::Value;

/// Where the block sits in the source.
pub(crate) struct Block {
    /// Start of the opening fence.
    pub start: usize,
    /// End of the closing fence, before its line break.
    pub end: usize,
    /// The YAML between the fences.
    pub yaml: (usize, usize),
}

/// Finds a block that opens on the first line with `---` and closes on a line holding `---`
/// or `...`. `after_bom` is where the first line starts.
pub(crate) fn find(text: &str, after_bom: usize) -> Option<Block> {
    let rest = &text[after_bom..];
    let first_end = rest.find('\n')?;
    if rest[..first_end].trim_end() != "---" {
        return None;
    }
    let yaml_start = after_bom + first_end + 1;
    let mut pos = yaml_start;
    while pos <= text.len() {
        let line_end = text[pos..].find('\n').map_or(text.len(), |n| pos + n);
        let line = text[pos..line_end].trim_end();
        if line == "---" || line == "..." {
            let end = pos + line.len();
            return Some(Block {
                start: after_bom,
                end,
                yaml: (yaml_start, pos),
            });
        }
        if line_end >= text.len() {
            break;
        }
        pos = line_end + 1;
    }
    None
}

fn convert(value: Value) -> PropertyValue {
    match value {
        Value::Null => PropertyValue::Null,
        Value::Bool(b) => PropertyValue::Bool(b),
        Value::Number(n) => n.as_i64().map_or_else(
            || PropertyValue::Float(n.as_f64().unwrap_or(f64::NAN)),
            PropertyValue::Integer,
        ),
        Value::String(s) => PropertyValue::String(s),
        Value::Sequence(items) => PropertyValue::List(items.into_iter().map(convert).collect()),
        Value::Mapping(map) => PropertyValue::Map(convert_map(map)),
        Value::Tagged(tagged) => convert(tagged.value),
    }
}

fn key_text(key: Value) -> String {
    match key {
        Value::String(s) => s,
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => "null".to_string(),
        other => serde_yaml_ng::to_string(&other)
            .unwrap_or_default()
            .trim()
            .to_string(),
    }
}

fn convert_map(map: serde_yaml_ng::Mapping) -> IndexMap<String, PropertyValue> {
    map.into_iter()
        .map(|(k, v)| (key_text(k), convert(v)))
        .collect()
}

/// Reads the YAML between the fences: the properties in source order, or why it is not a
/// mapping of properties.
pub(crate) fn parse_yaml(yaml: &str) -> Result<IndexMap<String, PropertyValue>, String> {
    match serde_yaml_ng::from_str::<Value>(yaml) {
        Ok(Value::Mapping(m)) => Ok(convert_map(m)),
        Ok(Value::Null) => Ok(IndexMap::new()),
        Ok(_) => Err("frontmatter is not a mapping of properties".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// Reads the YAML of a block.
pub(crate) fn parse(map: &SourceMap<'_>, block: &Block) -> Frontmatter {
    let yaml = &map.text()[block.yaml.0..block.yaml.1];
    let span = map.span_of(block.start, block.end);
    let (properties, error) = match serde_yaml_ng::from_str::<Value>(yaml) {
        Ok(Value::Mapping(m)) => (convert_map(m), None),
        Ok(Value::Null) => (IndexMap::new(), None),
        Ok(_) => (
            IndexMap::new(),
            Some("frontmatter is not a mapping of properties".to_string()),
        ),
        Err(e) => (IndexMap::new(), Some(e.to_string())),
    };
    Frontmatter {
        span,
        properties,
        error,
    }
}

fn scalar_text(value: &PropertyValue) -> Option<String> {
    match value {
        PropertyValue::String(s) => Some(s.clone()),
        PropertyValue::Integer(n) => Some(n.to_string()),
        PropertyValue::Float(n) => Some(n.to_string()),
        PropertyValue::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A list property, or a string split on commas (and on spaces too when `split_spaces`).
fn string_list(value: &PropertyValue, split_spaces: bool) -> Vec<String> {
    let parts: Vec<String> = match value {
        PropertyValue::List(items) => items.iter().filter_map(scalar_text).collect(),
        PropertyValue::String(s) => s
            .split(|c: char| c == ',' || (split_spaces && c.is_whitespace()))
            .map(str::to_string)
            .collect(),
        other => scalar_text(other).into_iter().collect(),
    };
    parts
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

fn first_of<'a>(
    props: &'a IndexMap<String, PropertyValue>,
    keys: &[&str],
) -> Option<&'a PropertyValue> {
    keys.iter().find_map(|k| props.get(*k))
}

/// The `title` property.
pub(crate) fn title(props: &IndexMap<String, PropertyValue>) -> Option<String> {
    match props.get("title") {
        Some(PropertyValue::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

/// The `aliases` property, or the legacy `alias`.
pub(crate) fn aliases(props: &IndexMap<String, PropertyValue>) -> Vec<String> {
    first_of(props, &["aliases", "alias"]).map_or_else(Vec::new, |v| string_list(v, false))
}

/// The `tags` property, or the legacy `tag`: no `#`, only legal names, no duplicates.
pub(crate) fn tags(props: &IndexMap<String, PropertyValue>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    first_of(props, &["tags", "tag"])
        .map_or_else(Vec::new, |v| string_list(v, true))
        .into_iter()
        .map(|t| t.trim_start_matches('#').to_string())
        .filter(|t| is_valid_tag(t) && seen.insert(t.clone()))
        .collect()
}

fn scan_str(key: &str, s: &str, out: &mut Vec<PropertyLink>) {
    let mut rest = s;
    while let Some(open) = rest.find("[[") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("]]") else { break };
        let inner = &after[..close];
        if !inner.contains(['[', ']', '\n'])
            && let Some((target, alias)) = parse_wikilink(inner)
        {
            out.push(PropertyLink {
                key: key.to_string(),
                target,
                alias,
            });
            rest = &after[close + 2..];
        } else {
            rest = &rest[open + 1..];
        }
    }
}

fn scan_value(key: &str, value: &PropertyValue, out: &mut Vec<PropertyLink>) {
    match value {
        PropertyValue::String(s) => scan_str(key, s, out),
        PropertyValue::List(items) => items.iter().for_each(|v| scan_value(key, v, out)),
        PropertyValue::Map(map) => map.values().for_each(|v| scan_value(key, v, out)),
        _ => {}
    }
}

/// Wikilinks inside string values, which Obsidian indexes as links of the note.
pub(crate) fn links(props: &IndexMap<String, PropertyValue>) -> Vec<PropertyLink> {
    let mut out = Vec::new();
    for (key, value) in props {
        scan_value(key, value, &mut out);
    }
    out
}
