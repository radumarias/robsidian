//! The tools that propose a change: `vault_tag`, `vault_link`, `vault_create_note` and
//! `vault_move_note`. None changes a note, a file or a folder. A tag and a link build exact
//! replacements from the note's text and go through `propose_edit` underneath, so what the
//! user reviews is an edit diff like any other. A new note and a move are proposals of
//! their own kinds in the same store; the user accepts or rejects them in the same panel
//! (docs/design/agent-tools.md, "Create and move").
//!
//! Each call carries rig-durable's idempotency key, stored with the hash of the tool's own
//! arguments: a second call with the key returns the first proposal before it looks at the
//! note again, so a replay answers the same although the note, or the proposal, has changed
//! since ([`ReplayClass::Keyed`]).

use serde::Deserialize;

use super::anchor::{Ranged, exact_edits};
use super::scope::{
    EditRequest, MAX_NEW_BYTES, MAX_SUMMARY_CHARS, ToolCallKey, ToolError, ToolOutput, ToolScope,
};
use super::tools::{ArgsHash, MAX_PATH_CHARS, ReplayClass, check_chars, describe};
use crate::api::{FileKind, PropertyOp};
use crate::markdown::{PropertyValue, parse_note};
use crate::properties;

fn check_summary(summary: Option<&String>) -> Result<(), ToolError> {
    if let Some(s) = summary {
        check_chars("summary", s, MAX_SUMMARY_CHARS)?;
    }
    Ok(())
}

/// The proposal a key made before, as the model sees it, when the key is known.
async fn replayed(
    scope: &ToolScope,
    key: &ToolCallKey,
    hash: [u8; 32],
) -> Result<Option<ToolOutput>, ToolError> {
    Ok(scope.replayed(key, hash).await?.as_ref().map(describe))
}

// ---- vault_tag ----

/// A tag is at most this many characters.
pub const MAX_TAG_CHARS: usize = 100;
/// At most this many tags to add, and as many to remove, in one call.
pub const MAX_TAGS: usize = 16;

/// A tag as the notes write it, without `#`: letters, digits, `_`, `-` and `/` for nested
/// tags, and not only digits.
fn clean_tag(raw: &str) -> Result<String, ToolError> {
    let tag = raw.trim().trim_start_matches('#');
    let bad = tag.is_empty()
        || tag.chars().count() > MAX_TAG_CHARS
        || tag.starts_with('/')
        || tag.ends_with('/')
        || tag.contains("//")
        || !tag
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/'))
        || tag.chars().all(|c| c.is_ascii_digit() || c == '/');
    if bad {
        return Err(ToolError::plain(&format!(
            "\"{}\" is not a tag: use letters, digits, _, - and / (for nested tags), not only \
             digits, at most {MAX_TAG_CHARS} characters",
            raw.chars().take(40).collect::<String>()
        )));
    }
    Ok(tag.to_owned())
}

/// The arguments of [`VaultTag`], as [`VaultTag::SCHEMA`] describes them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultTagArgs {
    /// The note's path. `.md` may be left out.
    pub path: String,
    /// Tags to add, with or without `#`.
    #[serde(default)]
    pub add: Vec<String>,
    /// Tags to remove, with or without `#`.
    #[serde(default)]
    pub remove: Vec<String>,
    /// A short reason, shown to the user.
    #[serde(default)]
    pub summary: Option<String>,
}

impl VaultTagArgs {
    /// Checks the bounds the schema states, and returns the tags cleaned: no `#`.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<(Vec<String>, Vec<String>), ToolError> {
        check_chars("path", &self.path, MAX_PATH_CHARS)?;
        check_summary(self.summary.as_ref())?;
        if self.add.len() > MAX_TAGS || self.remove.len() > MAX_TAGS {
            return Err(ToolError::plain(&format!(
                "at most {MAX_TAGS} tags to add and {MAX_TAGS} to remove in one call"
            )));
        }
        if self.add.is_empty() && self.remove.is_empty() {
            return Err(ToolError::plain(
                "give at least one tag to add or to remove",
            ));
        }
        let add = self
            .add
            .iter()
            .map(|t| clean_tag(t))
            .collect::<Result<Vec<_>, _>>()?;
        let remove = self
            .remove
            .iter()
            .map(|t| clean_tag(t))
            .collect::<Result<Vec<_>, _>>()?;
        let lc = |t: &String| t.to_lowercase();
        if add.iter().any(|a| remove.iter().any(|r| lc(a) == lc(r))) {
            return Err(ToolError::plain("a tag is in both add and remove"));
        }
        Ok((add, remove))
    }
}

/// The edits that add and remove tags in a note's text: the `tags` property for the tags
/// added and for the ones removed from it, and the `#tag` in the text for the ones removed
/// from there. A tag the note has anywhere is not added again.
fn tag_edits(text: &str, add: &[String], remove: &[String]) -> Result<Vec<Ranged>, ToolError> {
    let meta = parse_note(text);
    if meta.frontmatter.as_ref().is_some_and(|f| f.error.is_some()) {
        return Err(ToolError::plain(
            "the note's properties block is not valid YAML, so its tags cannot be changed; \
             the user has to fix the block first",
        ));
    }
    let lc = |t: &str| t.to_lowercase();
    // The `tags` property as a list of tag names.
    let props = properties::read(text);
    let entry = props.properties.iter().find(|p| p.name == "tags");
    let current: Vec<String> = match entry.map(|e| &e.value) {
        None | Some(PropertyValue::Null) => Vec::new(),
        Some(PropertyValue::List(items)) => items
            .iter()
            .map(|v| match v {
                PropertyValue::String(s) => Ok(s.trim_start_matches('#').to_owned()),
                _ => Err(ToolError::plain(
                    "the note's tags property holds something that is not text; the user has to \
                     fix it first",
                )),
            })
            .collect::<Result<_, _>>()?,
        Some(PropertyValue::String(_)) => meta.frontmatter_tags.clone(),
        Some(_) => {
            return Err(ToolError::plain(
                "the note's tags property is not a list of tags; the user has to fix it first",
            ));
        }
    };
    let removes: Vec<String> = remove.iter().map(|t| lc(t)).collect();
    let mut desired: Vec<String> = current
        .iter()
        .filter(|t| !removes.contains(&lc(t)))
        .cloned()
        .collect();
    let present: Vec<String> = meta.all_tags().iter().map(|t| lc(t)).collect();
    for t in add {
        if !present.contains(&lc(t)) && !desired.iter().any(|d| lc(d) == lc(t)) {
            desired.push(t.clone());
        }
    }
    let mut edits: Vec<Ranged> = Vec::new();
    if desired != current {
        let op = if desired.is_empty() {
            PropertyOp::Delete {
                name: "tags".to_owned(),
            }
        } else {
            PropertyOp::Set {
                name: "tags".to_owned(),
                value: PropertyValue::List(
                    desired.into_iter().map(PropertyValue::String).collect(),
                ),
            }
        };
        let made = properties::edit(text, &op).map_err(|e| ToolError::plain(&e.0))?;
        edits.extend(made.into_iter().map(|e| Ranged {
            start: e.start,
            end: e.end,
            text: e.text,
        }));
    }
    // `#tag` in the text: the tag and one space beside it, so no gap is left.
    for t in &meta.tags {
        if !removes.contains(&lc(&t.name)) {
            continue;
        }
        let (mut start, mut end) = (t.span.start, t.span.end);
        match text.as_bytes().get(start.wrapping_sub(1)) {
            Some(b' ' | b'\t') if start > 0 => start -= 1,
            _ => {
                if matches!(text.as_bytes().get(end), Some(b' ' | b'\t')) {
                    end += 1;
                }
            }
        }
        edits.push(Ranged {
            start,
            end,
            text: String::new(),
        });
    }
    edits.sort_by_key(|e| (e.start, e.end));
    Ok(edits)
}

/// `vault_tag`: adds tags to a note and removes tags from it, as an edit for the user to
/// review. Tags are added to the note's `tags` property.
pub struct VaultTag;

impl VaultTag {
    /// The name on the wire.
    pub const NAME: &'static str = "vault_tag";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Add tags to a note, or remove them. Tags are added \
        to the note's tags property; a tag the note has is not added again. Removing a tag \
        takes it out of the tags property and out of the text. The note is not changed: the \
        user reviews the edit and accepts or rejects it.";

    /// JSON Schema of [`VaultTagArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "path": { "type": "string", "maxLength": 1024, "description": "The note's path in the vault" },
    "add": { "type": "array", "maxItems": 16, "items": { "type": "string", "minLength": 1, "maxLength": 100 }, "description": "Tags to add, with or without #" },
    "remove": { "type": "array", "maxItems": 16, "items": { "type": "string", "minLength": 1, "maxLength": 100 }, "description": "Tags to remove, with or without #" },
    "summary": { "type": "string", "maxLength": 500, "description": "A short reason for the user" }
  },
  "required": ["path"],
  "additionalProperties": false
}"#;

    /// Safe to run again: a second call with the same key returns the first proposal.
    pub const REPLAY_SAFE: bool = true;

    /// What a second call with the same key does.
    pub const REPLAY: ReplayClass = ReplayClass::Keyed;

    /// Runs the tool.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] the model can act on: arguments out of bounds, a path out of reach
    /// or with no note, a note whose properties are not valid YAML, tags that leave the
    /// note as it is, too many proposals waiting.
    pub async fn call(
        &self,
        scope: &ToolScope,
        key: &ToolCallKey,
        args: VaultTagArgs,
    ) -> Result<ToolOutput, ToolError> {
        let (add, remove) = args.validate()?;
        let hash = ArgsHash::new(Self::NAME)
            .text(&args.path)
            .list(&add)
            .list(&remove)
            .opt(args.summary.as_deref())
            .finish();
        if let Some(done) = replayed(scope, key, hash).await? {
            return Ok(done);
        }
        let file = scope.note_for_path(&args.path).await?;
        let (_, text) = scope.read_note(file).await?;
        let edits = tag_edits(&text, &add, &remove)?;
        let built = exact_edits(&text, &edits);
        let request = EditRequest {
            edits: built.edits.into_iter().map(to_edit).collect(),
            append: built.append,
            summary: args.summary,
        };
        let proposal = scope
            .propose_edit_for_call(key, hash, file, request)
            .await?;
        Ok(describe(&proposal))
    }
}

fn to_edit(e: super::tools::EditArg) -> super::scope::TextEdit {
    super::scope::TextEdit {
        old: e.old,
        new: e.new,
    }
}

// ---- vault_link ----

/// The text a link is made from is at most this many characters.
pub const MAX_LINK_TEXT_CHARS: usize = 1000;

/// The arguments of [`VaultLink`], as [`VaultLink::SCHEMA`] describes them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultLinkArgs {
    /// The note that gets the link. `.md` may be left out.
    pub path: String,
    /// The note the link points to.
    pub target: String,
    /// Text in the note to turn into the link, exactly as the note has it, found once. When
    /// left out, the link is added as a line at the end of the note.
    #[serde(default)]
    pub text: Option<String>,
    /// A short reason, shown to the user.
    #[serde(default)]
    pub summary: Option<String>,
}

impl VaultLinkArgs {
    /// Checks the bounds the schema states.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<(), ToolError> {
        check_chars("path", &self.path, MAX_PATH_CHARS)?;
        check_chars("target", &self.target, MAX_PATH_CHARS)?;
        check_summary(self.summary.as_ref())?;
        if let Some(t) = &self.text {
            if t.is_empty() {
                return Err(ToolError::plain(
                    "text is empty; leave it out to add the link at the end",
                ));
            }
            check_chars("text", t, MAX_LINK_TEXT_CHARS)?;
            if t.contains(['[', ']', '|', '\n', '\r']) {
                return Err(ToolError::plain(
                    "text must be one line without [, ] or |, the way the note writes it",
                ));
            }
        }
        Ok(())
    }
}

/// `vault_link`: links one note to another, as an edit for the user to review.
pub struct VaultLink;

impl VaultLink {
    /// The name on the wire.
    pub const NAME: &'static str = "vault_link";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Link a note to another note. With text, that exact \
        text in the note (found once, not already in a link) becomes the link. Without it, the \
        link is added as a line at the end. The note is not changed: the user reviews the edit \
        and accepts or rejects it.";

    /// JSON Schema of [`VaultLinkArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "path": { "type": "string", "maxLength": 1024, "description": "The note that gets the link" },
    "target": { "type": "string", "maxLength": 1024, "description": "The note the link points to" },
    "text": { "type": "string", "minLength": 1, "maxLength": 1000, "description": "Text in the note to turn into the link, exactly as written, found once; left out: the link goes at the end" },
    "summary": { "type": "string", "maxLength": 500, "description": "A short reason for the user" }
  },
  "required": ["path", "target"],
  "additionalProperties": false
}"#;

    /// Safe to run again: a second call with the same key returns the first proposal.
    pub const REPLAY_SAFE: bool = true;

    /// What a second call with the same key does.
    pub const REPLAY: ReplayClass = ReplayClass::Keyed;

    /// Runs the tool.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] the model can act on: arguments out of bounds, a path out of reach
    /// or with no note, a text that is not found once or is in a link already, a link the
    /// note has already, too many proposals waiting.
    pub async fn call(
        &self,
        scope: &ToolScope,
        key: &ToolCallKey,
        args: VaultLinkArgs,
    ) -> Result<ToolOutput, ToolError> {
        args.validate()?;
        let hash = ArgsHash::new(Self::NAME)
            .text(&args.path)
            .text(&args.target)
            .opt(args.text.as_deref())
            .opt(args.summary.as_deref())
            .finish();
        if let Some(done) = replayed(scope, key, hash).await? {
            return Ok(done);
        }
        let file = scope.note_for_path(&args.path).await?;
        let target = scope.note_for_path(&args.target).await?;
        if scope.entry(target).await?.kind != FileKind::Note {
            return Err(ToolError::plain("that file is not a note"));
        }
        if scope.entry(file).await?.id == scope.entry(target).await?.id {
            return Err(ToolError::plain("a note cannot be linked to itself"));
        }
        let (_, text) = scope.read_note(file).await?;
        let name = scope.link_text(file, target).await?;
        let mut request = EditRequest {
            summary: args.summary,
            ..EditRequest::default()
        };
        if let Some(wanted) = &args.text {
            let at = find_once(&text, wanted)?;
            let meta = parse_note(&text);
            let end = at + wanted.len();
            if meta
                .links
                .iter()
                .chain(&meta.embeds)
                .any(|l| l.span.start < end && at < l.span.end)
            {
                return Err(ToolError::plain("that text is already part of a link"));
            }
            let link = if *wanted == name {
                format!("[[{name}]]")
            } else {
                format!("[[{name}|{wanted}]]")
            };
            let built = exact_edits(
                &text,
                &[Ranged {
                    start: at,
                    end,
                    text: link,
                }],
            );
            request.edits = built.edits.into_iter().map(to_edit).collect();
            request.append = built.append;
        } else {
            let linked = scope
                .outgoing_links(file)
                .await?
                .iter()
                .any(|l| l.to == Some(target));
            if linked {
                return Err(ToolError::plain("the note already links to that note"));
            }
            request.append = Some(format!("[[{name}]]\n"));
        }
        let proposal = scope
            .propose_edit_for_call(key, hash, file, request)
            .await?;
        Ok(describe(&proposal))
    }
}

/// Where `wanted` is in `text`, when it is there exactly once, overlapping matches
/// counted as the core counts them.
fn find_once(text: &str, wanted: &str) -> Result<usize, ToolError> {
    let Some(first) = text.find(wanted) else {
        return Err(ToolError::plain("the text is not in the note"));
    };
    let step = wanted.chars().next().map_or(1, char::len_utf8);
    if text[first + step..].contains(wanted) {
        return Err(ToolError::plain(
            "the text is in the note more than once; add more of the text around it",
        ));
    }
    Ok(first)
}

// ---- vault_create_note ----

/// The arguments of [`VaultCreateNote`], as [`VaultCreateNote::SCHEMA`] describes them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultCreateNoteArgs {
    /// Where the new note goes. `.md` is added when it is left out; folders are made as
    /// needed.
    pub path: String,
    /// The note's text.
    pub text: String,
    /// A short reason, shown to the user.
    #[serde(default)]
    pub summary: Option<String>,
}

impl VaultCreateNoteArgs {
    /// Checks the bounds the schema states.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<(), ToolError> {
        check_chars("path", &self.path, MAX_PATH_CHARS)?;
        check_summary(self.summary.as_ref())?;
        if self.path.trim().is_empty() {
            return Err(ToolError::plain("path is empty"));
        }
        if self.text.len() > MAX_NEW_BYTES {
            return Err(ToolError::plain(&format!(
                "text is longer than {} KiB; create the note with the start and add the rest \
                 with vault_propose_edit once it is accepted",
                MAX_NEW_BYTES / 1024
            )));
        }
        Ok(())
    }
}

/// `vault_create_note`: a new note, as a proposal for the user to review.
pub struct VaultCreateNote;

impl VaultCreateNote {
    /// The name on the wire.
    pub const NAME: &'static str = "vault_create_note";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Propose a new note with its text. The note does not \
        exist until the user reviews the proposal and accepts it. The path must be free; \
        folders are made as needed.";

    /// JSON Schema of [`VaultCreateNoteArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "path": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Where the note goes, such as Ideas/Trip.md" },
    "text": { "type": "string", "description": "The note's text, at most 64 KiB" },
    "summary": { "type": "string", "maxLength": 500, "description": "A short reason for the user" }
  },
  "required": ["path", "text"],
  "additionalProperties": false
}"#;

    /// Safe to run again: a second call with the same key returns the first proposal.
    pub const REPLAY_SAFE: bool = true;

    /// What a second call with the same key does.
    pub const REPLAY: ReplayClass = ReplayClass::Keyed;

    /// Runs the tool.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] the model can act on: arguments out of bounds, a path out of reach
    /// or taken, too many proposals waiting.
    pub async fn call(
        &self,
        scope: &ToolScope,
        key: &ToolCallKey,
        args: VaultCreateNoteArgs,
    ) -> Result<ToolOutput, ToolError> {
        args.validate()?;
        let hash = ArgsHash::new(Self::NAME)
            .text(&args.path)
            .text(&args.text)
            .opt(args.summary.as_deref())
            .finish();
        if let Some(done) = replayed(scope, key, hash).await? {
            return Ok(done);
        }
        let path = ToolScope::note_path(&args.path)?;
        let proposal = scope
            .propose_create(key, hash, path, args.text, args.summary)
            .await?;
        Ok(describe(&proposal))
    }
}

// ---- vault_move_note ----

/// The arguments of [`VaultMoveNote`], as [`VaultMoveNote::SCHEMA`] describes them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultMoveNoteArgs {
    /// The note to move. `.md` may be left out.
    pub from: String,
    /// Where it goes. `.md` is added when it is left out; folders are made as needed.
    pub to: String,
    /// A short reason, shown to the user.
    #[serde(default)]
    pub summary: Option<String>,
}

impl VaultMoveNoteArgs {
    /// Checks the bounds the schema states.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] naming the argument.
    pub fn validate(&self) -> Result<(), ToolError> {
        check_chars("from", &self.from, MAX_PATH_CHARS)?;
        check_chars("to", &self.to, MAX_PATH_CHARS)?;
        check_summary(self.summary.as_ref())?;
        if self.from.trim().is_empty() || self.to.trim().is_empty() {
            return Err(ToolError::plain("from and to are needed"));
        }
        Ok(())
    }
}

/// `vault_move_note`: moves or renames a note, as a proposal for the user to review.
pub struct VaultMoveNote;

impl VaultMoveNote {
    /// The name on the wire.
    pub const NAME: &'static str = "vault_move_note";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Propose moving or renaming a note. The note stays \
        where it is until the user reviews the proposal and accepts it; links to it in other \
        notes are updated then. The new path must be free.";

    /// JSON Schema of [`VaultMoveNoteArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "from": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "The note's path now" },
    "to": { "type": "string", "minLength": 1, "maxLength": 1024, "description": "Where it goes, such as Archive/Plan.md" },
    "summary": { "type": "string", "maxLength": 500, "description": "A short reason for the user" }
  },
  "required": ["from", "to"],
  "additionalProperties": false
}"#;

    /// Safe to run again: a second call with the same key returns the first proposal.
    pub const REPLAY_SAFE: bool = true;

    /// What a second call with the same key does.
    pub const REPLAY: ReplayClass = ReplayClass::Keyed;

    /// Runs the tool.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] the model can act on: arguments out of bounds, a path out of reach,
    /// no note at `from`, a new path that is taken or is where the note is, too many
    /// proposals waiting.
    pub async fn call(
        &self,
        scope: &ToolScope,
        key: &ToolCallKey,
        args: VaultMoveNoteArgs,
    ) -> Result<ToolOutput, ToolError> {
        args.validate()?;
        let hash = ArgsHash::new(Self::NAME)
            .text(&args.from)
            .text(&args.to)
            .opt(args.summary.as_deref())
            .finish();
        if let Some(done) = replayed(scope, key, hash).await? {
            return Ok(done);
        }
        let file = scope.note_for_path(&args.from).await?;
        let to = ToolScope::note_path(&args.to)?;
        let proposal = scope
            .propose_move(key, hash, file, to, args.summary)
            .await?;
        Ok(describe(&proposal))
    }
}
