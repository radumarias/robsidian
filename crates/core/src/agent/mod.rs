//! The on-device agent's tools (docs/design/agent-tools.md). Feature `agent`.
//!
//! A tool reads or proposes, nothing else. Tools reach the vault only through
//! [`ToolScope`], which holds the [`Vault`](crate::Vault) in a field private to
//! [`scope`]: Rust's field privacy is per module, so [`tools`] cannot reach it. The methods
//! of `ToolScope` are the full list of what a tool may do. P3-07 wraps each tool in Rig's
//! `Tool` trait.

mod anchor;
pub mod change;
pub mod read;
pub mod scope;
pub mod tools;
pub mod work;

pub use change::{
    VaultCreateNote, VaultCreateNoteArgs, VaultLink, VaultLinkArgs, VaultMoveNote,
    VaultMoveNoteArgs, VaultTag, VaultTagArgs,
};
pub use read::{ReadView, VaultRead, VaultReadArgs, VaultSearch, VaultSearchArgs};
pub use scope::{ToolCallKey, ToolError, ToolOutput, ToolScope};
pub use tools::{EditArg, ProposeEdit, ProposeEditArgs, ReplayClass, ToolSpec};
pub use work::{
    BoardMoveCard, BoardMoveCardArgs, BoardRead, BoardReadArgs, TaskSetStatus, TaskSetStatusArgs,
    TasksList, TasksListArgs, VaultQuery, VaultQueryArgs,
};

/// Every tool, in the order the model is offered them. The name, the description and the
/// schema are what P3-07 gives Rig; `replay` says what a second call with one key does.
pub const TOOLS: [ToolSpec; 12] = [
    ToolSpec {
        name: VaultSearch::NAME,
        description: VaultSearch::DESCRIPTION,
        schema: VaultSearch::SCHEMA,
        replay: VaultSearch::REPLAY,
    },
    ToolSpec {
        name: VaultRead::NAME,
        description: VaultRead::DESCRIPTION,
        schema: VaultRead::SCHEMA,
        replay: VaultRead::REPLAY,
    },
    ToolSpec {
        name: ProposeEdit::NAME,
        description: ProposeEdit::DESCRIPTION,
        schema: ProposeEdit::SCHEMA,
        replay: ProposeEdit::REPLAY,
    },
    ToolSpec {
        name: VaultTag::NAME,
        description: VaultTag::DESCRIPTION,
        schema: VaultTag::SCHEMA,
        replay: VaultTag::REPLAY,
    },
    ToolSpec {
        name: VaultLink::NAME,
        description: VaultLink::DESCRIPTION,
        schema: VaultLink::SCHEMA,
        replay: VaultLink::REPLAY,
    },
    ToolSpec {
        name: VaultCreateNote::NAME,
        description: VaultCreateNote::DESCRIPTION,
        schema: VaultCreateNote::SCHEMA,
        replay: VaultCreateNote::REPLAY,
    },
    ToolSpec {
        name: VaultMoveNote::NAME,
        description: VaultMoveNote::DESCRIPTION,
        schema: VaultMoveNote::SCHEMA,
        replay: VaultMoveNote::REPLAY,
    },
    ToolSpec {
        name: TasksList::NAME,
        description: TasksList::DESCRIPTION,
        schema: TasksList::SCHEMA,
        replay: TasksList::REPLAY,
    },
    ToolSpec {
        name: BoardRead::NAME,
        description: BoardRead::DESCRIPTION,
        schema: BoardRead::SCHEMA,
        replay: BoardRead::REPLAY,
    },
    ToolSpec {
        name: VaultQuery::NAME,
        description: VaultQuery::DESCRIPTION,
        schema: VaultQuery::SCHEMA,
        replay: VaultQuery::REPLAY,
    },
    ToolSpec {
        name: TaskSetStatus::NAME,
        description: TaskSetStatus::DESCRIPTION,
        schema: TaskSetStatus::SCHEMA,
        replay: TaskSetStatus::REPLAY,
    },
    ToolSpec {
        name: BoardMoveCard::NAME,
        description: BoardMoveCard::DESCRIPTION,
        schema: BoardMoveCard::SCHEMA,
        replay: BoardMoveCard::REPLAY,
    },
];
