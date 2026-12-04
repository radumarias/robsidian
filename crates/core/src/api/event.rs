//! Vault events.

use serde::{Deserialize, Serialize};

use super::{CoreError, FileEntry, FileId, Origin, ProposalId, VaultPath, VaultState};

/// Most ids an [`Event::IndexUpdated`] lists before it says `all` instead.
pub const INDEX_UPDATED_MAX_IDS: usize = 256;

/// Something that happened in a vault, delivered to every subscription.
///
/// Events are sent after the change they describe is committed, in commit order. A
/// subscription's queue is bounded; events that do not fit are counted and replaced by
/// one [`Event::Lagged`]. Document changes are not events: they go to their session as
/// [`DocEvent`](super::DocEvent)s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum Event {
    /// The vault moved to a new state.
    VaultState {
        /// The new state.
        state: VaultState,
    },
    /// The first scan's progress.
    ScanProgress {
        /// Files scanned.
        done: u32,
        /// Files to scan.
        total: u32,
    },
    /// A file appeared.
    EntryCreated {
        /// The new file.
        entry: FileEntry,
        /// Who made it.
        origin: Origin,
    },
    /// A file moved.
    EntryRenamed {
        /// The file at its new path.
        entry: FileEntry,
        /// The old path.
        from: VaultPath,
        /// Who moved it.
        origin: Origin,
    },
    /// A file went away.
    EntryDeleted {
        /// The file's id.
        id: FileId,
        /// Its last path.
        path: VaultPath,
        /// Who removed it.
        origin: Origin,
    },
    /// A folder appeared.
    FolderCreated {
        /// The folder.
        path: VaultPath,
        /// Who made it.
        origin: Origin,
    },
    /// A folder moved, with everything under it.
    FolderRenamed {
        /// The old path.
        from: VaultPath,
        /// The new path.
        to: VaultPath,
        /// Who moved it.
        origin: Origin,
    },
    /// A folder went away, with everything under it.
    FolderDeleted {
        /// The folder.
        path: VaultPath,
        /// Who removed it.
        origin: Origin,
    },
    /// Content changed. Metadata and index rows may now differ. Coalesced.
    FileChanged {
        /// The file.
        id: FileId,
        /// Who changed it.
        origin: Origin,
    },
    /// A file's id was replaced (P1-02a). `old` keeps working through the alias table.
    FileIdReplaced {
        /// The id that was replaced.
        old: FileId,
        /// The id to use from now on.
        new: FileId,
    },
    /// A proposed edit was made, or its hunks were accepted or rejected (P3-09). The review
    /// refetches the proposal. Sent after the change is committed, once per call; a call
    /// that changes nothing sends none.
    ProposalChanged {
        /// The proposal.
        id: ProposalId,
        /// The note it edits.
        file_id: FileId,
    },
    /// The index changed for these files: their own rows, or their backlinks (P1-04a).
    IndexUpdated {
        /// At most [`INDEX_UPDATED_MAX_IDS`] ids; empty when `all` is true.
        ids: Vec<FileId>,
        /// Refetch everything.
        all: bool,
    },
    /// A background failure no request is waiting for.
    Warning {
        /// What failed.
        error: CoreError,
    },
    /// This many events were dropped. Refetch what is on screen.
    Lagged {
        /// How many.
        missed: u32,
    },
}
