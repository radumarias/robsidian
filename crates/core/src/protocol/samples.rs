//! One value of every protocol message variant, for round-trip tests here and in the
//! facades (`core-wasm` runs them through `serde-wasm-bindgen`). Feature `test-util`.
//!
//! Every list covers every variant of its enum; the tests in this crate check that against
//! [`Request::CATALOGUE`] and the reply types the requests name.

#![allow(
    clippy::missing_panics_doc,
    reason = "fixed sample values that always parse"
)]

use crate::api::{
    AliasRef, ClientId, ClientMessage, ControlMessage, CoreError, DeleteMode, DirListing, DocEvent,
    DocSnapshot, EditHunk, EditRequest, EntryKind, Epoch, ErrorCode, ErrorKind, Event, FileBatch,
    FileEntry, FileId, FileKind, FileList, FileRead, FileReadResult, FileRef, Fragment, GraphEdge,
    GraphNode, GraphNodeKind, GraphOptions, HunkState, KanbanBoard, KanbanCard, KanbanLane,
    KanbanOp, LineageId, LinkKind, LinkOrigin, LinkRef, LinkSuggestion, LinkTarget, ListedFile,
    Mention, NoteProperties, Origin, Outcome, PROTOCOL_VERSION, PropertyEntry, PropertyKind,
    PropertyOp, ProposalId, ProposedChange, ProposedEdit, QueryError, QueryErrorKind, QueryOrder,
    QueryReply, QueryRequest, RenameOptions, Reply, Request, RequestId, Resolution, ResolvedTarget,
    Role, SearchHit, ServerMessage, SessionId, Snippet, SnippetMark, Span, StorageCaps,
    StorageSpec, SubscriptionId, SuggestionKind, TabMessage, TagCount, TaskRef, TaskRow, TextEdit,
    Timestamp, UploadId, VaultGraph, VaultId, VaultInfo, VaultOptions, VaultPath, VaultState,
    VaultSummary,
};
use crate::markdown::{NoteMetadata, PropertyValue, StatusType, parse_note, parse_task_text};

/// A note that fills every part of [`NoteMetadata`]: properties of every value kind
/// (a nested map, a list, an integer, a fraction, a boolean, a null, a date), tags, links,
/// an embed, a property link, headings, a block id, a callout and tasks.
pub const NOTE: &str = "---\n\
title: Sample\n\
aliases: [Example]\n\
tags: [alpha, beta/gamma]\n\
count: 3\n\
ratio: 2.5\n\
done: true\n\
empty:\n\
when: 2026-12-02\n\
related: \"[[Other note|Other]]\"\n\
nested:\n  key: value\n  list: [1, 2]\n\
---\n\
# Heading with ünïcode 日本\n\
\n\
Text with #tag and [[Target#Section|shown]] and [md](Some%20file.md).\n\
\n\
![[image.png|100x50]]\n\
\n\
A line with a block id. ^block-1\n\
\n\
> [!warning]- Careful\n\
> Inside the callout.\n\
\n\
- [ ] open task\n\
  - [x] done subtask\n\
- [/] in progress\n";

/// A file id.
#[must_use]
pub fn file_id() -> FileId {
    FileId::parse("0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44").expect("canonical")
}

/// A proposal id.
#[must_use]
pub fn proposal_id() -> ProposalId {
    ProposalId::parse("6f1c0b9f-6a2e-4d0e-9a51-2c7f3e8b1d44").expect("canonical")
}

/// A proposed edit with an open hunk and an accepted one.
#[must_use]
pub fn proposed_edit() -> ProposedEdit {
    ProposedEdit {
        id: proposal_id(),
        file_id: file_id(),
        path: path("Plan.md"),
        created: timestamp(),
        summary: Some("Make it today".to_owned()),
        hunks: vec![
            EditHunk {
                index: 0,
                line: 2,
                start: 9,
                end: 17,
                removed: "call Ana".to_owned(),
                inserted: "call Ana today".to_owned(),
                lead: "- [ ] ".to_owned(),
                trail: String::new(),
                state: HunkState::Open,
            },
            EditHunk {
                index: 1,
                line: 4,
                start: 40,
                end: 40,
                removed: String::new(),
                inserted: "Done.\n".to_owned(),
                lead: String::new(),
                trail: "Notes go here.".to_owned(),
                state: HunkState::Accepted,
            },
        ],
        closed: false,
        change: ProposedChange::Edit,
    }
}

/// A proposed new note, waiting.
#[must_use]
pub fn proposed_create() -> ProposedEdit {
    ProposedEdit {
        id: proposal_id(),
        file_id: other_file_id(),
        path: path("Ideas/New.md"),
        created: timestamp(),
        summary: None,
        hunks: Vec::new(),
        closed: false,
        change: ProposedChange::Create {
            text: "# New\n".to_owned(),
            state: HunkState::Open,
        },
    }
}

/// A proposed move, found stale.
#[must_use]
pub fn proposed_move() -> ProposedEdit {
    ProposedEdit {
        id: proposal_id(),
        file_id: file_id(),
        path: path("Plan.md"),
        created: timestamp(),
        summary: Some("Archive it".to_owned()),
        hunks: Vec::new(),
        closed: false,
        change: ProposedChange::Move {
            from: path("Plan.md"),
            to: path("Archive/Plan.md"),
            state: HunkState::Stale,
        },
    }
}

/// A second file id.
#[must_use]
pub fn other_file_id() -> FileId {
    FileId::parse("9d2c4e1a-3b5f-4a7c-8e9d-0f1a2b3c4d5e").expect("canonical")
}

/// A vault id.
#[must_use]
pub fn vault_id() -> VaultId {
    VaultId::parse("5f0c1d2e-3a4b-4c5d-8e6f-7a8b9c0d1e2f").expect("canonical")
}

/// A lineage id.
#[must_use]
pub fn lineage_id() -> LineageId {
    LineageId::parse("1a2b3c4d-5e6f-4a7b-9c8d-0e1f2a3b4c5d").expect("canonical")
}

/// An epoch.
#[must_use]
pub fn epoch() -> Epoch {
    Epoch::parse("0123456789abcdef").expect("hex")
}

/// A client id.
#[must_use]
pub fn client_id() -> ClientId {
    ClientId::parse("00112233445566778899aabbccddeeff").expect("hex")
}

/// A path with characters outside ASCII.
#[must_use]
pub fn path(s: &str) -> VaultPath {
    VaultPath::new(s).expect("valid path")
}

/// Bytes that are not valid UTF-8 and include 0 and 255.
#[must_use]
pub fn bytes() -> Vec<u8> {
    vec![0, 1, 2, 127, 128, 254, 255]
}

/// A timestamp.
#[must_use]
pub fn timestamp() -> Timestamp {
    Timestamp::from_millis(1_764_633_600_000)
}

/// The parsed [`NOTE`].
#[must_use]
pub fn note_metadata() -> NoteMetadata {
    parse_note(NOTE)
}

/// A file entry.
#[must_use]
pub fn file_entry() -> FileEntry {
    FileEntry {
        id: file_id(),
        path: path("Notes/Café 日本.md"),
        kind: FileKind::Note,
        size: 9_007_199_254_740_991,
        modified: timestamp(),
    }
}

/// A resolved link, a property link and an unresolved link.
#[must_use]
pub fn link_refs() -> Vec<LinkRef> {
    let target = |path: &str| LinkTarget {
        path: path.to_owned(),
        heading: Some("Section".to_owned()),
        block: None,
    };
    let link = LinkRef {
        from: other_file_id(),
        from_path: path("Notes/Café 日本.md"),
        origin: LinkOrigin::Link,
        syntax: LinkKind::Wiki,
        target: target("Target"),
        alias: Some("shown".to_owned()),
        property: None,
        to: Some(file_id()),
        to_path: Some(path("Target.md")),
        span: Some(Span {
            start: 12,
            end: 36,
            line: 3,
        }),
    };
    vec![
        link.clone(),
        LinkRef {
            origin: LinkOrigin::Property,
            property: Some("related".to_owned()),
            span: None,
            ..link.clone()
        },
        LinkRef {
            origin: LinkOrigin::Embed,
            syntax: LinkKind::Markdown,
            to: None,
            to_path: None,
            ..link
        },
    ]
}

/// A snippet with one mark.
#[must_use]
pub fn snippet() -> Snippet {
    Snippet {
        text: "…a plan inside".to_owned(),
        marks: vec![SnippetMark { start: 3, end: 7 }],
    }
}

/// A mention.
#[must_use]
pub fn mention() -> Mention {
    Mention {
        id: file_id(),
        path: path("Daily/2026-12-01.md"),
        name: "Plan".to_owned(),
        span: Span {
            start: 10,
            end: 14,
            line: 2,
        },
        context: snippet(),
    }
}

/// A document snapshot.
#[must_use]
pub fn doc_snapshot() -> DocSnapshot {
    DocSnapshot {
        session: SessionId(7),
        file_id: file_id(),
        lineage: lineage_id(),
        update: bytes(),
        state_vector: vec![1, 0],
    }
}

/// A vault summary.
#[must_use]
pub fn vault_summary() -> VaultSummary {
    VaultSummary {
        vault_id: vault_id(),
        name: "Work".to_owned(),
        created_at: timestamp(),
        last_opened_at: None,
    }
}

/// An error with every optional field set.
#[must_use]
pub fn core_error() -> CoreError {
    CoreError::new(
        ErrorKind::NotFound,
        ErrorCode::File,
        "not found (file)".to_owned(),
        false,
        Some(file_id()),
        Some(path("Missing.md")),
        Some("detail".to_owned()),
    )
}

/// One request of every variant, in [`Request::CATALOGUE`] order.
#[must_use]
#[allow(clippy::too_many_lines, reason = "one entry per request")]
pub fn requests() -> Vec<Request> {
    let rename = RenameOptions { update_links: true };
    vec![
        Request::ListVaults,
        Request::CreateVault {
            name: "Work".to_owned(),
        },
        Request::DeleteVault {
            vault_id: vault_id(),
        },
        Request::OpenVault {
            spec: StorageSpec::Browser {
                vault_id: vault_id(),
            },
            options: VaultOptions::default(),
        },
        Request::CloseVault,
        Request::VaultInfo,
        Request::List { dir: None },
        Request::Entry { id: file_id() },
        Request::IdForPath {
            path: path("Notes/a.md"),
        },
        Request::ListFiles {
            dir: Some(path(".obsidian")),
            recursive: true,
        },
        Request::ReadText { id: file_id() },
        Request::ReadBytes { id: file_id() },
        Request::ReadFileRange {
            path: path("Media/video.mp4"),
            offset: 4_194_304,
            len: 4_194_304,
        },
        Request::ReadFiles {
            reads: vec![
                FileRead {
                    path: path("Notes/a.md"),
                    offset: 0,
                    len: 1_025,
                },
                FileRead {
                    path: path(".obsidian/app.json"),
                    offset: 0,
                    len: 4_097,
                },
            ],
        },
        Request::CreateNote {
            path: path("New.md"),
            text: "# New\n".to_owned(),
        },
        Request::WriteFile {
            path: path("Media/image.png"),
            bytes: bytes(),
            overwrite: false,
            modified: Some(timestamp()),
        },
        Request::WriteFileBegin {
            path: path("Media/video.mp4"),
            overwrite: true,
            modified: None,
        },
        Request::WriteFileChunk {
            upload: UploadId(1),
            bytes: bytes(),
        },
        Request::WriteFileCommit {
            upload: UploadId(1),
        },
        Request::WriteFileAbort {
            upload: UploadId(2),
        },
        Request::Rename {
            id: file_id(),
            to: path("Moved.md"),
            options: rename,
        },
        Request::Delete {
            id: file_id(),
            mode: DeleteMode::Trash,
        },
        Request::CreateFolder {
            path: path("Folder"),
        },
        Request::RenameFolder {
            from: path("Folder"),
            to: path("Other folder"),
            options: RenameOptions::default(),
        },
        Request::DeleteFolder {
            path: path("Other folder"),
            mode: DeleteMode::Permanent,
        },
        Request::Metadata { id: file_id() },
        Request::ParseMarkdown {
            text: NOTE.to_owned(),
        },
        Request::Backlinks { id: file_id() },
        Request::OutgoingLinks { id: file_id() },
        Request::UnresolvedLinks { id: None },
        Request::UnlinkedMentions { id: file_id() },
        Request::Tags,
        Request::FilesWithTag {
            tag: "#project/alpha".to_owned(),
        },
        Request::Aliases {
            id: Some(file_id()),
        },
        Request::Outline { id: file_id() },
        Request::Tasks { id: None },
        Request::TaskRows,
        Request::TaskSetStatus {
            id: file_id(),
            line: 4,
            text: "call Ana 📅 2026-12-10".to_owned(),
            status: 'x',
        },
        Request::Search {
            query: "\"to do\" 会議".to_owned(),
            limit: 50,
        },
        Request::Query {
            request: QueryRequest {
                query: "tag:#meeting -line:(/v\\d+/ OR \"to do\")".to_owned(),
                match_case: true,
                order: QueryOrder::Path,
                limit: 50,
            },
        },
        Request::Graph {
            options: GraphOptions {
                tag: Some("#project".to_owned()),
                ..GraphOptions::default()
            },
        },
        Request::KanbanBoard { id: file_id() },
        Request::KanbanEdit {
            id: file_id(),
            rev: "0a1b2c3d4e5f".to_owned(),
            op: KanbanOp::MoveCard {
                from_lane: 0,
                from_card: 1,
                to_lane: 2,
                to_card: 0,
            },
        },
        Request::Properties { id: file_id() },
        Request::PropertyEdit {
            id: file_id(),
            op: PropertyOp::SetType {
                name: "due".to_owned(),
                kind: PropertyKind::Date,
            },
        },
        Request::ProposeEdit {
            id: file_id(),
            request: EditRequest {
                edits: vec![TextEdit {
                    old: "call Ana".to_owned(),
                    new: "call Ana today".to_owned(),
                }],
                append: Some("Done.".to_owned()),
                summary: Some("Make it today".to_owned()),
            },
        },
        Request::ProposeCreate {
            path: path("Ideas/New.md"),
            text: "# New\n".to_owned(),
            summary: Some("A note for the idea".to_owned()),
        },
        Request::ProposeMove {
            id: file_id(),
            to: path("Archive/Plan.md"),
            summary: None,
        },
        Request::Proposal { id: proposal_id() },
        Request::Proposals {
            file: Some(file_id()),
        },
        Request::AcceptEdit {
            id: proposal_id(),
            hunks: Some(vec![0, 2]),
        },
        Request::RejectEdit { id: proposal_id() },
        Request::ResolveLinks {
            from: file_id(),
            targets: vec![LinkTarget {
                path: "Target".to_owned(),
                heading: Some("Section".to_owned()),
                block: None,
            }],
        },
        Request::SuggestLinks {
            from: file_id(),
            query: "Caf#intro".to_owned(),
            limit: 20,
        },
        Request::OpenDoc { id: file_id() },
        Request::ApplyUpdate {
            session: SessionId(7),
            lineage: lineage_id(),
            update: bytes(),
        },
        Request::CloseDoc {
            session: SessionId(7),
        },
        Request::Subscribe,
        Request::Unsubscribe {
            sub: SubscriptionId(3),
        },
    ]
}

/// One reply of every variant.
#[must_use]
#[allow(clippy::too_many_lines, reason = "one entry per reply")]
pub fn replies() -> Vec<Reply> {
    vec![
        Reply::Unit,
        Reply::VaultList {
            value: vec![
                vault_summary(),
                VaultSummary {
                    last_opened_at: Some(timestamp()),
                    ..vault_summary()
                },
            ],
        },
        Reply::VaultSummary {
            value: vault_summary(),
        },
        Reply::VaultInfo {
            value: VaultInfo {
                vault_id: vault_id(),
                name: "Work".to_owned(),
                state: VaultState::Scanning,
                caps: StorageCaps::default(),
                read_only: false,
            },
        },
        Reply::DirListing {
            value: DirListing {
                folders: vec![path("Notes")],
                files: vec![file_entry()],
            },
        },
        Reply::FileEntry {
            value: file_entry(),
        },
        Reply::MaybeFileId { value: None },
        Reply::FileList {
            value: FileList {
                entries: vec![
                    ListedFile {
                        path: path(".obsidian"),
                        kind: EntryKind::Dir,
                        size: 0,
                        modified: timestamp(),
                    },
                    ListedFile {
                        path: path(".obsidian/app.json"),
                        kind: EntryKind::File,
                        size: 2,
                        modified: timestamp(),
                    },
                ],
            },
        },
        Reply::Text {
            value: NOTE.to_owned(),
        },
        Reply::Bytes { value: bytes() },
        Reply::FileBatch {
            value: FileBatch {
                results: vec![
                    FileReadResult {
                        len: 3,
                        error: None,
                    },
                    FileReadResult {
                        len: 0,
                        error: Some(core_error()),
                    },
                ],
                bytes: bytes(),
            },
        },
        Reply::Upload { value: UploadId(1) },
        Reply::NoteMetadata {
            value: Box::new(note_metadata()),
        },
        Reply::LinkRefs { value: link_refs() },
        Reply::Mentions {
            value: vec![mention()],
        },
        Reply::TagCounts {
            value: vec![TagCount {
                name: "project/alpha".to_owned(),
                count: 3,
                notes: 2,
            }],
        },
        Reply::FileRefs {
            value: vec![FileRef {
                id: file_id(),
                path: path("Notes/a.md"),
            }],
        },
        Reply::AliasRefs {
            value: vec![AliasRef {
                alias: "Ada".to_owned(),
                id: file_id(),
                path: path("People/Ada Lovelace.md"),
            }],
        },
        Reply::Headings {
            value: note_metadata().headings,
        },
        Reply::TaskRefs {
            value: note_metadata()
                .tasks
                .into_iter()
                .map(|task| TaskRef {
                    id: file_id(),
                    path: path("Notes/a.md"),
                    task,
                })
                .collect(),
        },
        Reply::TaskRows {
            value: note_metadata()
                .tasks
                .into_iter()
                .map(|task| TaskRow {
                    id: file_id(),
                    path: path("Notes/a.md"),
                    status_type: StatusType::of(task.status),
                    fields: parse_task_text(&task.text),
                    task,
                })
                .collect(),
        },
        Reply::SearchHits {
            value: vec![SearchHit {
                id: file_id(),
                path: path("Notes/Café 日本.md"),
                title: "Café 日本".to_owned(),
                snippet: snippet(),
            }],
        },
        Reply::QueryResult {
            value: QueryReply::Hits {
                hits: vec![SearchHit {
                    id: file_id(),
                    path: path("Notes/Café 日本.md"),
                    title: "Café 日本".to_owned(),
                    snippet: snippet(),
                }],
                truncated: true,
            },
        },
        Reply::QueryResult {
            value: QueryReply::Invalid {
                errors: vec![QueryError {
                    kind: QueryErrorKind::UnclosedQuote,
                    span: Span {
                        start: 0,
                        end: 10,
                        line: 1,
                    },
                    message: "The phrase `\"star wars` has no closing \".".to_owned(),
                }],
            },
        },
        Reply::Graph {
            value: VaultGraph {
                nodes: vec![
                    GraphNode {
                        kind: GraphNodeKind::Note,
                        id: Some(file_id()),
                        path: Some(path("Notes/a.md")),
                        label: "a".to_owned(),
                    },
                    GraphNode {
                        kind: GraphNodeKind::Unresolved,
                        id: None,
                        path: None,
                        label: "Nowhere".to_owned(),
                    },
                ],
                edges: vec![GraphEdge {
                    source: 0,
                    target: 1,
                    links: 2,
                    embeds: 1,
                }],
            },
        },
        Reply::KanbanBoard {
            value: Some(KanbanBoard {
                rev: "0a1b2c3d4e5f".to_owned(),
                lanes: vec![KanbanLane {
                    title: "Todo".to_owned(),
                    max_items: Some(3),
                    complete: false,
                    cards: vec![KanbanCard {
                        text: "Write 会議 #plan".to_owned(),
                        has_checkbox: true,
                        checked: false,
                        date: Some("2026-12-10".to_owned()),
                        time: None,
                        tags: vec!["plan".to_owned()],
                    }],
                }],
                archived: 2,
            }),
        },
        Reply::KanbanBoard { value: None },
        Reply::NoteProperties {
            value: NoteProperties {
                has_frontmatter: true,
                error: None,
                properties: vec![PropertyEntry {
                    name: "due".to_owned(),
                    kind: PropertyKind::Date,
                    value: PropertyValue::String("2026-12-10".to_owned()),
                }],
            },
        },
        Reply::ProposedEdit {
            value: proposed_edit(),
        },
        Reply::ProposedEdits {
            value: vec![proposed_edit(), proposed_create(), proposed_move()],
        },
        Reply::ResolvedTargets {
            value: vec![
                ResolvedTarget {
                    resolution: Resolution::Resolved {
                        id: file_id(),
                        path: path("Target.md"),
                        fragment: Fragment::Heading,
                    },
                    range: Some(Span {
                        start: 4,
                        end: 40,
                        line: 2,
                    }),
                },
                ResolvedTarget {
                    resolution: Resolution::Unresolved,
                    range: None,
                },
            ],
        },
        Reply::LinkSuggestions {
            value: vec![LinkSuggestion {
                kind: SuggestionKind::Heading,
                id: file_id(),
                path: path("Notes/Café 日本.md"),
                label: "Intro".to_owned(),
                insert: "Café 日本#Intro".to_owned(),
                level: Some(2),
                detail: None,
            }],
        },
        Reply::DocSnapshot {
            value: doc_snapshot(),
        },
        Reply::Subscribed {
            value: SubscriptionId(3),
        },
    ]
}

/// One event of every variant.
#[must_use]
pub fn events() -> Vec<Event> {
    vec![
        Event::VaultState {
            state: VaultState::Ready,
        },
        Event::ScanProgress { done: 1, total: 2 },
        Event::EntryCreated {
            entry: file_entry(),
            origin: Origin::Local,
        },
        Event::EntryRenamed {
            entry: file_entry(),
            from: path("Old.md"),
            origin: Origin::Disk,
        },
        Event::EntryDeleted {
            id: file_id(),
            path: path("Gone.md"),
            origin: Origin::Sync,
        },
        Event::FolderCreated {
            path: path("Folder"),
            origin: Origin::Agent,
        },
        Event::FolderRenamed {
            from: path("Folder"),
            to: path("Other"),
            origin: Origin::Local,
        },
        Event::FolderDeleted {
            path: path("Other"),
            origin: Origin::Local,
        },
        Event::FileChanged {
            id: file_id(),
            origin: Origin::Disk,
        },
        Event::FileIdReplaced {
            old: file_id(),
            new: other_file_id(),
        },
        Event::ProposalChanged {
            id: proposal_id(),
            file_id: file_id(),
        },
        Event::IndexUpdated {
            ids: vec![file_id(), other_file_id()],
            all: false,
        },
        Event::Warning {
            error: core_error(),
        },
        Event::Lagged { missed: 12 },
    ]
}

/// One message of every [`ServerMessage`] variant, with every reply, event and document
/// event inside one, and an error outcome.
#[must_use]
pub fn server_messages() -> Vec<ServerMessage> {
    let mut messages = vec![
        ServerMessage::Ready {
            protocol_version: PROTOCOL_VERSION,
            core_version: "0.0.0".to_owned(),
            epoch: epoch(),
            role: Role::Leader,
        },
        ServerMessage::Ready {
            protocol_version: PROTOCOL_VERSION,
            core_version: "0.0.0".to_owned(),
            epoch: epoch(),
            role: Role::Follower,
        },
        ServerMessage::Epoch { epoch: epoch() },
        ServerMessage::ReloadRequired {
            protocol_version: PROTOCOL_VERSION + 1,
        },
        ServerMessage::Reply {
            id: RequestId(u32::MAX),
            outcome: Outcome::Err {
                error: core_error(),
            },
        },
        ServerMessage::Doc {
            session: SessionId(7),
            event: DocEvent::Update {
                file_id: file_id(),
                update: bytes(),
                origin: Origin::Sync,
            },
        },
        ServerMessage::Doc {
            session: SessionId(7),
            event: DocEvent::Reset {
                snapshot: doc_snapshot(),
            },
        },
        ServerMessage::Fatal {
            message: "panicked at core".to_owned(),
        },
    ];
    messages.extend(
        (1..)
            .zip(replies())
            .map(|(id, value)| ServerMessage::Reply {
                id: RequestId(id),
                outcome: Outcome::Ok { value },
            }),
    );
    messages.extend(events().into_iter().map(|event| ServerMessage::Event {
        sub: SubscriptionId(3),
        event,
    }));
    messages
}

/// One message of every [`ClientMessage`] variant, with every request inside one.
#[must_use]
pub fn client_messages() -> Vec<ClientMessage> {
    let mut messages = vec![
        ClientMessage::Hello {
            protocol_version: PROTOCOL_VERSION,
        },
        ClientMessage::Cancel { id: RequestId(1) },
    ];
    messages.extend(
        (1..)
            .zip(requests())
            .map(|(id, request)| ClientMessage::Request {
                id: RequestId(id),
                request,
            }),
    );
    messages
}

/// One message of every [`TabMessage`] variant, carrying bytes both ways.
#[must_use]
pub fn tab_messages() -> Vec<TabMessage> {
    vec![
        TabMessage::Hello {
            client: client_id(),
            protocol_version: PROTOCOL_VERSION,
        },
        TabMessage::Forward {
            client: client_id(),
            message: ClientMessage::Request {
                id: RequestId(9),
                request: Request::ApplyUpdate {
                    session: SessionId(7),
                    lineage: lineage_id(),
                    update: bytes(),
                },
            },
        },
        TabMessage::Bye {
            client: client_id(),
        },
        TabMessage::Leader {
            epoch: epoch(),
            protocol_version: PROTOCOL_VERSION,
            core_version: "0.0.0".to_owned(),
        },
        TabMessage::Deliver {
            to: client_id(),
            message: ServerMessage::Reply {
                id: RequestId(9),
                outcome: Outcome::Ok {
                    value: Reply::Bytes { value: bytes() },
                },
            },
        },
    ]
}

/// One message of every [`ControlMessage`] variant.
#[must_use]
pub fn control_messages() -> Vec<ControlMessage> {
    vec![
        ControlMessage::Leader {
            protocol_version: PROTOCOL_VERSION,
            epoch: epoch(),
        },
        ControlMessage::Newer {
            protocol_version: PROTOCOL_VERSION + 1,
        },
    ]
}
