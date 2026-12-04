//! Writes keys and values as YAML, the way Obsidian writes them.

use std::fmt::Write as _;

use serde_yaml_ng::Value;

use crate::markdown::PropertyValue;

/// Words YAML 1.1 reads as booleans: quoted so that older readers keep the string.
const YAML11: &[&str] = &["y", "yes", "n", "no", "on", "off"];

/// `s` as a plain scalar when that reads back as the same string, else in double quotes.
/// `flow` is for an item of `[a, b]`, where `,[]{}` end a scalar.
pub(super) fn scalar(s: &str, flow: bool) -> String {
    text(s, flow, true)
}

fn text(s: &str, flow: bool, yaml11: bool) -> String {
    if plain_ok(s, flow, yaml11) {
        s.to_owned()
    } else {
        quoted(s)
    }
}

fn plain_ok(s: &str, flow: bool, yaml11: bool) -> bool {
    let Some(first) = s.chars().next() else {
        return false;
    };
    if s != s.trim()
        || "-?:,[]{}#&*!|>'\"%@`".contains(first)
        || s.contains(": ")
        || s.contains(" #")
        || s.ends_with(':')
        || s.chars().any(|c| c.is_control() || c == '\u{feff}')
        || (flow && s.contains([',', '[', ']', '{', '}']))
        || (yaml11 && YAML11.contains(&s.to_lowercase().as_str()))
    {
        return false;
    }
    let same = |doc: String, nested: bool| match serde_yaml_ng::from_str::<Value>(&doc) {
        Ok(Value::String(r)) => r == s,
        Ok(Value::Sequence(v)) => nested && matches!(v.as_slice(), [Value::String(r)] if r == s),
        _ => false,
    };
    same(s.to_owned(), false) && (!flow || same(format!("[{s}]"), true))
}

fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}') => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A key as it is written.
pub(super) fn key(name: &str) -> String {
    text(name, false, false)
}

fn item(v: &PropertyValue, flow: bool) -> Option<String> {
    Some(match v {
        PropertyValue::Null => "null".to_owned(),
        PropertyValue::Bool(b) => b.to_string(),
        PropertyValue::Integer(n) => n.to_string(),
        PropertyValue::Float(n) if n.is_finite() => format!("{n:?}"),
        PropertyValue::String(s) => scalar(s, flow),
        _ => return None,
    })
}

/// How an existing list was written, so an edit keeps it.
#[derive(Clone, Debug)]
pub(super) struct Style {
    pub flow: bool,
    /// The white space before each `-` of a block list.
    pub indent: String,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            flow: false,
            indent: "  ".to_owned(),
        }
    }
}

/// The lines of a property: `name: value`, then the items of a block list. `comment` is
/// the key line's trailing comment with the white space before it.
pub(super) fn property(
    k: &str,
    value: &PropertyValue,
    style: &Style,
    eol: &str,
    comment: &str,
) -> Option<String> {
    Some(match value {
        PropertyValue::Null => format!("{k}:{comment}{eol}"),
        PropertyValue::List(items) if items.is_empty() => format!("{k}: []{comment}{eol}"),
        PropertyValue::List(items) if style.flow => {
            let parts: Option<Vec<String>> = items.iter().map(|v| item(v, true)).collect();
            format!("{k}: [{}]{comment}{eol}", parts?.join(", "))
        }
        PropertyValue::List(items) => {
            let mut out = format!("{k}:{comment}{eol}");
            for v in items {
                let _ = write!(out, "{}- {}{eol}", style.indent, item(v, false)?);
            }
            out
        }
        PropertyValue::Map(_) => return None,
        scalar => format!("{k}: {}{comment}{eol}", item(scalar, false)?),
    })
}
