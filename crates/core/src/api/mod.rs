//! Every type that crosses a boundary (W, T, B or U in `docs/design/core-api.md`).
//!
//! The tables in the note's "What crosses a boundary" are the full list, and
//! `docs/design/core-api-types.txt` holds the names exported to TypeScript today. With
//! feature `ts` every type here derives `ts_rs::TS`, and the test
//! `tests/ts_export.rs` fails when the exported set differs from that list.
//!
//! These are also the domain types where possible, so there is no second set of transfer
//! types to keep in step. The Markdown metadata of P0-04 lives in [`crate::markdown`] and
//! is re-exported here; the worker protocol (P0-05a) is [`protocol`].

mod doc;
mod error;
mod event;
mod ids;
mod kanban;
mod path;
mod properties;
mod proposal;
pub mod protocol;
mod query;
mod records;

pub use doc::{Bytes, DocEvent, DocSnapshot, Origin};
pub use error::{CoreError, CoreErrorFields, ErrorCode, ErrorKind};
pub use event::{Event, INDEX_UPDATED_MAX_IDS};
pub use ids::{
    ClientId, Epoch, FileId, LineageId, ProposalId, RequestId, SessionId, SubscriptionId,
    Timestamp, UploadId, VaultId,
};
pub use kanban::{KanbanBoard, KanbanCard, KanbanLane, KanbanOp};
pub(crate) use path::fold;
pub use path::{PathKey, PathWarning, VaultPath};
pub use properties::{NoteProperties, PropertyEntry, PropertyKind, PropertyOp};
pub use proposal::{EditHunk, EditRequest, HunkState, ProposedChange, ProposedEdit, TextEdit};
pub use protocol::{
    ClientMessage, ControlMessage, FileBatch, FileList, FileRead, FileReadResult, ListedFile,
    Outcome, PROTOCOL_VERSION, READ_FILES_MAX_BYTES, READ_FILES_MAX_COUNT, Reply, Request,
    RequestClass, RequestSpec, Role, ServerMessage, TabMessage, VaultSummary,
};
pub use query::{
    AliasRef, FileRef, GraphEdge, GraphNode, GraphNodeKind, GraphOptions, LinkRef, Mention,
    Outline, SearchHit, Snippet, SnippetMark, TagCount, TaskRef, TaskRow, VaultGraph,
};
pub use records::{
    DeleteMode, DirListing, FileEntry, FileKind, RenameOptions, StorageCaps, StorageSpec,
    VaultInfo, VaultOptions, VaultState,
};

pub use crate::links::{
    Fragment, LinkOrigin, LinkSuggestion, Resolution, ResolvedTarget, SuggestionKind,
};
pub use crate::markdown::{
    BlockId, Callout, Fold, Frontmatter, Heading, Link, LinkKind, LinkTarget, NoteMetadata,
    PropertyLink, PropertyValue, Span, StatusType, Tag, Task, TaskFields,
};
pub use crate::query::{QueryError, QueryErrorKind, QueryOrder, QueryReply, QueryRequest};
pub use crate::storage::EntryKind;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tagged_shapes_match_the_note() {
        let origin = serde_json::to_value(Origin::Agent).unwrap();
        assert_eq!(origin, serde_json::json!({ "type": "agent" }));

        let spec = serde_json::to_value(StorageSpec::Memory).unwrap();
        assert_eq!(spec, serde_json::json!({ "type": "memory" }));

        let event = Event::ScanProgress { done: 1, total: 2 };
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            serde_json::json!({ "type": "scanProgress", "done": 1, "total": 2 })
        );

        let options = serde_json::to_value(VaultOptions::default()).unwrap();
        assert_eq!(
            options,
            serde_json::json!({ "readOnly": false, "writeDebounceMs": 500 })
        );
        assert_eq!(
            serde_json::to_value(VaultState::Ready).unwrap(),
            serde_json::json!("ready")
        );
    }

    #[test]
    fn doc_events_round_trip() {
        let file_id = FileId::parse("0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44").unwrap();
        let event = DocEvent::Update {
            file_id,
            update: vec![1, 2, 3],
            origin: Origin::Sync,
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "update",
                "fileId": "0b9f6a2e-6f1c-4d0e-9a51-2c7f3e8b1d44",
                "update": [1, 2, 3],
                "origin": { "type": "sync" },
            })
        );
        assert_eq!(serde_json::from_value::<DocEvent>(json).unwrap(), event);
    }

    #[test]
    fn unknown_codes_and_kinds_fall_back() {
        assert_eq!(
            serde_json::from_str::<ErrorCode>("\"fromTheFuture\"").unwrap(),
            ErrorCode::Other
        );
        assert_eq!(
            serde_json::from_str::<ErrorKind>("\"fromTheFuture\"").unwrap(),
            ErrorKind::Internal
        );
        assert_eq!(
            serde_json::to_value(ErrorCode::ChangedInStorage).unwrap(),
            serde_json::json!(ErrorCode::ChangedInStorage.as_str())
        );
    }
}
