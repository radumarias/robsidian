//! The properties of a note over the worker protocol (row P5-05; the design is
//! `docs/design/properties.md`).

use serde::{Deserialize, Serialize};

use crate::markdown::PropertyValue;

/// The type of a property, as Obsidian's property editor has them. The core infers it from
/// the value (a property's type is not stored in the note).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum PropertyKind {
    /// Text; also an empty value.
    Text,
    /// A list of values.
    List,
    /// A number.
    Number,
    /// `true` or `false`.
    Checkbox,
    /// `2026-12-01`.
    Date,
    /// `2026-12-01T09:30` or with seconds.
    Datetime,
    /// A nested mapping, or a list of lists: shown, renamed and deleted, never edited.
    Object,
}

/// One property of a note, in the order of the frontmatter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PropertyEntry {
    /// The key as written.
    pub name: String,
    /// The type of the value.
    pub kind: PropertyKind,
    /// The value.
    pub value: PropertyValue,
}

/// The properties of a note: the answer to `properties` and `propertyEdit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct NoteProperties {
    /// Whether the note starts with a `---` block.
    pub has_frontmatter: bool,
    /// Why the block is not valid YAML, when it is not. Such a note's properties cannot be
    /// edited.
    pub error: Option<String>,
    /// The properties, in file order. Empty when `error` is set.
    pub properties: Vec<PropertyEntry>,
}

/// One edit of a note's properties. Only the frontmatter's lines that the edit needs are
/// rewritten: key order, comments and every other line stay as they are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum PropertyOp {
    /// Sets a property's value, adding the property at the end when it is not there. The
    /// value is a scalar or a list of scalars.
    Set {
        /// The key.
        name: String,
        /// The new value.
        value: PropertyValue,
    },
    /// Renames a property, keeping its place and value.
    Rename {
        /// The key now.
        from: String,
        /// The key after; it must not be in use.
        to: String,
    },
    /// Removes a property.
    Delete {
        /// The key.
        name: String,
    },
    /// Changes a property's type, converting its value (`"4"` to `4`, a list to its items
    /// joined by commas).
    SetType {
        /// The key.
        name: String,
        /// The type it gets.
        kind: PropertyKind,
    },
}
