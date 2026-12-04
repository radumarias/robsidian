//! The properties of a note: reading them with their types, and editing them as minimal
//! text edits of the frontmatter (row P5-05; `docs/design/properties.md`).
//!
//! [`edit`] turns one [`PropertyOp`] into [`TextEdit`]s against the note's text. They touch
//! only the lines of the property concerned (or add lines before the closing `---`, or a
//! whole block at the top of a note that has none), so key order, comments, blank lines,
//! quoting and line endings of every other line stay as they are and the note opens in
//! Obsidian as it was, apart from the edited property. The edits are made on the note's
//! Yjs document like any local edit (`vault::properties`).
//!
//! Before an edit is returned it is applied to the text and the result is read again: it
//! must be valid YAML whose properties are exactly the old ones with the operation made.
//! A frontmatter the scanner does not understand is refused instead of being rewritten.
//!
//! A property's type is not in the note. Obsidian keeps it in `.obsidian/types.json`, a
//! hidden file this core does not read; the type is inferred from the value (see
//! [`kind_of`]).

mod emit;
mod scan;
#[cfg(test)]
mod tests;

use indexmap::IndexMap;

use crate::api::{NoteProperties, PropertyEntry, PropertyKind, PropertyOp};
use crate::links::TextEdit;
use crate::markdown::{PropertyValue, find_frontmatter, parse_yaml};

use emit::Style;
use scan::Slot;

/// Why an edit was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PropertyError(pub String);

fn refuse<T>(message: impl Into<String>) -> Result<T, PropertyError> {
    Err(PropertyError(message.into()))
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if !(digits(0..4) && digits(5..7) && digits(8..10)) {
        return false;
    }
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn is_datetime(s: &str) -> bool {
    let Some((date, time)) = s.split_once('T') else {
        return false;
    };
    if !is_date(date) {
        return false;
    }
    let mut parts = time.splitn(3, ':');
    let two =
        |p: Option<&str>| p.is_some_and(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit()));
    let (h, m) = (parts.next(), parts.next());
    if !(two(h) && two(m)) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(sec) => {
            let (whole, frac) = sec
                .split_once('.')
                .map_or((sec, None), |(w, f)| (w, Some(f)));
            two(Some(whole))
                && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
        }
    }
}

/// The type a value has: a boolean is a checkbox, a number a number, a list a list, a string
/// that is `YYYY-MM-DD` a date and one that is `YYYY-MM-DDTHH:MM` (with optional seconds) a
/// date and time, other strings and empty values text.
#[must_use]
pub fn kind_of(value: &PropertyValue) -> PropertyKind {
    match value {
        PropertyValue::Bool(_) => PropertyKind::Checkbox,
        PropertyValue::Integer(_) | PropertyValue::Float(_) => PropertyKind::Number,
        PropertyValue::String(s) if is_date(s) => PropertyKind::Date,
        PropertyValue::String(s) if is_datetime(s) => PropertyKind::Datetime,
        PropertyValue::Null | PropertyValue::String(_) => PropertyKind::Text,
        PropertyValue::List(items) if items.iter().all(is_scalar) => PropertyKind::List,
        PropertyValue::List(_) | PropertyValue::Map(_) => PropertyKind::Object,
    }
}

fn is_scalar(v: &PropertyValue) -> bool {
    !matches!(v, PropertyValue::List(_) | PropertyValue::Map(_))
}

fn bom_len(text: &str) -> usize {
    if text.starts_with('\u{feff}') { 3 } else { 0 }
}

/// The properties of a note's text, with their types.
#[must_use]
pub fn read(text: &str) -> NoteProperties {
    let bom = bom_len(text);
    let Some(block) = find_frontmatter(text, bom) else {
        return NoteProperties {
            has_frontmatter: false,
            error: None,
            properties: Vec::new(),
        };
    };
    match parse_yaml(&text[block.yaml.0..block.yaml.1]) {
        Ok(props) => NoteProperties {
            has_frontmatter: true,
            error: None,
            properties: props
                .into_iter()
                .map(|(name, value)| PropertyEntry {
                    kind: kind_of(&value),
                    name,
                    value,
                })
                .collect(),
        },
        Err(error) => NoteProperties {
            has_frontmatter: true,
            error: Some(error),
            properties: Vec::new(),
        },
    }
}

// Converting a value to another type.

fn text_of(v: &PropertyValue) -> Option<String> {
    Some(match v {
        PropertyValue::Null => String::new(),
        PropertyValue::Bool(b) => b.to_string(),
        PropertyValue::Integer(n) => n.to_string(),
        PropertyValue::Float(n) => format!("{n:?}"),
        PropertyValue::String(s) => s.clone(),
        PropertyValue::List(_) | PropertyValue::Map(_) => return None,
    })
}

/// `value` as a property of type `kind`, or `None` when it has no such form.
fn convert(value: &PropertyValue, kind: PropertyKind) -> Option<PropertyValue> {
    use PropertyValue as V;
    match kind {
        PropertyKind::Object => None,
        PropertyKind::Text => match value {
            V::Null => Some(V::Null),
            V::List(items) => {
                let parts: Option<Vec<String>> = items.iter().map(text_of).collect();
                Some(V::String(parts?.join(", ")))
            }
            V::Map(_) => None,
            other => text_of(other).map(V::String),
        },
        PropertyKind::List => match value {
            V::Null => Some(V::List(Vec::new())),
            V::List(_) => Some(value.clone()),
            V::Map(_) => None,
            V::String(s) if s.trim().is_empty() => Some(V::List(Vec::new())),
            other => Some(V::List(vec![other.clone()])),
        },
        PropertyKind::Number => match value {
            V::Null | V::Integer(_) | V::Float(_) => Some(value.clone()),
            V::Bool(b) => Some(V::Integer(i64::from(*b))),
            V::String(s) => {
                let s = s.trim();
                if s.is_empty() {
                    Some(V::Null)
                } else if let Ok(n) = s.parse::<i64>() {
                    Some(V::Integer(n))
                } else {
                    s.parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .map(V::Float)
                }
            }
            V::List(_) | V::Map(_) => None,
        },
        PropertyKind::Checkbox => match value {
            V::Bool(_) => Some(value.clone()),
            V::Null => Some(V::Bool(false)),
            V::Integer(n) => Some(V::Bool(*n != 0)),
            V::Float(n) => Some(V::Bool(*n != 0.0)),
            V::String(s) => match s.trim().to_lowercase().as_str() {
                "true" | "yes" | "on" => Some(V::Bool(true)),
                "false" | "no" | "off" | "" => Some(V::Bool(false)),
                _ => None,
            },
            V::List(_) | V::Map(_) => None,
        },
        PropertyKind::Date => match value {
            V::Null => Some(V::Null),
            V::String(s) if is_date(s.trim()) => Some(V::String(s.trim().to_owned())),
            V::String(s) if is_datetime(s.trim()) => Some(V::String(s.trim()[..10].to_owned())),
            _ => None,
        },
        PropertyKind::Datetime => match value {
            V::Null => Some(V::Null),
            V::String(s) if is_datetime(s.trim()) => Some(V::String(s.trim().to_owned())),
            V::String(s) if is_date(s.trim()) => Some(V::String(format!("{}T00:00", s.trim()))),
            _ => None,
        },
    }
}

// Editing.

fn check_name(name: &str) -> Result<(), PropertyError> {
    if name.trim().is_empty() {
        return refuse("A property needs a name.");
    }
    if name != name.trim() || name.chars().any(char::is_control) {
        return refuse("A property name cannot start or end with a space or hold a line break.");
    }
    Ok(())
}

fn check_value(value: &PropertyValue) -> Result<(), PropertyError> {
    match value {
        PropertyValue::Map(_) => refuse("A nested mapping cannot be edited here."),
        PropertyValue::Float(n) if !n.is_finite() => refuse("A number must be finite."),
        PropertyValue::List(items) if !items.iter().all(is_scalar) => {
            refuse("A list holds text, numbers and checkboxes, not lists.")
        }
        PropertyValue::List(items) => items.iter().try_for_each(check_value),
        _ => Ok(()),
    }
}

/// What the properties must be after the op: the old ones with the op made.
fn expected(
    old: &IndexMap<String, PropertyValue>,
    op: &PropertyOp,
    new_value: Option<&PropertyValue>,
) -> IndexMap<String, PropertyValue> {
    let mut out = IndexMap::new();
    for (k, v) in old {
        match op {
            PropertyOp::Rename { from, to } if k == from => {
                out.insert(to.clone(), v.clone());
            }
            PropertyOp::Delete { name } if k == name => {}
            PropertyOp::Set { name, .. } | PropertyOp::SetType { name, .. } if k == name => {
                out.insert(k.clone(), new_value.cloned().unwrap_or_else(|| v.clone()));
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    if let (PropertyOp::Set { name, .. }, Some(v)) = (op, new_value)
        && !old.contains_key(name)
    {
        out.insert(name.clone(), v.clone());
    }
    out
}

fn style_of(text: &str, slot: &Slot) -> Style {
    let (value, _) = scan::split_comment(&text[slot.rest.clone()]);
    let mut style = Style {
        flow: value.starts_with('['),
        ..Style::default()
    };
    if let Some(first) = slot.tail.first() {
        let line = &text[first.start..first.end];
        if line.trim_start().starts_with('-') {
            line[..line.len() - line.trim_start().len()].clone_into(&mut style.indent);
        }
    }
    style
}

/// A note's frontmatter as an edit sees it.
struct Doc<'a> {
    text: &'a str,
    bom: usize,
    /// The block, when the note has one.
    block: Option<crate::markdown::FrontmatterBlock>,
    old: IndexMap<String, PropertyValue>,
    slots: Vec<Slot>,
    eol: &'static str,
}

impl<'a> Doc<'a> {
    fn load(text: &'a str) -> Result<Self, PropertyError> {
        let bom = bom_len(text);
        let block = find_frontmatter(text, bom);
        let (old, slots) = match &block {
            Some(b) => {
                let old = parse_yaml(&text[b.yaml.0..b.yaml.1]).map_err(|e| {
                    PropertyError(format!("The properties are not valid YAML: {e}"))
                })?;
                let slots = scan::scan(text, b.yaml.0, b.yaml.1);
                let same = slots.len() == old.len()
                    && slots.iter().zip(old.keys()).all(|(s, k)| s.key == *k);
                if !same {
                    return refuse(
                        "The properties are written in a way that cannot be edited safely here. Edit them in the note.",
                    );
                }
                (old, slots)
            }
            None => (IndexMap::new(), Vec::new()),
        };
        let crlf = match text[bom..].find('\n') {
            Some(n) if block.is_some() => text[bom..bom + n].ends_with('\r'),
            Some(_) => text.contains("\r\n"),
            None => false,
        };
        Ok(Self {
            text,
            bom,
            block,
            old,
            slots,
            eol: if crlf { "\r\n" } else { "\n" },
        })
    }

    fn slot_of(&self, name: &str) -> Option<&Slot> {
        self.slots.iter().find(|s| s.key == name)
    }

    fn missing<T>(name: &str) -> Result<T, PropertyError> {
        refuse(format!("There is no property named {name}."))
    }

    /// The edit that gives the property `name` the value `value`: its lines replaced, or new
    /// lines before the closing fence, or a new block at the top.
    fn write(&self, name: &str, value: &PropertyValue) -> Result<TextEdit, PropertyError> {
        let cannot = || PropertyError("That value cannot be written.".to_owned());
        if let Some(slot) = self.slot_of(name) {
            let (_, comment) = scan::split_comment(&self.text[slot.rest.clone()]);
            let style = style_of(self.text, slot);
            let key = &self.text[slot.key_span.clone()];
            let lines = emit::property(key, value, &style, self.eol, comment).ok_or_else(cannot)?;
            return Ok(TextEdit {
                start: slot.region.start,
                end: slot.region.end,
                text: lines,
            });
        }
        let lines = emit::property(&emit::key(name), value, &Style::default(), self.eol, "")
            .ok_or_else(cannot)?;
        Ok(match &self.block {
            Some(b) => TextEdit {
                start: b.yaml.1,
                end: b.yaml.1,
                text: lines,
            },
            None => TextEdit {
                start: self.bom,
                end: self.bom,
                text: format!("---{eol}{lines}---{eol}", eol = self.eol),
            },
        })
    }

    /// The edits of `op` and the value it gives, if it gives one.
    fn plan(
        &self,
        op: &PropertyOp,
    ) -> Result<(Vec<TextEdit>, Option<PropertyValue>), PropertyError> {
        let whole = |name: &str, text: String| -> Result<Vec<TextEdit>, PropertyError> {
            let Some(slot) = self.slot_of(name) else {
                return Self::missing(name);
            };
            Ok(vec![TextEdit {
                start: slot.region.start,
                end: slot.region.end,
                text,
            }])
        };
        let (name, value) = match op {
            PropertyOp::Set { name, value } => {
                check_name(name)?;
                check_value(value)?;
                (name, value.clone())
            }
            PropertyOp::SetType { name, kind } => {
                let Some(current) = self.old.get(name) else {
                    return Self::missing(name);
                };
                let Some(converted) = convert(current, *kind) else {
                    return refuse(format!("The value of {name} cannot become that type."));
                };
                (name, converted)
            }
            PropertyOp::Rename { from, to } => {
                check_name(to)?;
                let Some(slot) = self.slot_of(from) else {
                    return Self::missing(from);
                };
                if from == to {
                    return Ok((Vec::new(), None));
                }
                if self.old.contains_key(to) {
                    return refuse(format!("A property named {to} exists."));
                }
                let span = &slot.key_span;
                let edit = TextEdit {
                    start: span.start,
                    end: span.end,
                    text: emit::key(to),
                };
                return Ok((vec![edit], None));
            }
            PropertyOp::Delete { name } => return Ok((whole(name, String::new())?, None)),
        };
        if self.old.get(name) == Some(&value) {
            return Ok((Vec::new(), None));
        }
        Ok((vec![self.write(name, &value)?], Some(value)))
    }
}

/// The text edits that make `op` on the note's text.
///
/// # Errors
///
/// [`PropertyError`] when the frontmatter is not valid YAML, is more unusual than the
/// scanner reads (the keys it finds differ from the parser's), or the operation does not
/// fit: an unknown or taken name, a value with no form in the type, a nested value.
pub fn edit(text: &str, op: &PropertyOp) -> Result<Vec<TextEdit>, PropertyError> {
    let doc = Doc::load(text)?;
    let (edits, value) = doc.plan(op)?;
    if edits.is_empty() {
        return Ok(edits);
    }
    // The result must read back as the old properties with the op made, and as nothing else.
    let after = crate::kanban::apply_edits(text, &edits);
    let want = expected(&doc.old, op, value.as_ref());
    let read_back = find_frontmatter(&after, bom_len(&after))
        .and_then(|b| parse_yaml(&after[b.yaml.0..b.yaml.1]).ok());
    let ok = read_back.is_some_and(|got| {
        got.len() == want.len()
            && got
                .iter()
                .zip(want.iter())
                .all(|((gk, gv), (wk, wv))| gk == wk && gv == wv)
    });
    if !ok {
        return refuse(
            "The edit could not be made without changing other properties. Edit it in the note.",
        );
    }
    Ok(edits)
}
