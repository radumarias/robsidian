//! [`ToolScope`]: the one way an agent tool reaches the vault, and the types every tool
//! shares. The name differs from Rig's own `ToolContext`, which P3-07 holds beside it.

use core::fmt;

use crate::api::{ErrorCode, FileId, ProposedEdit, VaultPath};
use crate::error::{Error, Target};
use crate::vault::{MAX_EDITS, MAX_HUNKS, MAX_NEW_BYTES, MAX_NOTE_BYTES, Vault};

pub use crate::vault::{EditRequest, TextEdit};

/// rig-durable's `IdempotencyKey` in its display form, `{run}/{start}/{turn}/{index}`.
/// Opaque to the core. Every attempt of one tool call carries the same key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ToolCallKey(String);

impl ToolCallKey {
    /// A key of 1 to 256 bytes.
    ///
    /// # Errors
    ///
    /// A [`ToolError`] for an empty or longer key.
    pub fn new(key: impl Into<String>) -> Result<Self, ToolError> {
        let key = key.into();
        if key.is_empty() || key.len() > crate::vault::MAX_KEY_BYTES {
            return Err(ToolError::plain("the tool call's key is empty or too long"));
        }
        Ok(Self(key))
    }

    /// The key as given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A failed tool call, as the model sees it: plain English it can act on. It never holds
/// an id, a key or bytes, and no note text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolError {
    message: String,
    code: Option<ErrorCode>,
}

impl ToolError {
    fn plain(message: &str) -> Self {
        Self {
            message: message.to_owned(),
            code: None,
        }
    }

    /// What the model is told.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The core's code behind it, when there is one.
    #[must_use]
    pub fn code(&self) -> Option<ErrorCode> {
        self.code
    }

    /// The model's words for a core error. Edit indexes are 1-based here, as a person
    /// counts the edits in a list.
    pub(crate) fn from_core(error: &Error) -> Self {
        let at = |k: usize| match error.target() {
            Target::Indexes(list) => list.get(k).map_or(0, |i| i + 1),
            _ => 0,
        };
        let code = error.code();
        let message = match code {
            ErrorCode::File => "there is no note at that path".to_owned(),
            ErrorCode::NotANote => "that file is not a note".to_owned(),
            ErrorCode::NotEditable => {
                "that note cannot be edited: its file is not UTF-8 text".to_owned()
            }
            ErrorCode::OutOfReach => "that path is out of reach".to_owned(),
            ErrorCode::EditNotFound => format!("edit {}: the old text is not in the note", at(0)),
            ErrorCode::EditAmbiguous => format!(
                "edit {}: the old text is in the note more than once; add more of the text around it",
                at(0)
            ),
            ErrorCode::EditOverlap => format!("edits {} and {} change the same text", at(0), at(1)),
            ErrorCode::EditNoChange => "the edits leave the note as it is".to_owned(),
            ErrorCode::EditTooLarge => format!(
                "the edit is too large: at most {MAX_EDITS} replacements, {} KiB of new text, \
                 {MAX_HUNKS} changes, and notes of up to {} KiB; propose it in parts",
                MAX_NEW_BYTES / 1024,
                MAX_NOTE_BYTES / 1024
            ),
            ErrorCode::TooManyProposals => {
                "too many proposed edits wait for the user; wait until they are reviewed".to_owned()
            }
            ErrorCode::KeyReused => {
                "this tool call was made before with other arguments".to_owned()
            }
            ErrorCode::ReadOnlyVault => "the vault is read-only".to_owned(),
            other => format!("the call failed ({other})"),
        };
        Self {
            message,
            code: Some(code),
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ToolError {}

/// What a tool gives the model. Every text from a note goes through
/// [`ToolOutput::note_text`], which keeps the note it came from: the one place where
/// P3-08a adds its marks for untrusted content. The note's id is never in the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolOutput {
    text: String,
    source: Option<FileId>,
}

impl ToolOutput {
    /// Text that holds a note's content. P3-06a adds no marks.
    pub(crate) fn note_text(source: FileId, text: String) -> Self {
        Self {
            text,
            source: Some(source),
        }
    }

    /// What the model reads.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The note the text came from, for P3-08a's marks. Never shown to the model.
    #[must_use]
    pub fn source(&self) -> Option<FileId> {
        self.source
    }
}

/// The one way an agent tool reaches the vault. Its methods are the full list of what a
/// tool may do: read, or create a proposal. Accept and reject are not here.
///
/// Once P3-04 is merged, [`ToolScope::new`] itself checks that AI is on for the vault,
/// not only its caller.
pub struct ToolScope {
    vault: Vault,
}

impl ToolScope {
    /// Tools for this vault.
    #[must_use]
    pub fn new(vault: Vault) -> Self {
        Self { vault }
    }

    /// The note a path argument names. The reach rule is checked on the argument before
    /// any lookup, so a hidden path is out of reach whether or not it exists. Then the
    /// path itself, then the path with `.md` added. The vault checks the reach rule again
    /// on the note the id resolves to.
    pub(crate) async fn note_for_path(&self, path: &str) -> Result<FileId, ToolError> {
        let parsed =
            VaultPath::new(path).map_err(|_| ToolError::plain("that is not a vault path"))?;
        if parsed.is_hidden() {
            return Err(ToolError::from_core(&Error::Denied {
                code: ErrorCode::OutOfReach,
                target: Target::None,
            }));
        }
        let found = self
            .vault
            .id_for_path(&parsed)
            .await
            .map_err(|e| ToolError::from_core(&e))?;
        if let Some(id) = found {
            return Ok(id);
        }
        if !parsed.as_str().to_lowercase().ends_with(".md")
            && let Ok(with_md) = VaultPath::new(format!("{path}.md"))
            && let Some(id) = self
                .vault
                .id_for_path(&with_md)
                .await
                .map_err(|e| ToolError::from_core(&e))?
        {
            return Ok(id);
        }
        Err(ToolError::from_core(&Error::NotFound {
            code: ErrorCode::File,
            target: Target::None,
        }))
    }

    /// Creates a proposal under the call's key.
    pub(crate) async fn propose_edit(
        &self,
        key: &ToolCallKey,
        file: FileId,
        request: EditRequest,
    ) -> Result<ProposedEdit, ToolError> {
        self.vault
            .propose_edit(file, request, Some(key.as_str().to_owned()))
            .await
            .map_err(|e| ToolError::from_core(&e))
    }
}
