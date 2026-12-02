//! Document sessions: snapshots and events. Yjs updates are format v1.

use serde::{Deserialize, Serialize};

use super::{FileId, LineageId, SessionId};

/// Raw bytes. `Uint8Array` on the worker boundaries, base64 text on the editor bridge (the
/// bridge codec does that, not a `serde` impl). Fields of this type are serialized with
/// `serde_bytes`.
pub type Bytes = Vec<u8>;

/// A document's whole state, sent when a session opens and on [`DocEvent::Reset`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DocSnapshot {
    /// The session this snapshot belongs to.
    pub session: SessionId,
    /// The file.
    pub file_id: FileId,
    /// The Yjs history this state belongs to (P1-02a).
    pub lineage: LineageId,
    /// The whole state as one v1 update.
    #[serde(with = "serde_bytes")]
    #[cfg_attr(feature = "ts", ts(type = "Uint8Array"))]
    pub update: Bytes,
    /// The core's v1 state vector.
    #[serde(with = "serde_bytes")]
    #[cfg_attr(feature = "ts", ts(type = "Uint8Array"))]
    pub state_vector: Bytes,
}

/// A change to an open document from any origin other than the session's own editor.
/// Never dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum DocEvent {
    /// A v1 update to apply.
    Update {
        /// The file.
        file_id: FileId,
        /// The update.
        #[serde(with = "serde_bytes")]
        #[cfg_attr(feature = "ts", ts(type = "Uint8Array"))]
        update: Bytes,
        /// Where every byte of it came from.
        origin: Origin,
    },
    /// Rebuild from this snapshot: the id was replaced, the lineage changed, or the core
    /// could not otherwise bring the session up to date.
    Reset {
        /// The new state.
        snapshot: DocSnapshot,
    },
}

/// Where a change came from. A tagged object, so a later row can add fields (an agent run
/// id, the device a sync change came from) without breaking clients.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "type", rename_all = "camelCase")]
#[non_exhaustive]
pub enum Origin {
    /// This app, by the user.
    Local,
    /// A change made to the file outside the app.
    Disk,
    /// Another device, through sync.
    Sync,
    /// The on-device agent.
    Agent,
}
