//! Exports the boundary types to TypeScript, checks the set against
//! `docs/design/core-api-types.txt`, and keeps `apps/web/src/core/protocol.gen.ts` current.
//! Run with `cargo test -p robsidian-core --features ts`.
//!
//! The generated file fails this test when it is stale. Regenerate it with
//! `ROBSIDIAN_UPDATE_TS=1 cargo test -p robsidian-core --features ts --test ts_export`.

#![cfg(feature = "ts")]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use robsidian_core::api::{
    AliasRef, BlockId, Callout, ClientId, ClientMessage, ControlMessage, CoreError, DeleteMode,
    DirListing, DocEvent, DocSnapshot, EditHunk, EditRequest, EntryKind, Epoch, ErrorCode,
    ErrorKind, Event, FileBatch, FileEntry, FileId, FileKind, FileList, FileRead, FileReadResult,
    FileRef, Fold, Fragment, Frontmatter, GraphEdge, GraphNode, GraphNodeKind, GraphOptions,
    Heading, HunkState, KanbanBoard, KanbanCard, KanbanLane, KanbanOp, LineageId, Link, LinkKind,
    LinkOrigin, LinkRef, LinkSuggestion, LinkTarget, ListedFile, Mention, NoteMetadata,
    NoteProperties, Origin, Outcome, PROTOCOL_VERSION, PropertyEntry, PropertyKind, PropertyLink,
    PropertyOp, PropertyValue, ProposalId, ProposedChange, ProposedEdit, QueryError,
    QueryErrorKind, QueryOrder, QueryReply, QueryRequest, RenameOptions, Reply, Request, RequestId,
    Resolution, ResolvedTarget, Role, SearchHit, ServerMessage, SessionId, Snippet, SnippetMark,
    Span, StatusType, StorageCaps, StorageSpec, SubscriptionId, SuggestionKind, TabMessage, Tag,
    TagCount, Task, TaskFields, TaskRef, TaskRow, TextEdit, Timestamp, UploadId, VaultGraph,
    VaultId, VaultInfo, VaultOptions, VaultPath, VaultState, VaultSummary,
};
use robsidian_core::markdown::{OnCompletion, Priority};
use ts_rs::{Config, TS};

const LIST: &str = include_str!("../../../docs/design/core-api-types.txt");
const GENERATED: &str = "apps/web/src/core/protocol.gen.ts";
const UPDATE_VAR: &str = "ROBSIDIAN_UPDATE_TS";

/// Every exported type, once: `export_all` writes it with its dependencies, and the
/// generated file holds its declaration. Grouped as in the type list.
macro_rules! for_each_type {
    ($callback:ident) => {
        $callback!(
            // Identifiers and scalars
            ClientId,
            Epoch,
            FileId,
            LineageId,
            ProposalId,
            RequestId,
            SessionId,
            SubscriptionId,
            Timestamp,
            UploadId,
            VaultId,
            VaultPath,
            // Vault and files
            DeleteMode,
            DirListing,
            EntryKind,
            FileEntry,
            FileKind,
            FileBatch,
            FileList,
            FileRead,
            FileReadResult,
            ListedFile,
            RenameOptions,
            StorageCaps,
            StorageSpec,
            VaultInfo,
            VaultOptions,
            VaultState,
            VaultSummary,
            // Markdown metadata
            BlockId,
            Callout,
            Fold,
            Frontmatter,
            Heading,
            Link,
            LinkKind,
            LinkTarget,
            NoteMetadata,
            PropertyLink,
            PropertyValue,
            Span,
            Tag,
            Task,
            // Index queries (P1-04b)
            AliasRef,
            FileRef,
            GraphEdge,
            GraphNode,
            GraphNodeKind,
            GraphOptions,
            LinkOrigin,
            LinkRef,
            Mention,
            SearchHit,
            Snippet,
            SnippetMark,
            TagCount,
            TaskRef,
            TaskRow,
            TaskFields,
            Priority,
            StatusType,
            OnCompletion,
            VaultGraph,
            // Kanban boards (P5-04b)
            KanbanBoard,
            KanbanCard,
            KanbanLane,
            KanbanOp,
            NoteProperties,
            PropertyEntry,
            PropertyKind,
            PropertyOp,
            // The query language (P5-01c)
            QueryError,
            QueryErrorKind,
            QueryOrder,
            QueryReply,
            QueryRequest,
            // Editor link queries (P1-06c)
            Fragment,
            LinkSuggestion,
            Resolution,
            ResolvedTarget,
            SuggestionKind,
            // Proposed edits (P3-06a)
            EditHunk,
            EditRequest,
            HunkState,
            ProposedChange,
            ProposedEdit,
            TextEdit,
            // Documents
            DocEvent,
            DocSnapshot,
            Origin,
            // Events
            Event,
            // Errors
            CoreError,
            ErrorCode,
            ErrorKind,
            // Protocol
            ClientMessage,
            ControlMessage,
            Outcome,
            Reply,
            Request,
            Role,
            ServerMessage,
            TabMessage,
        )
    };
}

fn listed() -> BTreeSet<String> {
    LIST.lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn export_roots(cfg: &Config) {
    macro_rules! export {
        ($($t:ty),* $(,)?) => {
            $(<$t as TS>::export_all(cfg).expect(stringify!($t));)*
        };
    }
    for_each_type!(export);
}

/// `(name, docs and declaration)` of every type, in `for_each_type!` order.
fn declarations(cfg: &Config) -> Vec<(String, String)> {
    macro_rules! declare {
        ($($t:ty),* $(,)?) => {
            vec![$((
                <$t as TS>::ident(cfg),
                format!("{}export {}", <$t as TS>::docs().unwrap_or_default(), <$t as TS>::decl(cfg)),
            )),*]
        };
    }
    for_each_type!(declare)
}

fn exported(dir: &Path) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .expect("read export dir")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "ts"))
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect()
}

/// The `type` tags a declaration's union lists, in order.
fn tags(decl: &str) -> Vec<String> {
    decl.split(r#""type": ""#)
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap_or_default().to_owned())
        .collect()
}

fn generated_file(cfg: &Config) -> String {
    let mut out = String::new();
    out.push_str(
        "// Generated by crates/core/tests/ts_export.rs from the types in robsidian_core::api.\n\
         // Do not edit. Regenerate with\n\
         //   ROBSIDIAN_UPDATE_TS=1 cargo test -p robsidian-core --features ts --test ts_export\n\
         // The protocol is specified in docs/design/worker-protocol.md.\n\n",
    );
    let _ = writeln!(
        out,
        "/** The worker protocol's version: see `PROTOCOL_VERSION` in the core. */\n\
         export const PROTOCOL_VERSION = {PROTOCOL_VERSION};\n"
    );
    for (_, decl) in declarations(cfg) {
        out.push_str(&decl);
        out.push_str("\n\n");
    }

    out.push_str(
        "/** Where a request is answered and what happens to it when the leader changes. */\n\
         export type RequestClass = \"local\" | \"read\" | \"write\" | \"session\";\n\n\
         /** One row of the request catalogue (`Request::CATALOGUE` in the core). */\n\
         export type RequestSpec = {\n  \
           /** The `type` of the reply a successful request gets. */\n  \
           reply: Reply[\"type\"];\n  \
           class: RequestClass;\n  \
           /** On boundary B, the editor-host subset. */\n  \
           editorHost: boolean;\n\
         };\n\n\
         /** Every request type: its reply, its class and whether it is on boundary B. */\n\
         export const REQUESTS = {\n",
    );
    for spec in Request::CATALOGUE {
        let _ = writeln!(
            out,
            "  {}: {{ reply: \"{}\", class: \"{}\", editorHost: {} }},",
            spec.type_name,
            spec.reply_type,
            spec.class.as_str(),
            spec.editor_host,
        );
    }
    out.push_str(
        "} as const satisfies Record<Request[\"type\"], RequestSpec>;\n\n\
         /** The reply a successful request of type `T` gets. */\n\
         export type ReplyFor<T extends Request[\"type\"]> = Extract<\n  \
           Reply,\n  \
           { type: (typeof REQUESTS)[T][\"reply\"] }\n\
         >;\n",
    );
    out
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/core is two levels below the root")
        .to_path_buf()
}

#[test]
fn exported_types_match_the_list() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("robsidian-core-ts");
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = Config::new().with_out_dir(&dir);
    export_roots(&cfg);

    let exported = exported(&dir);
    let listed = listed();
    let declared: BTreeSet<_> = declarations(&cfg).into_iter().map(|(n, _)| n).collect();
    let missing: Vec<_> = listed.difference(&exported).collect();
    let unlisted: Vec<_> = exported.difference(&listed).collect();
    assert!(
        missing.is_empty() && unlisted.is_empty(),
        "exported TypeScript differs from docs/design/core-api-types.txt\n\
         listed but not exported: {missing:?}\nexported but not listed: {unlisted:?}"
    );
    assert_eq!(
        declared, listed,
        "for_each_type! in this test must name every listed type"
    );
}

#[test]
fn generated_typescript_is_current() {
    let cfg = Config::new();
    let want = generated_file(&cfg);
    let path = repo_root().join(GENERATED);
    if std::env::var_os(UPDATE_VAR).is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).expect("create dir");
        std::fs::write(&path, &want).expect("write generated file");
        return;
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        have == want,
        "{GENERATED} is stale. Regenerate it with\n  \
         {UPDATE_VAR}=1 cargo test -p robsidian-core --features ts --test ts_export"
    );
}

#[test]
fn the_catalogue_matches_the_enums() {
    let cfg = Config::new();
    let requests = tags(&Request::decl(&cfg));
    let catalogue: Vec<_> = Request::CATALOGUE.iter().map(|s| s.type_name).collect();
    assert_eq!(
        requests, catalogue,
        "Request::CATALOGUE must list every variant in order"
    );

    let replies: BTreeSet<_> = tags(&Reply::decl(&cfg)).into_iter().collect();
    let named: BTreeSet<_> = Request::CATALOGUE
        .iter()
        .map(|s| s.reply_type.to_owned())
        .collect();
    assert_eq!(
        replies, named,
        "every reply type is named by a request, and only those"
    );
}

#[test]
fn shapes_follow_the_note() {
    let cfg = Config::new();
    let decl = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");

    assert!(decl(FileId::decl(&cfg)).contains("type FileId = string;"));
    assert!(decl(Timestamp::decl(&cfg)).contains("type Timestamp = number;"));
    assert!(decl(Origin::decl(&cfg)).contains(r#"{ "type": "local" }"#));
    let snapshot = decl(DocSnapshot::decl(&cfg));
    assert!(snapshot.contains("update: Uint8Array"), "{snapshot}");
    assert!(snapshot.contains("stateVector: Uint8Array"), "{snapshot}");
    let entry = decl(FileEntry::decl(&cfg));
    assert!(entry.contains("size: number"), "{entry}");
    let error = decl(CoreError::decl(&cfg));
    assert!(error.contains(r#""kind": "notFound""#), "{error}");
    assert!(error.contains("fileId: FileId | null"), "{error}");
    let caps = decl(StorageCaps::decl(&cfg));
    assert!(caps.contains("caseSensitive: boolean"), "{caps}");
    assert!(caps.contains("maxPathBytes: number"), "{caps}");

    let request = decl(Request::decl(&cfg));
    assert!(request.contains("bytes: Uint8Array"), "{request}");
    assert!(request.contains("offset: number"), "{request}");
    assert!(request.contains("modified: Timestamp | null"), "{request}");
    let reply = decl(Reply::decl(&cfg));
    assert!(reply.contains(r#"{ "type": "unit" }"#), "{reply}");
    assert!(reply.contains("value: Uint8Array"), "{reply}");
    let outcome = decl(Outcome::decl(&cfg));
    assert!(outcome.contains(r#"{ "status": "ok","#), "{outcome}");
    assert!(outcome.contains("value: Reply,"), "{outcome}");
    let property = decl(PropertyValue::decl(&cfg));
    assert!(!property.contains("bigint"), "{property}");
    let meta = decl(NoteMetadata::decl(&cfg));
    assert!(meta.contains("frontmatterTags: Array<string>"), "{meta}");
}
