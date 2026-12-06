//! The worker protocol: the messages between a UI and the core.
//!
//! `docs/design/worker-protocol.md` is the specification; this module is its types. The
//! same messages cross boundary W (a tab's UI and its worker), T (follower and leader
//! workers, wrapped in [`TabMessage`]) and B (the editor web view and a native host, the
//! subset [`Request::on_editor_host`] names).
//!
//! Every enum is internally tagged and has struct or unit variants only. Serde buffers the
//! content of an internally tagged newtype variant and merges the tag into it, which is
//! fragile for bytes and nested tags, so there are none: a reply carries its value in a
//! `value` field.

use serde::{Deserialize, Serialize};

use super::{
    AliasRef, ClientId, CoreError, DeleteMode, DirListing, DocEvent, DocSnapshot, EditRequest,
    Epoch, Event, FileEntry, FileId, FileRef, GraphOptions, Heading, KanbanBoard, KanbanOp,
    LineageId, LinkRef, LinkSuggestion, LinkTarget, Mention, NoteMetadata, NoteProperties,
    PropertyOp, ProposalId, ProposedEdit, QueryReply, QueryRequest, RenameOptions, RequestId,
    ResolvedTarget, SearchHit, SessionId, StorageSpec, SubscriptionId, TagCount, TaskRef, TaskRow,
    Timestamp, UploadId, VaultGraph, VaultId, VaultInfo, VaultOptions, VaultPath,
};
use crate::storage::EntryKind;

/// The version of this protocol. In the follower's `Hello`, in the client's
/// [`ClientMessage::Hello`], in [`ServerMessage::Ready`], in the name of the tab channel
/// (`robsidian-v<PROTOCOL_VERSION>-vault-<VaultId>`) and in every leader announcement.
///
/// Raised on any change an older peer would misread: a removed or renamed variant or
/// field, a changed meaning. Adding a request, a reply, an event or an error code does not
/// raise it, because every peer handles a tag it does not know.
pub const PROTOCOL_VERSION: u32 = 1;

/// A UI to its worker (W), or the editor web view to its host (B).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum ClientMessage {
    /// The first message. Answered by [`ServerMessage::Ready`], or by
    /// [`ServerMessage::ReloadRequired`] when the versions differ. Sent again after every
    /// [`ServerMessage::Epoch`]. Never forwarded on T.
    Hello {
        /// The client's [`PROTOCOL_VERSION`].
        protocol_version: u32,
    },
    /// A request. Answered by exactly one [`ServerMessage::Reply`] with the same id.
    Request {
        /// Unique per client while the request is pending.
        id: RequestId,
        /// What to do.
        request: Request,
    },
    /// Best-effort cancel of a pending request. Never answered itself: the request's own
    /// reply says whether it was cancelled.
    Cancel {
        /// The request to cancel.
        id: RequestId,
    },
}

/// The worker to a UI (W), or the host to the editor web view (B).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum ServerMessage {
    /// The answer to [`ClientMessage::Hello`].
    Ready {
        /// The server's [`PROTOCOL_VERSION`].
        protocol_version: u32,
        /// The core's crate version, for logs and error reports.
        core_version: String,
        /// The running core instance.
        epoch: Epoch,
        /// Whether this tab's worker runs the core or forwards to the one that does.
        role: Role,
    },
    /// A new core instance took over. Session, subscription and upload ids of the old
    /// epoch are gone: say `Hello`, open the vault, subscribe and reopen documents again.
    Epoch {
        /// The new epoch.
        epoch: Epoch,
    },
    /// Another side runs a different protocol version. The side with the lower version
    /// reloads; until then nothing is forwarded.
    ReloadRequired {
        /// The highest version seen.
        protocol_version: u32,
    },
    /// The one answer to a request.
    Reply {
        /// The request's id.
        id: RequestId,
        /// Its result.
        outcome: Outcome,
    },
    /// A vault event for one subscription.
    Event {
        /// The subscription.
        sub: SubscriptionId,
        /// What happened.
        event: Event,
    },
    /// A document change for one session. Never dropped.
    Doc {
        /// The session.
        session: SessionId,
        /// The change.
        event: DocEvent,
    },
    /// The core trapped (a panic). The tab starts a new worker, which leads to a new
    /// epoch. `message` is not safe in an error report.
    Fatal {
        /// The panic message.
        message: String,
    },
}

/// Whether a tab's worker runs the core for its vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum Role {
    /// It holds the vault's Web Lock and runs the core. Always the case natively.
    Leader,
    /// It forwards to the leader on T.
    Follower,
}

/// The result of a request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Outcome {
    /// It worked.
    Ok {
        /// The value; its `type` is the one [`Request::reply_type`] names.
        value: Reply,
    },
    /// It failed.
    Err {
        /// Why.
        error: CoreError,
    },
}

impl From<Result<Reply, CoreError>> for Outcome {
    fn from(result: Result<Reply, CoreError>) -> Self {
        match result {
            Ok(value) => Self::Ok { value },
            Err(error) => Self::Err { error },
        }
    }
}

/// How a request behaves when the leader changes, and where it is answered.
///
/// | Class | Answered by | On a new epoch, if pending |
/// |---|---|---|
/// | `local` | the tab's own worker; never forwarded on T | not affected |
/// | `read` | the leader | resent as it is |
/// | `write` | the leader | failed with `interrupted`/`leaderChanged` |
/// | `session` | the leader | failed with `interrupted`/`leaderChanged`; the client redoes it as part of handling `epoch` |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RequestClass {
    /// Needs no open vault: answered by the tab's own worker.
    Local,
    /// Changes nothing; safe to send again.
    Read,
    /// Changes the vault; the old leader may or may not have applied it.
    Write,
    /// Opens or uses per-epoch state: the vault, a subscription or a document session.
    Session,
}

impl RequestClass {
    /// The class as the generated TypeScript writes it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Read => "read",
            Self::Write => "write",
            Self::Session => "session",
        }
    }
}

/// Everything a client can ask of the core. Each request maps to one `Vault` method (or,
/// for `local` requests, a function that needs no vault), and its reply has the type
/// [`Request::reply_type`] names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum Request {
    // Vault registry: before any vault is open (storage.md, "The vault registry").
    /// The vaults on this device. Reply `vaultList`.
    ListVaults,
    /// Creates a vault and mints its `VaultId`. On the web the creating tab becomes its
    /// leader. Reply `vaultSummary`.
    CreateVault {
        /// The display name. Not safe in an error report.
        name: String,
    },
    /// Deletes a vault and its private state. Destroys user data: the UI asks the user to
    /// confirm, and no agent tool may send it. `busy`/`vaultInUse` while another tab has
    /// it open. Natively it never touches the user's folder. Reply `unit`.
    DeleteVault {
        /// The vault.
        vault_id: VaultId,
    },

    // The open vault.
    /// Opens the vault this client shows, or attaches to it when it is already open.
    /// Reply `vaultInfo`.
    OpenVault {
        /// Which storage.
        spec: StorageSpec,
        /// How to open it.
        options: VaultOptions,
    },
    /// Detaches this client. The vault closes when the last client leaves. Reply `unit`.
    CloseVault,
    /// Reply `vaultInfo`.
    VaultInfo,

    // Tree.
    /// One level of a folder, tracked files only. Reply `dirListing`.
    List {
        /// The folder; `null` for the vault root.
        dir: Option<VaultPath>,
    },
    /// Reply `fileEntry`.
    Entry {
        /// The file.
        id: FileId,
    },
    /// Reply `maybeFileId`.
    IdForPath {
        /// The path.
        path: VaultPath,
    },
    /// Every file in storage, tracked or not (`.obsidian/` has no `FileId`), for export.
    /// Reply `fileList`.
    ListFiles {
        /// The folder; `null` for the vault root.
        dir: Option<VaultPath>,
        /// Include everything below `dir`.
        recursive: bool,
    },

    // Content.
    /// Reply `text`.
    ReadText {
        /// The note.
        id: FileId,
    },
    /// Reply `bytes`.
    ReadBytes {
        /// The file.
        id: FileId,
    },
    /// Part of any file by path, for export in ranges of a few MB. Reply `bytes`, shorter
    /// than `len` at the end of the file.
    ReadFileRange {
        /// The file.
        path: VaultPath,
        /// Where to start, in bytes (≤ 2^53).
        #[cfg_attr(feature = "ts", ts(type = "number"))]
        offset: u64,
        /// How many bytes at most.
        len: u32,
    },
    /// Many small files, or ranges of files, by path in one round trip, for export (P5-09g).
    /// Reads are served in order, as many as fit [`READ_FILES_MAX_BYTES`] (by their `len`) and
    /// [`READ_FILES_MAX_COUNT`]; the reply says how many, and the caller asks again for the
    /// rest. A read with a `len` over the byte cap fails alone: such a file goes by
    /// `readFileRange`. Reply `fileBatch`.
    ReadFiles {
        /// The reads, in the order they are wanted.
        reads: Vec<FileRead>,
    },
    /// Reply `fileEntry`.
    CreateNote {
        /// Where.
        path: VaultPath,
        /// The note's text.
        text: String,
    },
    /// Writes a whole file. Onto a note whose document is loaded, the text is diffed in.
    /// Reply `fileEntry`.
    WriteFile {
        /// Where.
        path: VaultPath,
        /// The content.
        #[serde(with = "serde_bytes")]
        #[cfg_attr(feature = "ts", ts(type = "Uint8Array"))]
        bytes: Vec<u8>,
        /// Replace a file that is there.
        overwrite: bool,
        /// The file time to keep, for imports; `null` means now.
        modified: Option<Timestamp>,
    },
    /// Starts a chunked write of a large file. Reply `upload`.
    WriteFileBegin {
        /// Where.
        path: VaultPath,
        /// Replace a file that is there.
        overwrite: bool,
        /// The file time to keep; `null` means now.
        modified: Option<Timestamp>,
    },
    /// The next chunk, in order. Reply `unit`.
    WriteFileChunk {
        /// The upload.
        upload: UploadId,
        /// The chunk.
        #[serde(with = "serde_bytes")]
        #[cfg_attr(feature = "ts", ts(type = "Uint8Array"))]
        bytes: Vec<u8>,
    },
    /// Makes the file appear with every chunk sent. Reply `fileEntry`.
    WriteFileCommit {
        /// The upload.
        upload: UploadId,
    },
    /// Drops the upload; nothing is written. Reply `unit`.
    WriteFileAbort {
        /// The upload.
        upload: UploadId,
    },
    /// Reply `fileEntry`, at the new path.
    Rename {
        /// The file.
        id: FileId,
        /// The new path.
        to: VaultPath,
        /// Whether to rewrite links.
        options: RenameOptions,
    },
    /// Reply `unit`.
    Delete {
        /// The file.
        id: FileId,
        /// Trash or remove.
        mode: DeleteMode,
    },

    // Folders.
    /// Reply `unit`.
    CreateFolder {
        /// The folder.
        path: VaultPath,
    },
    /// Moves a folder with everything under it. Reply `unit`.
    RenameFolder {
        /// The folder.
        from: VaultPath,
        /// The new path.
        to: VaultPath,
        /// Whether to rewrite links.
        options: RenameOptions,
    },
    /// Removes a folder with everything under it. Reply `unit`.
    DeleteFolder {
        /// The folder.
        path: VaultPath,
        /// Trash or remove.
        mode: DeleteMode,
    },

    // Metadata.
    /// A note's metadata. Reply `noteMetadata`.
    Metadata {
        /// The note.
        id: FileId,
    },
    /// Parses text that need not be in a vault (the P0-05b shell, a pasted note). Reply
    /// `noteMetadata`.
    ParseMarkdown {
        /// The whole note.
        text: String,
    },

    // Index queries (P1-04b). They wait for the vault's first index build.
    /// The links to a file from other notes. Reply `linkRefs`.
    Backlinks {
        /// The file.
        id: FileId,
    },
    /// The links, embeds and property links of a note. Reply `linkRefs`.
    OutgoingLinks {
        /// The note.
        id: FileId,
    },
    /// The links that resolve to no file, of one note or of the whole vault. Reply
    /// `linkRefs`.
    UnresolvedLinks {
        /// The note; `null` for the whole vault.
        id: Option<FileId>,
    },
    /// Where other notes write this note's name or an alias outside links. Reply
    /// `mentions`.
    UnlinkedMentions {
        /// The note.
        id: FileId,
    },
    /// Every tag with its count; a nested tag counts under its parents. Reply `tagCounts`.
    Tags,
    /// The notes that use a tag or a tag nested under it. Reply `fileRefs`.
    FilesWithTag {
        /// The tag, with or without `#`.
        tag: String,
    },
    /// The aliases of one note or of every note. Reply `aliasRefs`.
    Aliases {
        /// The note; `null` for every note.
        id: Option<FileId>,
    },
    /// A note's headings in order. Reply `headings`.
    Outline {
        /// The note.
        id: FileId,
    },
    /// The tasks of one note or of every note. Reply `taskRefs`.
    Tasks {
        /// The note; `null` for every note.
        id: Option<FileId>,
    },
    /// Every task of the vault with what its line says: status, dates, priority, tags and
    /// recurrence (row P5-03b). In path and document order. Reply `taskRows`.
    TaskRows,
    /// Sets the status character of one task line, as an ordinary local edit of the note's
    /// Yjs document: only the one character changes. The task is found by `line` (1-based)
    /// and `text` (the text after its checkbox, as a task row gives it). Reply `taskRows`:
    /// the note's tasks after the edit.
    ///
    /// Fails with `conflict`/`taskChanged` when the note has no such task at that line
    /// any more (it changed since the row was read).
    TaskSetStatus {
        /// The note.
        id: FileId,
        /// The 1-based line of the task.
        line: u32,
        /// The task's text after the checkbox, as read.
        text: String,
        /// The new status character: a space, `x`, `/` or `-`.
        status: char,
    },
    /// Full-text search over the notes' names and texts: words that must all match as the
    /// start of a word, and `"quoted phrases"`. Reply `searchHits`, best first.
    Search {
        /// The query.
        query: String,
        /// Most hits to return (500 at most).
        limit: u32,
    },

    /// A query of the search language: Obsidian's operators, regexes, `OR`, `-` and groups
    /// (row P5-01c). Reply `queryResult`: the hits, or the errors of a bad query.
    Query {
        /// The query, its case rule, order and limit.
        request: QueryRequest,
    },

    /// The vault as a graph: files and the links between them, shaped by the options (row
    /// P5-06). Reply `graph`.
    Graph {
        /// What to show and hide.
        options: GraphOptions,
    },

    /// A note read as a Kanban board (row P5-04b). Reply `kanbanBoard`: `null` when the note
    /// has no `kanban-plugin` frontmatter.
    KanbanBoard {
        /// The note.
        id: FileId,
    },
    /// One edit of a note's Kanban board. The core makes the text edits on the note's Yjs
    /// document like any local edit: sessions on the note receive them, and sync and undo
    /// see a normal change. Reply `kanbanBoard`: the board after the edit.
    ///
    /// Fails with `invalid`/`notABoard` for a note that is not a board, `invalid`/
    /// `badBoardEdit` for an operation that does not fit the board, and `conflict`/
    /// `boardChanged` when `rev` is not the note's current revision.
    KanbanEdit {
        /// The note.
        id: FileId,
        /// The `rev` of the board the operation was made against.
        rev: String,
        /// The operation.
        op: KanbanOp,
    },

    /// A note's properties with their types (row P5-05). Reply `noteProperties`.
    Properties {
        /// The note.
        id: FileId,
    },
    /// One edit of a note's properties. Only the frontmatter lines the edit needs change, made
    /// on the note's Yjs document like any local edit. Reply `noteProperties`: the properties
    /// after the edit.
    ///
    /// Fails with `invalid`/`badPropertyEdit` when the operation does not fit the note.
    PropertyEdit {
        /// The note.
        id: FileId,
        /// The operation.
        op: PropertyOp,
    },

    // Review of agent edits (P3-09, docs/design/agent-tools.md).
    /// Proposes an edit of a note, with the checks of the agent's `vault_propose_edit` tool.
    /// The agent loop calls the core directly, not through this request; it is for the app's
    /// own tools and tests. The note is not changed until `acceptEdit`. Reply `proposedEdit`.
    ///
    /// Fails with `invalid` (`editNotFound`, `editAmbiguous`, `editOverlap`, `editNoChange`,
    /// `editTooLarge`) for edits that do not fit the note, and `denied`/`tooManyProposals`
    /// past the caps.
    ProposeEdit {
        /// The note.
        id: FileId,
        /// The replacements, the text to append and the summary.
        request: EditRequest,
    },
    /// Proposes a new note, with the checks of the agent's `vault_create_note` tool. The note
    /// is created when the proposal is accepted (`acceptEdit`), in one transaction with the
    /// proposal's new state. Reply `proposedEdit`, with `change` `create` and no hunks.
    ///
    /// Fails with `denied`/`outOfReach` for a hidden path, `invalid`/`notANote` for a path
    /// that is not `.md`, `invalid`/`editTooLarge`, `alreadyExists` or `invalid`/`nameCollision`
    /// when the path is taken now, and `denied`/`tooManyProposals` past the cap.
    ProposeCreate {
        /// Where the note goes.
        path: VaultPath,
        /// Its text.
        text: String,
        /// The model's own words about the change.
        summary: Option<String>,
    },
    /// Proposes moving a note, with the checks of the agent's `vault_move_note` tool. The
    /// note is moved when the proposal is accepted, with the links to it rewritten as the
    /// app's own move does. Reply `proposedEdit`, with `change` `move` and no hunks.
    ///
    /// Fails as `proposeCreate` does, and `notFound` for a note that is not there.
    ProposeMove {
        /// The note.
        id: FileId,
        /// Where it goes.
        to: VaultPath,
        /// The model's own words about the change.
        summary: Option<String>,
    },
    /// One proposed edit, with its stale hunks worked out against the note as it is. Reply
    /// `proposedEdit`.
    Proposal {
        /// The proposal.
        id: ProposalId,
    },
    /// The proposed edits of one note or of the whole vault, oldest first, closed ones
    /// included until they are pruned. Reply `proposedEdits`.
    Proposals {
        /// The note; `null` for the whole vault.
        file: Option<FileId>,
    },
    /// Accepts a proposal. For an edit, hunks of it into the note: the ones in `hunks`, or
    /// every open one when `hunks` is `null`. A create or a move has the one decision, hunk 0:
    /// `null` or `[0]` accepts it; when its path is taken, or the note is no longer where the
    /// move was proposed from, the request fails with `conflict`/`proposalStale` and nothing
    /// is written. All or nothing: when the note changed where a chosen hunk
    /// applies, nothing is written and the request fails with `conflict`/`proposalStale`,
    /// the stale hunks' indexes in `detail`. The text is written as an edit by the agent,
    /// accepted by the user: sessions on the note receive it with origin `agent`. Hunks
    /// already closed are skipped; an index out of range is `invalid`/`badMessage`. Reply
    /// `proposedEdit`, the proposal after the accept.
    AcceptEdit {
        /// The proposal.
        id: ProposalId,
        /// The hunk indexes to accept; `null` for every open hunk.
        hunks: Option<Vec<u32>>,
    },
    /// Rejects every open hunk and closes the proposal. The note is not touched. Reply
    /// `proposedEdit`.
    RejectEdit {
        /// The proposal.
        id: ProposalId,
    },

    // The editor's link queries (P1-06c).
    /// Where link targets written in a note point, and which part of the target note a
    /// heading or block link names. Reply `resolvedTargets`, one per target, in order.
    ResolveLinks {
        /// The note the links are written in; the rules prefer its own folder.
        from: FileId,
        /// The targets, as parsed from the text.
        targets: Vec<LinkTarget>,
    },
    /// What to offer after `[[`: notes, aliases, headings or block ids. Reply
    /// `linkSuggestions`, best first.
    SuggestLinks {
        /// The note being written.
        from: FileId,
        /// The text typed since `[[`: a name, `name#heading`, `name#^block` or `#heading`.
        query: String,
        /// Most entries to return (200 at most).
        limit: u32,
    },

    // Documents.
    /// Opens a document session. Reply `docSnapshot`; `doc` messages for the session
    /// follow it.
    OpenDoc {
        /// The note.
        id: FileId,
    },
    /// A Yjs v1 update made by this session's editor. Reply `unit`.
    ApplyUpdate {
        /// The session.
        session: SessionId,
        /// The history the update was made against.
        lineage: LineageId,
        /// The update.
        #[serde(with = "serde_bytes")]
        #[cfg_attr(feature = "ts", ts(type = "Uint8Array"))]
        update: Vec<u8>,
    },
    /// Reply `unit`.
    CloseDoc {
        /// The session.
        session: SessionId,
    },

    // Events.
    /// Reply `subscribed`; `event` messages for the subscription follow it.
    Subscribe,
    /// Reply `unit`.
    Unsubscribe {
        /// The subscription.
        sub: SubscriptionId,
    },
}

/// One row of the request catalogue: what `docs/design/worker-protocol.md` says about a
/// request type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestSpec {
    /// The request's `type` tag.
    pub type_name: &'static str,
    /// The `type` tag of the [`Reply`] a successful request gets.
    pub reply_type: &'static str,
    /// Where it is answered and what happens to it on a new epoch.
    pub class: RequestClass,
    /// Whether it is on boundary B, the editor-host subset: the document requests and the
    /// read-only queries the editor needs while rendering.
    pub editor_host: bool,
}

impl RequestSpec {
    const fn new(
        type_name: &'static str,
        reply_type: &'static str,
        class: RequestClass,
        editor_host: bool,
    ) -> Self {
        Self {
            type_name,
            reply_type,
            class,
            editor_host,
        }
    }
}

use RequestClass::{Local, Read, Session, Write};

impl Request {
    /// Every request type, in declaration order. The generated TypeScript's `REQUESTS`
    /// table is written from it, and two-stage parsing uses it to tell an unknown request
    /// (`unsupported`/`unknownRequest`) from a malformed one (`invalid`/`badMessage`).
    /// The tests check it against [`Request::spec`] for one request of every variant.
    pub const CATALOGUE: &'static [RequestSpec] = &[
        RequestSpec::new("listVaults", "vaultList", Local, false),
        RequestSpec::new("createVault", "vaultSummary", Local, false),
        RequestSpec::new("deleteVault", "unit", Local, false),
        RequestSpec::new("openVault", "vaultInfo", Session, false),
        RequestSpec::new("closeVault", "unit", Session, false),
        RequestSpec::new("vaultInfo", "vaultInfo", Read, false),
        RequestSpec::new("list", "dirListing", Read, false),
        RequestSpec::new("entry", "fileEntry", Read, true),
        RequestSpec::new("idForPath", "maybeFileId", Read, true),
        RequestSpec::new("listFiles", "fileList", Read, false),
        RequestSpec::new("readText", "text", Read, true),
        RequestSpec::new("readBytes", "bytes", Read, false),
        RequestSpec::new("readFileRange", "bytes", Read, false),
        RequestSpec::new("readFiles", "fileBatch", Read, false),
        RequestSpec::new("createNote", "fileEntry", Write, false),
        RequestSpec::new("writeFile", "fileEntry", Write, false),
        RequestSpec::new("writeFileBegin", "upload", Write, false),
        RequestSpec::new("writeFileChunk", "unit", Write, false),
        RequestSpec::new("writeFileCommit", "fileEntry", Write, false),
        RequestSpec::new("writeFileAbort", "unit", Write, false),
        RequestSpec::new("rename", "fileEntry", Write, false),
        RequestSpec::new("delete", "unit", Write, false),
        RequestSpec::new("createFolder", "unit", Write, false),
        RequestSpec::new("renameFolder", "unit", Write, false),
        RequestSpec::new("deleteFolder", "unit", Write, false),
        RequestSpec::new("metadata", "noteMetadata", Read, true),
        RequestSpec::new("parseMarkdown", "noteMetadata", Local, false),
        RequestSpec::new("backlinks", "linkRefs", Read, false),
        RequestSpec::new("outgoingLinks", "linkRefs", Read, false),
        RequestSpec::new("unresolvedLinks", "linkRefs", Read, false),
        RequestSpec::new("unlinkedMentions", "mentions", Read, false),
        RequestSpec::new("tags", "tagCounts", Read, false),
        RequestSpec::new("filesWithTag", "fileRefs", Read, false),
        RequestSpec::new("aliases", "aliasRefs", Read, false),
        RequestSpec::new("outline", "headings", Read, false),
        RequestSpec::new("tasks", "taskRefs", Read, false),
        RequestSpec::new("taskRows", "taskRows", Read, false),
        RequestSpec::new("taskSetStatus", "taskRows", Write, false),
        RequestSpec::new("search", "searchHits", Read, false),
        RequestSpec::new("query", "queryResult", Read, false),
        RequestSpec::new("graph", "graph", Read, false),
        RequestSpec::new("kanbanBoard", "kanbanBoard", Read, false),
        RequestSpec::new("kanbanEdit", "kanbanBoard", Write, false),
        RequestSpec::new("properties", "noteProperties", Read, false),
        RequestSpec::new("propertyEdit", "noteProperties", Write, false),
        RequestSpec::new("proposeEdit", "proposedEdit", Write, false),
        RequestSpec::new("proposeCreate", "proposedEdit", Write, false),
        RequestSpec::new("proposeMove", "proposedEdit", Write, false),
        RequestSpec::new("proposal", "proposedEdit", Read, false),
        RequestSpec::new("proposals", "proposedEdits", Read, false),
        RequestSpec::new("acceptEdit", "proposedEdit", Write, false),
        RequestSpec::new("rejectEdit", "proposedEdit", Write, false),
        RequestSpec::new("resolveLinks", "resolvedTargets", Read, true),
        RequestSpec::new("suggestLinks", "linkSuggestions", Read, true),
        RequestSpec::new("openDoc", "docSnapshot", Session, true),
        RequestSpec::new("applyUpdate", "unit", Session, true),
        RequestSpec::new("closeDoc", "unit", Session, true),
        RequestSpec::new("subscribe", "subscribed", Session, false),
        RequestSpec::new("unsubscribe", "unit", Session, false),
    ];

    /// This request's row of the catalogue. One exhaustive match, so a new variant cannot
    /// be added without its row.
    #[must_use]
    pub fn spec(&self) -> RequestSpec {
        match self {
            Self::ListVaults => RequestSpec::new("listVaults", "vaultList", Local, false),
            Self::CreateVault { .. } => {
                RequestSpec::new("createVault", "vaultSummary", Local, false)
            }
            Self::DeleteVault { .. } => RequestSpec::new("deleteVault", "unit", Local, false),
            Self::OpenVault { .. } => RequestSpec::new("openVault", "vaultInfo", Session, false),
            Self::CloseVault => RequestSpec::new("closeVault", "unit", Session, false),
            Self::VaultInfo => RequestSpec::new("vaultInfo", "vaultInfo", Read, false),
            Self::List { .. } => RequestSpec::new("list", "dirListing", Read, false),
            Self::Entry { .. } => RequestSpec::new("entry", "fileEntry", Read, true),
            Self::IdForPath { .. } => RequestSpec::new("idForPath", "maybeFileId", Read, true),
            Self::ListFiles { .. } => RequestSpec::new("listFiles", "fileList", Read, false),
            Self::ReadText { .. } => RequestSpec::new("readText", "text", Read, true),
            Self::ReadBytes { .. } => RequestSpec::new("readBytes", "bytes", Read, false),
            Self::ReadFileRange { .. } => RequestSpec::new("readFileRange", "bytes", Read, false),
            Self::ReadFiles { .. } => RequestSpec::new("readFiles", "fileBatch", Read, false),
            Self::CreateNote { .. } => RequestSpec::new("createNote", "fileEntry", Write, false),
            Self::WriteFile { .. } => RequestSpec::new("writeFile", "fileEntry", Write, false),
            Self::WriteFileBegin { .. } => {
                RequestSpec::new("writeFileBegin", "upload", Write, false)
            }
            Self::WriteFileChunk { .. } => RequestSpec::new("writeFileChunk", "unit", Write, false),
            Self::WriteFileCommit { .. } => {
                RequestSpec::new("writeFileCommit", "fileEntry", Write, false)
            }
            Self::WriteFileAbort { .. } => RequestSpec::new("writeFileAbort", "unit", Write, false),
            Self::Rename { .. } => RequestSpec::new("rename", "fileEntry", Write, false),
            Self::Delete { .. } => RequestSpec::new("delete", "unit", Write, false),
            Self::CreateFolder { .. } => RequestSpec::new("createFolder", "unit", Write, false),
            Self::RenameFolder { .. } => RequestSpec::new("renameFolder", "unit", Write, false),
            Self::DeleteFolder { .. } => RequestSpec::new("deleteFolder", "unit", Write, false),
            Self::Metadata { .. } => RequestSpec::new("metadata", "noteMetadata", Read, true),
            Self::ParseMarkdown { .. } => {
                RequestSpec::new("parseMarkdown", "noteMetadata", Local, false)
            }
            Self::Backlinks { .. } => RequestSpec::new("backlinks", "linkRefs", Read, false),
            Self::OutgoingLinks { .. } => {
                RequestSpec::new("outgoingLinks", "linkRefs", Read, false)
            }
            Self::UnresolvedLinks { .. } => {
                RequestSpec::new("unresolvedLinks", "linkRefs", Read, false)
            }
            Self::UnlinkedMentions { .. } => {
                RequestSpec::new("unlinkedMentions", "mentions", Read, false)
            }
            Self::Tags => RequestSpec::new("tags", "tagCounts", Read, false),
            Self::FilesWithTag { .. } => RequestSpec::new("filesWithTag", "fileRefs", Read, false),
            Self::Aliases { .. } => RequestSpec::new("aliases", "aliasRefs", Read, false),
            Self::Outline { .. } => RequestSpec::new("outline", "headings", Read, false),
            Self::Tasks { .. } => RequestSpec::new("tasks", "taskRefs", Read, false),
            Self::TaskRows => RequestSpec::new("taskRows", "taskRows", Read, false),
            Self::TaskSetStatus { .. } => {
                RequestSpec::new("taskSetStatus", "taskRows", Write, false)
            }
            Self::Search { .. } => RequestSpec::new("search", "searchHits", Read, false),
            Self::Query { .. } => RequestSpec::new("query", "queryResult", Read, false),
            Self::Graph { .. } => RequestSpec::new("graph", "graph", Read, false),
            Self::KanbanBoard { .. } => RequestSpec::new("kanbanBoard", "kanbanBoard", Read, false),
            Self::KanbanEdit { .. } => RequestSpec::new("kanbanEdit", "kanbanBoard", Write, false),
            Self::Properties { .. } => {
                RequestSpec::new("properties", "noteProperties", Read, false)
            }
            Self::PropertyEdit { .. } => {
                RequestSpec::new("propertyEdit", "noteProperties", Write, false)
            }
            Self::ProposeEdit { .. } => {
                RequestSpec::new("proposeEdit", "proposedEdit", Write, false)
            }
            Self::ProposeCreate { .. } => {
                RequestSpec::new("proposeCreate", "proposedEdit", Write, false)
            }
            Self::ProposeMove { .. } => {
                RequestSpec::new("proposeMove", "proposedEdit", Write, false)
            }
            Self::Proposal { .. } => RequestSpec::new("proposal", "proposedEdit", Read, false),
            Self::Proposals { .. } => RequestSpec::new("proposals", "proposedEdits", Read, false),
            Self::AcceptEdit { .. } => RequestSpec::new("acceptEdit", "proposedEdit", Write, false),
            Self::RejectEdit { .. } => RequestSpec::new("rejectEdit", "proposedEdit", Write, false),
            Self::ResolveLinks { .. } => {
                RequestSpec::new("resolveLinks", "resolvedTargets", Read, true)
            }
            Self::SuggestLinks { .. } => {
                RequestSpec::new("suggestLinks", "linkSuggestions", Read, true)
            }
            Self::OpenDoc { .. } => RequestSpec::new("openDoc", "docSnapshot", Session, true),
            Self::ApplyUpdate { .. } => RequestSpec::new("applyUpdate", "unit", Session, true),
            Self::CloseDoc { .. } => RequestSpec::new("closeDoc", "unit", Session, true),
            Self::Subscribe => RequestSpec::new("subscribe", "subscribed", Session, false),
            Self::Unsubscribe { .. } => RequestSpec::new("unsubscribe", "unit", Session, false),
        }
    }

    /// The request's `type` tag.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        self.spec().type_name
    }

    /// The `type` tag of the [`Reply`] a successful request gets.
    #[must_use]
    pub fn reply_type(&self) -> &'static str {
        self.spec().reply_type
    }

    /// Where the request is answered and what happens to it on a new epoch.
    #[must_use]
    pub fn class(&self) -> RequestClass {
        self.spec().class
    }

    /// Whether the request is on boundary B, the editor-host subset.
    #[must_use]
    pub fn on_editor_host(&self) -> bool {
        self.spec().editor_host
    }

    /// Whether `type_name` is a request type this version knows.
    #[must_use]
    pub fn is_known_type(type_name: &str) -> bool {
        Self::CATALOGUE
            .iter()
            .any(|spec| spec.type_name == type_name)
    }
}

/// The value of a successful request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum Reply {
    /// Done; nothing to return.
    Unit,
    /// The vaults on this device.
    VaultList {
        /// In the order they were last opened, most recent first.
        value: Vec<VaultSummary>,
    },
    /// One vault in the registry.
    VaultSummary {
        /// The vault.
        value: VaultSummary,
    },
    /// The open vault.
    VaultInfo {
        /// The vault.
        value: VaultInfo,
    },
    /// One level of a folder.
    DirListing {
        /// The listing.
        value: DirListing,
    },
    /// One tracked file.
    FileEntry {
        /// The file.
        value: FileEntry,
    },
    /// The id at a path, if a tracked file is there.
    MaybeFileId {
        /// The id.
        value: Option<FileId>,
    },
    /// Files in storage, tracked or not.
    FileList {
        /// The files.
        value: FileList,
    },
    /// A note's text.
    Text {
        /// The text.
        value: String,
    },
    /// Bytes.
    Bytes {
        /// The bytes.
        #[serde(with = "serde_bytes")]
        #[cfg_attr(feature = "ts", ts(type = "Uint8Array"))]
        value: Vec<u8>,
    },
    /// The files of a `readFiles`, packed.
    FileBatch {
        /// The batch.
        value: FileBatch,
    },
    /// A started upload.
    Upload {
        /// Its id, for the chunks and the commit.
        value: UploadId,
    },
    /// A note's metadata.
    NoteMetadata {
        /// The metadata, boxed because it is far larger than every other reply.
        value: Box<NoteMetadata>,
    },
    /// Links, with what each resolves to.
    LinkRefs {
        /// The links.
        value: Vec<LinkRef>,
    },
    /// Mentions of a note's name or alias in other notes.
    Mentions {
        /// The mentions.
        value: Vec<Mention>,
    },
    /// Tags with their counts.
    TagCounts {
        /// The tags.
        value: Vec<TagCount>,
    },
    /// Files.
    FileRefs {
        /// The files.
        value: Vec<FileRef>,
    },
    /// Aliases and the notes that have them.
    AliasRefs {
        /// The aliases.
        value: Vec<AliasRef>,
    },
    /// A note's headings.
    Headings {
        /// The headings.
        value: Vec<Heading>,
    },
    /// Tasks and the notes they are in.
    TaskRefs {
        /// The tasks.
        value: Vec<TaskRef>,
    },
    /// Search hits, best first.
    SearchHits {
        /// The hits.
        value: Vec<SearchHit>,
    },
    /// What a query found, or what is wrong with it.
    QueryResult {
        /// The hits, or the errors.
        value: QueryReply,
    },
    /// The vault graph.
    Graph {
        /// The graph.
        value: VaultGraph,
    },
    /// Tasks with their fields.
    TaskRows {
        /// The tasks.
        value: Vec<TaskRow>,
    },
    /// A Kanban board; `null` for a note that is not one.
    KanbanBoard {
        /// The board.
        value: Option<KanbanBoard>,
    },
    /// A note's properties.
    NoteProperties {
        /// The properties.
        value: NoteProperties,
    },
    /// A proposed edit.
    ProposedEdit {
        /// The proposal.
        value: ProposedEdit,
    },
    /// Proposed edits, oldest first.
    ProposedEdits {
        /// The proposals.
        value: Vec<ProposedEdit>,
    },
    /// Where link targets point.
    ResolvedTargets {
        /// One per target asked about, in order.
        value: Vec<ResolvedTarget>,
    },
    /// Entries for the list after `[[`.
    LinkSuggestions {
        /// The entries.
        value: Vec<LinkSuggestion>,
    },
    /// An opened document session.
    DocSnapshot {
        /// The whole state.
        value: DocSnapshot,
    },
    /// A new subscription.
    Subscribed {
        /// Its id.
        value: SubscriptionId,
    },
}

impl Reply {
    /// The reply's `type` tag.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::VaultList { .. } => "vaultList",
            Self::VaultSummary { .. } => "vaultSummary",
            Self::VaultInfo { .. } => "vaultInfo",
            Self::DirListing { .. } => "dirListing",
            Self::FileEntry { .. } => "fileEntry",
            Self::MaybeFileId { .. } => "maybeFileId",
            Self::FileList { .. } => "fileList",
            Self::Text { .. } => "text",
            Self::Bytes { .. } => "bytes",
            Self::FileBatch { .. } => "fileBatch",
            Self::Upload { .. } => "upload",
            Self::NoteMetadata { .. } => "noteMetadata",
            Self::LinkRefs { .. } => "linkRefs",
            Self::Mentions { .. } => "mentions",
            Self::TagCounts { .. } => "tagCounts",
            Self::FileRefs { .. } => "fileRefs",
            Self::AliasRefs { .. } => "aliasRefs",
            Self::Headings { .. } => "headings",
            Self::TaskRefs { .. } => "taskRefs",
            Self::TaskRows { .. } => "taskRows",
            Self::SearchHits { .. } => "searchHits",
            Self::QueryResult { .. } => "queryResult",
            Self::Graph { .. } => "graph",
            Self::KanbanBoard { .. } => "kanbanBoard",
            Self::NoteProperties { .. } => "noteProperties",
            Self::ProposedEdit { .. } => "proposedEdit",
            Self::ProposedEdits { .. } => "proposedEdits",
            Self::ResolvedTargets { .. } => "resolvedTargets",
            Self::LinkSuggestions { .. } => "linkSuggestions",
            Self::DocSnapshot { .. } => "docSnapshot",
            Self::Subscribed { .. } => "subscribed",
        }
    }
}

/// One vault in the registry. `name` is not safe in an error report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VaultSummary {
    /// The vault's local id.
    pub vault_id: VaultId,
    /// Its display name.
    pub name: String,
    /// When it was created on this device.
    pub created_at: Timestamp,
    /// When it was last opened on this device; `null` if never.
    pub last_opened_at: Option<Timestamp>,
}

/// Files in storage, the reply to `ListFiles`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FileList {
    /// Files and folders, in path order.
    pub entries: Vec<ListedFile>,
}

/// One entry of a [`FileList`]. It has no `FileId`: untracked files are listed too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ListedFile {
    /// Where it is.
    pub path: VaultPath,
    /// File, folder or other.
    pub kind: EntryKind,
    /// Size in bytes (≤ 2^53); 0 for folders.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub size: u64,
    /// Last modified, as storage reports it.
    pub modified: Timestamp,
}

/// The most bytes (by the sum of the reads' `len`) one `readFiles` serves: one range of an
/// export (2 MB), so the core's Wasm heap bound in storage.md holds (P5-09g).
pub const READ_FILES_MAX_BYTES: u32 = 2 * 1024 * 1024;

/// The most reads one `readFiles` serves.
pub const READ_FILES_MAX_COUNT: usize = 512;

/// One read of a [`Request::ReadFiles`]: what a `readFileRange` asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FileRead {
    /// The file.
    pub path: VaultPath,
    /// Where to start, in bytes (≤ 2^53).
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub offset: u64,
    /// How many bytes at most.
    pub len: u32,
}

/// The reply to `ReadFiles`: one result for each read served, in order, and the bytes of the
/// successful ones, one after another in one buffer. Fewer results than reads means the rest
/// did not fit the caps: ask for them again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FileBatch {
    /// One for each read served.
    pub results: Vec<FileReadResult>,
    /// The bytes read, in the order of `results`; a failed read has none.
    #[serde(with = "serde_bytes")]
    #[cfg_attr(feature = "ts", ts(type = "Uint8Array"))]
    pub bytes: Vec<u8>,
}

/// How one read of a [`FileBatch`] went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FileReadResult {
    /// How many bytes this read took from `bytes`; shorter than asked at the end of the
    /// file, 0 past it or on a failure.
    pub len: u32,
    /// Why it failed, as `readFileRange` would have; `null` when it did not.
    pub error: Option<CoreError>,
}

/// Between tabs' workers on the `BroadcastChannel`
/// `robsidian-v<PROTOCOL_VERSION>-vault-<VaultId>` (boundary T).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum TabMessage {
    /// Follower to leader: a new client. The leader answers with `leader`.
    Hello {
        /// The follower's client.
        client: ClientId,
        /// Its [`PROTOCOL_VERSION`].
        protocol_version: u32,
    },
    /// Follower to leader: one message of the follower's UI.
    Forward {
        /// From whom.
        client: ClientId,
        /// The message (never `hello`).
        message: ClientMessage,
    },
    /// Follower to leader: the client is leaving; drop its sessions and subscriptions.
    Bye {
        /// The client.
        client: ClientId,
    },
    /// Leader to all: who leads, in which epoch. Sent when a leader starts and in answer
    /// to every `hello`.
    Leader {
        /// The leader's epoch.
        epoch: Epoch,
        /// The leader's [`PROTOCOL_VERSION`].
        protocol_version: u32,
        /// The leader's core version, for the follower's `ready`.
        core_version: String,
    },
    /// Leader to one follower: a message for that follower's UI. Other followers drop it.
    Deliver {
        /// The client.
        to: ClientId,
        /// The message.
        message: ServerMessage,
    },
}

/// On the version-free control channel `robsidian-control-<VaultId>`. Its shape never
/// changes, so tabs of every version can read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum ControlMessage {
    /// A leader of this version runs in this epoch.
    Leader {
        /// Its [`PROTOCOL_VERSION`].
        protocol_version: u32,
        /// Its epoch.
        epoch: Epoch,
    },
    /// A tab of this newer version is waiting: older tabs reload.
    Newer {
        /// Its [`PROTOCOL_VERSION`].
        protocol_version: u32,
    },
}
