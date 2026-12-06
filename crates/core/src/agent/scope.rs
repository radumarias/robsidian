//! [`ToolScope`]: the one way an agent tool reaches the vault, and the types every tool
//! shares. The name differs from Rig's own `ToolContext`, which P3-07 holds beside it.

use core::fmt;

use crate::api::{
    DirListing, ErrorCode, FileEntry, FileId, LinkRef, LinkTarget, ProposedEdit, QueryReply,
    QueryRequest, Resolution, SearchHit, TaskRow, VaultPath,
};
use crate::error::{Error, Target};
use crate::vault::{CallKey, MAX_EDITS, MAX_HUNKS, MAX_NOTE_BYTES, Vault};

pub use crate::vault::{EditRequest, TextEdit};
pub(crate) use crate::vault::{MAX_NEW_BYTES, MAX_SUMMARY_CHARS};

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
    /// A failure the model can act on, with no core error behind it: an argument that does
    /// not fit what the tool takes.
    pub(crate) fn plain(message: &str) -> Self {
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
            _ if matches!(error, Error::AlreadyExists { .. }) => {
                "a note or folder with that name is already there".to_owned()
            }
            ErrorCode::NameCollision => {
                "a note or folder in that folder has a name that differs from it only in case \
                 or form"
                    .to_owned()
            }
            ErrorCode::Folder => "there is no folder at that path".to_owned(),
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
            ErrorCode::EditNoChange => "the change leaves the note as it is".to_owned(),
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
            ErrorCode::TaskChanged => "no task with that line number and text is in the note \
                now; read the tasks again with tasks_list"
                .to_owned(),
            ErrorCode::BoardChanged => "the board changed since it was read; call board_read \
                again and use the rev it gives"
                .to_owned(),
            ErrorCode::NotABoard => "that note is not a Kanban board".to_owned(),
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

/// What a tool gives the model. Every text from a note goes through one of the
/// [`ToolOutput`] constructors that keep the notes it came from: the one place where P3-08a
/// adds its marks for untrusted content. A note's id is never in the text.
///
/// A text a model may quote back (a note read by `vault_read`) keeps what the tool added
/// apart from what the note says: [`ToolOutput::body`] is the note's text, byte for byte,
/// and the lines before it are the tool's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolOutput {
    text: String,
    sources: Vec<FileId>,
    body: usize,
}

impl ToolOutput {
    /// Text that holds a note's content. P3-06a adds no marks.
    pub(crate) fn note_text(source: FileId, text: String) -> Self {
        Self::note_texts(vec![source], text)
    }

    /// Text that holds content from several notes, such as search hits or a listing.
    pub(crate) fn note_texts(sources: Vec<FileId>, text: String) -> Self {
        Self {
            text,
            sources,
            body: 0,
        }
    }

    /// A note's text, after lines the tool adds. The header ends at a line break, and
    /// `body` follows it unchanged.
    pub(crate) fn note_body(source: FileId, header: &str, body: &str) -> Self {
        Self {
            text: format!("{header}\n{body}"),
            sources: vec![source],
            body: header.len() + 1,
        }
    }

    /// The tool's own words, with no text from any note.
    pub(crate) fn plain(text: String) -> Self {
        Self {
            text,
            sources: Vec::new(),
            body: 0,
        }
    }

    /// What the model reads.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The part of [`text`](Self::text) that is a note's text and nothing the tool added:
    /// all of it, unless the tool put lines before it.
    #[must_use]
    pub fn body(&self) -> &str {
        &self.text[self.body..]
    }

    /// The note the text came from, when there is exactly one, for P3-08a's marks. Never
    /// shown to the model.
    #[must_use]
    pub fn source(&self) -> Option<FileId> {
        match self.sources.as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    }

    /// Every note the text came from. Never shown to the model.
    #[must_use]
    pub fn sources(&self) -> &[FileId] {
        &self.sources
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

    /// The path a note has, or is to get, from a path argument: `.md` is added when the text
    /// does not end with it. A hidden path is out of reach, whatever is or is not there.
    pub(crate) fn note_path(path: &str) -> Result<VaultPath, ToolError> {
        let with = if path.to_lowercase().ends_with(".md") {
            path.to_owned()
        } else {
            format!("{path}.md")
        };
        let parsed =
            VaultPath::new(with).map_err(|_| ToolError::plain("that is not a vault path"))?;
        if parsed.is_hidden() {
            return Err(Self::out_of_reach());
        }
        Ok(parsed)
    }

    /// The entry of a file a path argument named, after the reach rule on the path it is
    /// at now.
    pub(crate) async fn entry(&self, file: FileId) -> Result<FileEntry, ToolError> {
        let entry = self
            .vault
            .entry(file)
            .await
            .map_err(|e| ToolError::from_core(&e))?;
        if entry.path.is_hidden() {
            return Err(Self::out_of_reach());
        }
        Ok(entry)
    }

    fn out_of_reach() -> ToolError {
        ToolError::from_core(&Error::Denied {
            code: ErrorCode::OutOfReach,
            target: Target::None,
        })
    }

    /// A note's path and text, as a read leaves it after the merge of an outside change.
    pub(crate) async fn read_note(&self, file: FileId) -> Result<(VaultPath, String), ToolError> {
        self.vault
            .read_in_reach(file)
            .await
            .map_err(|e| ToolError::from_core(&e))
    }

    /// One level of a folder, hidden entries removed. `None` is the root. A hidden folder
    /// is out of reach whether or not it exists.
    pub(crate) async fn list_dir(&self, dir: Option<&str>) -> Result<DirListing, ToolError> {
        let path = match dir {
            Some(d) => {
                let p =
                    VaultPath::new(d).map_err(|_| ToolError::plain("that is not a vault path"))?;
                if p.is_hidden() {
                    return Err(Self::out_of_reach());
                }
                Some(p)
            }
            None => None,
        };
        let mut listing = self
            .vault
            .list(path.as_ref())
            .await
            .map_err(|e| ToolError::from_core(&e))?;
        listing.folders.retain(|f| !f.is_hidden());
        listing.files.retain(|f| !f.path.is_hidden());
        Ok(listing)
    }

    /// Full-text search, hidden paths removed. Asks for more than `limit` so that hits
    /// under hidden paths do not use up the limit.
    pub(crate) async fn search(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<SearchHit>, ToolError> {
        let ask = limit.saturating_mul(4).clamp(limit, 500);
        let mut hits = self
            .vault
            .search(query.to_owned(), ask)
            .await
            .map_err(|e| ToolError::from_core(&e))?;
        hits.retain(|h| !h.path.is_hidden());
        hits.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        Ok(hits)
    }

    /// Every task of the vault with its fields, hidden paths removed.
    pub(crate) async fn task_rows(&self) -> Result<Vec<TaskRow>, ToolError> {
        let mut rows = self
            .vault
            .task_rows()
            .await
            .map_err(|e| ToolError::from_core(&e))?;
        rows.retain(|r| !r.path.is_hidden());
        Ok(rows)
    }

    /// Runs a query of the search language, hidden paths removed from the hits. Asks for
    /// more than `limit` so that hits under hidden paths do not use up the limit.
    pub(crate) async fn query(&self, mut request: QueryRequest) -> Result<QueryReply, ToolError> {
        let limit = request.limit;
        request.limit = limit.saturating_mul(4).clamp(limit, 500);
        let mut reply = self
            .vault
            .query(request)
            .await
            .map_err(|e| ToolError::from_core(&e))?;
        if let QueryReply::Hits { hits, .. } = &mut reply {
            hits.retain(|h| !h.path.is_hidden());
            hits.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        }
        Ok(reply)
    }

    /// The links to a note from other notes, hidden paths removed.
    pub(crate) async fn backlinks(&self, file: FileId) -> Result<Vec<LinkRef>, ToolError> {
        let mut links = self
            .vault
            .backlinks(file)
            .await
            .map_err(|e| ToolError::from_core(&e))?;
        links.retain(|l| !l.from_path.is_hidden());
        Ok(links)
    }

    /// The links a note makes, resolved or not, hidden targets removed.
    pub(crate) async fn outgoing_links(&self, file: FileId) -> Result<Vec<LinkRef>, ToolError> {
        let mut links = self
            .vault
            .outgoing_links(file)
            .await
            .map_err(|e| ToolError::from_core(&e))?;
        links.retain(|l| l.to_path.as_ref().is_none_or(|p| !p.is_hidden()));
        Ok(links)
    }

    /// The shortest text that names `to` in a link written in `from`: the name alone when
    /// that finds the file, else the fewest folders that do, else the whole path. A note
    /// loses its `.md`.
    pub(crate) async fn link_text(&self, from: FileId, to: FileId) -> Result<String, ToolError> {
        let path = self.entry(to).await?.path;
        let strip = |text: String| {
            if path.is_note() {
                text.trim_end_matches(".md").to_owned()
            } else {
                text
            }
        };
        let segments: Vec<&str> = path.as_str().split('/').collect();
        for take in 1..=segments.len() {
            let text = strip(segments[segments.len() - take..].join("/"));
            let target = LinkTarget {
                path: text.clone(),
                heading: None,
                block: None,
            };
            let found = self
                .vault
                .resolve_target(from, &target)
                .await
                .map_err(|e| ToolError::from_core(&e))?;
            if matches!(found, Resolution::Resolved { id, .. } if id == to) {
                return Ok(text);
            }
        }
        Ok(strip(path.as_str().to_owned()))
    }

    /// The proposal a call's key made before, looked up by the hash of the tool's own
    /// arguments. `None` for a new key; an error for a key made with other arguments.
    pub(crate) async fn replayed(
        &self,
        key: &ToolCallKey,
        args: [u8; 32],
    ) -> Result<Option<ProposedEdit>, ToolError> {
        self.vault
            .replayed_proposal(key.as_str().to_owned(), args)
            .await
            .map_err(|e| ToolError::from_core(&e))
    }

    /// Creates an edit proposal for a tool that built its replacements from the note, under
    /// the call's key and the hash of the tool's own arguments.
    pub(crate) async fn propose_edit_for_call(
        &self,
        key: &ToolCallKey,
        args: [u8; 32],
        file: FileId,
        request: EditRequest,
    ) -> Result<ProposedEdit, ToolError> {
        let key = CallKey {
            key: key.as_str().to_owned(),
            args: Some(args),
        };
        self.vault
            .propose_edit_for_call(file, request, key)
            .await
            .map_err(|e| ToolError::from_core(&e))
    }

    /// Creates a proposal of a new note.
    pub(crate) async fn propose_create(
        &self,
        key: &ToolCallKey,
        args: [u8; 32],
        path: VaultPath,
        text: String,
        summary: Option<String>,
    ) -> Result<ProposedEdit, ToolError> {
        let key = CallKey {
            key: key.as_str().to_owned(),
            args: Some(args),
        };
        self.vault
            .propose_create_for_call(path, text, summary, key)
            .await
            .map_err(|e| ToolError::from_core(&e))
    }

    /// Creates a proposal of a move.
    pub(crate) async fn propose_move(
        &self,
        key: &ToolCallKey,
        args: [u8; 32],
        file: FileId,
        to: VaultPath,
        summary: Option<String>,
    ) -> Result<ProposedEdit, ToolError> {
        let key = CallKey {
            key: key.as_str().to_owned(),
            args: Some(args),
        };
        self.vault
            .propose_move_for_call(file, to, summary, key)
            .await
            .map_err(|e| ToolError::from_core(&e))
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
