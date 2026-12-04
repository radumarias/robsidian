//! Errors as they cross a boundary: [`ErrorKind`], [`ErrorCode`] and [`CoreError`].

use core::fmt;

use serde::{Deserialize, Serialize};

use super::{FileId, VaultPath};

/// The kind of an error. A client treats a kind it does not know as `internal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum ErrorKind {
    /// The file, folder, session, subscription or vault does not exist.
    NotFound,
    /// Something is already at that path.
    AlreadyExists,
    /// The input was malformed.
    Invalid,
    /// The target changed meanwhile; refetch before trying again.
    Conflict,
    /// Not supported by this build, backend or protocol version.
    Unsupported,
    /// Not allowed: a read-only vault, or access lost.
    Denied,
    /// The vault is not open.
    Closed,
    /// The vault is open in another process, or (on the web) in another tab for a request
    /// that needs it closed.
    Busy,
    /// The leader changed while the request was in flight (web only).
    Interrupted,
    /// The request was cancelled before it took effect.
    Cancelled,
    /// Storage failed.
    Storage,
    /// Stored data is damaged.
    Corrupt,
    /// A bug. Also what an unknown kind deserializes to.
    #[serde(other)]
    Internal,
}

/// The closed set of error codes, always present. The UI translates on kind and code. A
/// client treats a code it does not know as `other`.
///
/// | Kind | Codes |
/// |---|---|
/// | `notFound` | `file`, `folder`, `session`, `subscription`, `vault`, `upload`, `proposal` |
/// | `alreadyExists` | `file`, `folder`, `vault` |
/// | `invalid` | `pathEmpty`, `pathSegment`, `pathNotUtf8`, `idMalformed`, `notANote`, `updateMalformed`, `badMessage`, `vaultMismatch`, `notADirectory`, `isADirectory`, `notEmpty`, `pathRejected`, `nameTooLong`, `nameCollision`, `notABoard`, `badBoardEdit`, `badPropertyEdit`, `editNotFound`, `editAmbiguous`, `editOverlap`, `editNoChange`, `editTooLarge`, `keyReused` |
/// | `conflict` | `changedInStorage`, `lineageChanged`, `boardChanged`, `taskChanged`, `proposalStale`, `conflictCopy`, `collisionRenamed`, `resurrected`, `massDeleteHeld` |
/// | `unsupported` | `unknownRequest`, `capability`, `protocolVersion` |
/// | `denied` | `readOnlyVault`, `permissionLost`, `permissionDenied`, `notEditable`, `outOfReach`, `tooManyProposals` |
/// | `closed` | `vaultClosed` |
/// | `busy` | `vaultInUse` |
/// | `interrupted` | `leaderChanged` |
/// | `cancelled` | `cancelled` |
/// | `storage` | `io`, `quotaExceeded`, `noSpace`, `locked` |
/// | `corrupt` | `yjsUpdate`, `pathMap`, `stateStore` |
/// | `internal` | `bug`, `panic`, `other` |
///
/// `conflictCopy`, `collisionRenamed`, `resurrected` and `massDeleteHeld` only ride on a
/// `Warning` event: no request fails with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
#[allow(missing_docs, reason = "the table above documents every code")]
pub enum ErrorCode {
    // notFound, alreadyExists
    File,
    Folder,
    Session,
    Subscription,
    Vault,
    /// `notFound` only: an upload id that is unknown in this epoch.
    Upload,
    /// `notFound` only: a proposed edit that does not exist (any more).
    Proposal,
    // invalid
    PathEmpty,
    PathSegment,
    PathNotUtf8,
    IdMalformed,
    NotANote,
    UpdateMalformed,
    BadMessage,
    VaultMismatch,
    NotADirectory,
    IsADirectory,
    NotEmpty,
    PathRejected,
    NameTooLong,
    NameCollision,
    /// The note has no `kanban-plugin` frontmatter (P5-04b).
    NotABoard,
    /// A board operation names a lane or card that is not there, or has empty text.
    BadBoardEdit,
    /// A property edit does not fit the note: the frontmatter is not valid YAML or too
    /// unusual to edit safely, a name is missing or taken, or a value has no form in the type
    /// (P5-05).
    BadPropertyEdit,
    /// An agent edit's old text is empty or not in the note. The edit's index is in
    /// `detail`.
    EditNotFound,
    /// An agent edit's old text is in the note more than once.
    EditAmbiguous,
    /// Two of an agent's edits change the same text.
    EditOverlap,
    /// An agent's edits leave the note as it is.
    EditNoChange,
    /// An agent's edit, or the note it edits, is over a size limit.
    EditTooLarge,
    /// A tool call's idempotency key came again with other arguments.
    KeyReused,
    // conflict
    ChangedInStorage,
    LineageChanged,
    /// A board edit was made against a revision the note has moved on from.
    BoardChanged,
    /// A task edit found no such task on its line: the note changed since the row was read.
    TaskChanged,
    /// A proposed edit cannot be accepted: the note changed where it applies. The stale
    /// hunks' indexes are in `detail`.
    ProposalStale,
    /// A file's text could not be merged and was kept as a conflict copy (a warning).
    ConflictCopy,
    /// Two entries clashed and one was renamed (a warning).
    CollisionRenamed,
    /// An edit past a delete brought a note back, or a change of an attachment's bytes made
    /// at the same time as its delete brought it back (a warning).
    Resurrected,
    /// The scan held back trashing many vanished files (a warning).
    MassDeleteHeld,
    // unsupported
    UnknownRequest,
    /// Also what P0-03b's skeleton returns for logic a later row adds.
    Capability,
    ProtocolVersion,
    // denied
    ReadOnlyVault,
    PermissionLost,
    PermissionDenied,
    /// A note held as bytes, or whose file is not UTF-8 any more.
    NotEditable,
    /// A path agent tools may not reach: one with a segment that starts with `.`.
    OutOfReach,
    /// Too many proposed edits wait for the user, in the vault or for one note.
    TooManyProposals,
    // closed, busy, interrupted, cancelled
    VaultClosed,
    VaultInUse,
    LeaderChanged,
    Cancelled,
    // storage
    Io,
    QuotaExceeded,
    NoSpace,
    Locked,
    // corrupt
    YjsUpdate,
    PathMap,
    StateStore,
    // internal
    Bug,
    Panic,
    /// Also what an unknown code deserializes to.
    #[serde(other)]
    Other,
}

impl ErrorCode {
    /// The code as it is serialized, such as `"pathEmpty"`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Session => "session",
            Self::Subscription => "subscription",
            Self::Vault => "vault",
            Self::Upload => "upload",
            Self::Proposal => "proposal",
            Self::PathEmpty => "pathEmpty",
            Self::PathSegment => "pathSegment",
            Self::PathNotUtf8 => "pathNotUtf8",
            Self::IdMalformed => "idMalformed",
            Self::NotANote => "notANote",
            Self::UpdateMalformed => "updateMalformed",
            Self::BadMessage => "badMessage",
            Self::VaultMismatch => "vaultMismatch",
            Self::NotADirectory => "notADirectory",
            Self::IsADirectory => "isADirectory",
            Self::NotEmpty => "notEmpty",
            Self::PathRejected => "pathRejected",
            Self::NameTooLong => "nameTooLong",
            Self::NameCollision => "nameCollision",
            Self::NotABoard => "notABoard",
            Self::BadBoardEdit => "badBoardEdit",
            Self::BadPropertyEdit => "badPropertyEdit",
            Self::EditNotFound => "editNotFound",
            Self::EditAmbiguous => "editAmbiguous",
            Self::EditOverlap => "editOverlap",
            Self::EditNoChange => "editNoChange",
            Self::EditTooLarge => "editTooLarge",
            Self::KeyReused => "keyReused",
            Self::ChangedInStorage => "changedInStorage",
            Self::LineageChanged => "lineageChanged",
            Self::BoardChanged => "boardChanged",
            Self::TaskChanged => "taskChanged",
            Self::ProposalStale => "proposalStale",
            Self::ConflictCopy => "conflictCopy",
            Self::CollisionRenamed => "collisionRenamed",
            Self::Resurrected => "resurrected",
            Self::MassDeleteHeld => "massDeleteHeld",
            Self::UnknownRequest => "unknownRequest",
            Self::Capability => "capability",
            Self::ProtocolVersion => "protocolVersion",
            Self::ReadOnlyVault => "readOnlyVault",
            Self::PermissionLost => "permissionLost",
            Self::PermissionDenied => "permissionDenied",
            Self::NotEditable => "notEditable",
            Self::OutOfReach => "outOfReach",
            Self::TooManyProposals => "tooManyProposals",
            Self::VaultClosed => "vaultClosed",
            Self::VaultInUse => "vaultInUse",
            Self::LeaderChanged => "leaderChanged",
            Self::Cancelled => "cancelled",
            Self::Io => "io",
            Self::QuotaExceeded => "quotaExceeded",
            Self::NoSpace => "noSpace",
            Self::Locked => "locked",
            Self::YjsUpdate => "yjsUpdate",
            Self::PathMap => "pathMap",
            Self::StateStore => "stateStore",
            Self::Bug => "bug",
            Self::Panic => "panic",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The fields every [`CoreError`] variant carries, borrowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreErrorFields<'a> {
    /// Safe in an error report.
    pub code: ErrorCode,
    /// `Display` of the `Error`, in English. Safe in an error report.
    pub message: &'a str,
    /// Whether trying again may succeed. Safe in an error report.
    pub retryable: bool,
    /// Not safe in an error report.
    pub file_id: Option<FileId>,
    /// Not safe in an error report.
    pub path: Option<&'a VaultPath>,
    /// The source chain as text, for a local developer log. Not safe in an error report.
    pub detail: Option<&'a str>,
}

macro_rules! core_error {
    ($($(#[$doc:meta])* $variant:ident),* $(,)?) => {
        /// An [`Error`](crate::Error) as it crosses a boundary: one variant per
        /// [`ErrorKind`], tagged `kind`, each with the same six fields.
        ///
        /// | Field | Safe in an error report |
        /// |---|---|
        /// | `kind` (tag), `code`, `message`, `retryable` | yes |
        /// | `fileId`, `path`, `detail` | no |
        #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
        #[cfg_attr(feature = "ts", derive(ts_rs::TS))]
        #[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
        #[non_exhaustive]
        pub enum CoreError {
            $(
                $(#[$doc])*
                #[error("{message}")]
                $variant {
                    /// The code; the UI translates on kind and code.
                    code: ErrorCode,
                    /// `Display` of the `Error`, in English.
                    message: String,
                    /// Whether trying again may succeed.
                    retryable: bool,
                    /// The file the error is about. Not safe in an error report.
                    file_id: Option<FileId>,
                    /// The path the error is about. Not safe in an error report.
                    path: Option<VaultPath>,
                    /// The source chain as text. Not safe in an error report.
                    detail: Option<String>,
                },
            )*
        }

        impl CoreError {
            /// The variant's kind.
            #[must_use]
            pub fn kind(&self) -> ErrorKind {
                match self {
                    $(Self::$variant { .. } => ErrorKind::$variant,)*
                }
            }

            /// The fields every variant carries.
            #[must_use]
            pub fn fields(&self) -> CoreErrorFields<'_> {
                match self {
                    $(Self::$variant { code, message, retryable, file_id, path, detail } => {
                        CoreErrorFields {
                            code: *code,
                            message,
                            retryable: *retryable,
                            file_id: *file_id,
                            path: path.as_ref(),
                            detail: detail.as_deref(),
                        }
                    })*
                }
            }

            /// Builds the variant for `kind`.
            #[must_use]
            pub fn new(
                kind: ErrorKind,
                code: ErrorCode,
                message: String,
                retryable: bool,
                file_id: Option<FileId>,
                path: Option<VaultPath>,
                detail: Option<String>,
            ) -> Self {
                match kind {
                    $(ErrorKind::$variant => Self::$variant {
                        code, message, retryable, file_id, path, detail,
                    },)*
                }
            }
        }
    };
}

core_error! {
    /// See [`ErrorKind::NotFound`].
    NotFound,
    /// See [`ErrorKind::AlreadyExists`].
    AlreadyExists,
    /// See [`ErrorKind::Invalid`].
    Invalid,
    /// See [`ErrorKind::Conflict`].
    Conflict,
    /// See [`ErrorKind::Unsupported`].
    Unsupported,
    /// See [`ErrorKind::Denied`].
    Denied,
    /// See [`ErrorKind::Closed`].
    Closed,
    /// See [`ErrorKind::Busy`].
    Busy,
    /// See [`ErrorKind::Interrupted`].
    Interrupted,
    /// See [`ErrorKind::Cancelled`].
    Cancelled,
    /// See [`ErrorKind::Storage`].
    Storage,
    /// See [`ErrorKind::Corrupt`].
    Corrupt,
    /// See [`ErrorKind::Internal`].
    Internal,
}
