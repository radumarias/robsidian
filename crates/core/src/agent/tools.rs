//! The tools. Each reaches the vault through [`ToolScope`] only; nothing here names the
//! vault module or its handle (a test checks this file for it).

use core::fmt::Write as _;

use serde::Deserialize;

use super::scope::{EditRequest, TextEdit, ToolCallKey, ToolError, ToolOutput, ToolScope};
use crate::api::ProposedEdit;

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
        Ok(ToolOutput::note_text(proposal.file_id, describe(&proposal)))
    }
}

/// The model's view of a proposal: the path, the number of changes, and a unified diff.
/// No id.
fn describe(p: &ProposedEdit) -> String {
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
