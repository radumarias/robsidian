//! The tools. Each reaches the vault through [`ToolScope`] only; nothing here names the
//! vault module or its handle (a test checks this file for it).

use core::fmt::Write as _;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::scope::{EditRequest, TextEdit, ToolCallKey, ToolError, ToolOutput, ToolScope};
use crate::api::{ProposedChange, ProposedEdit};

/// A path argument is at most this many characters.
pub const MAX_PATH_CHARS: usize = 1024;

/// How a tool answers a second call with the same idempotency key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayClass {
    /// It only reads. A second call just runs again and answers from the vault as it is
    /// then. rig-durable records the first answer and reuses it within a run.
    Read,
    /// It makes a proposal under the key. A second call with the key and the same arguments
    /// returns the proposal the first made, also after a crash and a restart, and also once
    /// the user has decided it. The same key with other arguments is refused.
    Keyed,
}

/// What P3-07 needs of a tool to offer it to the model and to run it.
#[derive(Clone, Copy, Debug)]
pub struct ToolSpec {
    /// The name on the wire.
    pub name: &'static str,
    /// What the model is told the tool does.
    pub description: &'static str,
    /// JSON Schema of the arguments.
    pub schema: &'static str,
    /// What a second call with the same key does.
    pub replay: ReplayClass,
}

/// `Err` for a text of more than `max` characters, naming the argument.
pub(crate) fn check_chars(name: &str, text: &str, max: usize) -> Result<(), ToolError> {
    if text.chars().count() > max {
        return Err(ToolError::plain(&format!(
            "{name} is longer than {max} characters"
        )));
    }
    Ok(())
}

/// SHA-256 of a tool's own arguments, each length-prefixed, under the tool's name. A call's
/// key is stored with it: the same key with other arguments is `keyReused`.
pub(crate) struct ArgsHash(Sha256);

impl ArgsHash {
    pub(crate) fn new(tool: &str) -> Self {
        let mut h = Self(Sha256::new());
        h.put(b"robsidian/tool/v1");
        h.put(tool.as_bytes());
        h
    }

    fn put(&mut self, bytes: &[u8]) {
        self.0.update((bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
    }

    pub(crate) fn text(mut self, text: &str) -> Self {
        self.put(text.as_bytes());
        self
    }

    pub(crate) fn opt(mut self, text: Option<&str>) -> Self {
        match text {
            Some(t) => {
                self.put(b"some");
                self.put(t.as_bytes());
            }
            None => self.put(b"none"),
        }
        self
    }

    pub(crate) fn list(mut self, items: &[String]) -> Self {
        self.put(&(items.len() as u64).to_le_bytes());
        for i in items {
            self.put(i.as_bytes());
        }
        self
    }

    pub(crate) fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

/// One exact replacement, as the model writes it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditArg {
    /// The text to replace, quoted from the note exactly, once in the note.
    pub old: String,
    /// The text that takes its place.
    pub new: String,
}

/// The arguments of [`ProposeEdit`], as [`ProposeEdit::SCHEMA`] describes them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposeEditArgs {
    /// The note's vault path. `.md` may be left out.
    pub path: String,
    /// Exact replacements.
    #[serde(default)]
    pub edits: Vec<EditArg>,
    /// Text to add at the end of the note.
    #[serde(default)]
    pub append: Option<String>,
    /// A short reason, shown to the user.
    #[serde(default)]
    pub summary: Option<String>,
}

/// `vault_propose_edit` (the plan's `vault.propose_edit`): proposes an edit of one note.
/// The note is not changed; the user accepts or rejects the proposal.
pub struct ProposeEdit;

impl ProposeEdit {
    /// The name on the wire. Tool-call formats and constrained decoders expect
    /// `[a-zA-Z0-9_-]`, so later tools follow it: `vault_read`, `vault_search`.
    pub const NAME: &'static str = "vault_propose_edit";

    /// What the model is told the tool does.
    pub const DESCRIPTION: &'static str = "Propose an edit of one note. Quote each text to \
        replace exactly as the note has it, with enough of the text around it to be found \
        once. The note is not changed: the user reviews the edit and accepts or rejects it.";

    /// JSON Schema of [`ProposeEditArgs`].
    pub const SCHEMA: &'static str = r#"{
  "type": "object",
  "properties": {
    "path": { "type": "string", "description": "The note's path in the vault, such as Projects/Plan.md" },
    "edits": {
      "type": "array",
      "maxItems": 64,
      "description": "Exact replacements, each old text found once in the note",
      "items": {
        "type": "object",
        "properties": {
          "old": { "type": "string", "minLength": 1, "description": "Text to replace, exactly as in the note, found once" },
          "new": { "type": "string", "description": "The text that takes its place" }
        },
        "required": ["old", "new"],
        "additionalProperties": false
      }
    },
    "append": { "type": "string", "description": "Text to add at the end of the note" },
    "summary": { "type": "string", "maxLength": 500, "description": "A short reason for the user" }
  },
  "required": ["path"],
  "additionalProperties": false
}"#;

    /// Safe to run again: a second call with the same key returns the first proposal.
    /// P3-07 maps it to Rig's `idempotent_hint`.
    pub const REPLAY_SAFE: bool = true;

    /// What a second call with the same key does.
    pub const REPLAY: ReplayClass = ReplayClass::Keyed;

    /// Runs the tool.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] the model can act on: a path out of reach or with no note, an edit
    /// whose old text is not found once, edits that overlap or change nothing, an edit too
    /// large, too many proposals waiting.
    pub async fn call(
        &self,
        scope: &ToolScope,
        key: &ToolCallKey,
        args: ProposeEditArgs,
    ) -> Result<ToolOutput, ToolError> {
        let file = scope.note_for_path(&args.path).await?;
        let request = EditRequest {
            edits: args
                .edits
                .into_iter()
                .map(|e| TextEdit {
                    old: e.old,
                    new: e.new,
                })
                .collect(),
            append: args.append,
            summary: args.summary,
        };
        let proposal = scope.propose_edit(key, file, request).await?;
        Ok(describe(&proposal))
    }
}

/// The model's view of a proposal: for an edit the path, the number of changes and a
/// unified diff; for a create or a move one line. No id.
pub(crate) fn describe(p: &ProposedEdit) -> ToolOutput {
    match &p.change {
        ProposedChange::Edit => ToolOutput::note_text(p.file_id, describe_edit(p)),
        ProposedChange::Create { text, .. } => ToolOutput::plain(format!(
            "Proposed a new note at {}: {} characters. The note does not exist until the user \
             accepts it.",
            p.path.as_str(),
            text.chars().count()
        )),
        ProposedChange::Move { from, to, .. } => ToolOutput::note_text(
            p.file_id,
            format!(
                "Proposed moving {} to {}. The note stays where it is until the user accepts it; \
                 links to it are updated then.",
                from.as_str(),
                to.as_str()
            ),
        ),
    }
}

fn describe_edit(p: &ProposedEdit) -> String {
    let n = p.hunks.len();
    let mut out = format!(
        "Proposed an edit to {}: {n} change{}. The note is unchanged until the user accepts it.",
        p.path.as_str(),
        if n == 1 { "" } else { "s" }
    );
    for h in &p.hunks {
        let _ = write!(out, "\n@@ line {} @@", h.line);
        for line in format!("{}{}{}", h.lead, h.removed, h.trail).split('\n') {
            out.push_str("\n-");
            out.push_str(line);
        }
        for line in format!("{}{}{}", h.lead, h.inserted, h.trail).split('\n') {
            out.push_str("\n+");
            out.push_str(line);
        }
    }
    out
}
