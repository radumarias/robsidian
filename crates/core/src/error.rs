//! The core's one error type, and how it becomes a [`CoreError`] at a boundary.
//!
//! `Display` holds only fixed text and the code, never a path, a title, note text, an id
//! or a key. `Debug` is safe only as far as its parts are: [`VaultPath`] redacts itself,
//! but a `source` may hold anything, so neither `Debug` of an `Error` nor
//! [`CoreError`]'s `detail` goes into an error report.

use crate::api::{CoreError, ErrorCode, ErrorKind, FileId, SessionId, VaultPath};
use crate::storage::{StorageError, StorageErrorKind};

/// `Result` with [`Error`] by default.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// A boxed error source. Always `Send + Sync`: `dyn Error + MaybeSend` is not a valid
/// trait object, so a JS error becomes a string where the Wasm backend catches it.
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Everything that can go wrong in the core.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The target does not exist.
    #[error("not found ({code})")]
    NotFound {
        /// The code.
        code: ErrorCode,
        /// What the error is about.
        target: Target,
    },
    /// Something is already there.
    #[error("already exists ({code})")]
    AlreadyExists {
        /// The code.
        code: ErrorCode,
        /// What the error is about.
        target: Target,
    },
    /// The input was malformed.
    #[error("invalid input ({code})")]
    Invalid {
        /// The code.
        code: ErrorCode,
        /// What the error is about.
        target: Target,
    },
    /// The target changed meanwhile. Not retryable: the caller must refetch first.
    #[error("changed meanwhile ({code})")]
    Conflict {
        /// The code.
        code: ErrorCode,
        /// What the error is about.
        target: Target,
    },
    /// Not supported by this build, backend or protocol version.
    #[error("not supported ({code})")]
    Unsupported {
        /// The code.
        code: ErrorCode,
    },
    /// Not allowed.
    #[error("not allowed ({code})")]
    Denied {
        /// The code.
        code: ErrorCode,
        /// What the error is about.
        target: Target,
    },
    /// The vault is not open.
    #[error("the vault is not open")]
    Closed,
    /// The vault is open in another process, or (on the web, for `DeleteVault`) in
    /// another tab.
    #[error("the vault is open elsewhere")]
    Busy,
    /// The leader changed with the request in flight; it may or may not have happened.
    /// Web only.
    #[error("interrupted ({code})")]
    Interrupted {
        /// The code.
        code: ErrorCode,
    },
    /// Cancelled before it took effect.
    #[error("cancelled")]
    Cancelled,
    /// Storage failed.
    #[error("storage failed ({code})")]
    Storage {
        /// The code.
        code: ErrorCode,
        /// What the error is about.
        target: Target,
        /// The cause.
        #[source]
        source: Option<BoxError>,
    },
    /// Stored data is damaged.
    #[error("data is damaged ({code})")]
    Corrupt {
        /// The code.
        code: ErrorCode,
        /// What the error is about.
        target: Target,
        /// The cause.
        #[source]
        source: Option<BoxError>,
    },
    /// A bug.
    #[error("internal error ({code})")]
    Internal {
        /// The code.
        code: ErrorCode,
        /// The cause.
        #[source]
        source: Option<BoxError>,
    },
}

/// What an [`Error`] is about. Its ids and paths are not safe in an error report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Target {
    /// Nothing in particular.
    #[default]
    None,
    /// A file.
    File(FileId),
    /// A path.
    Path(VaultPath),
    /// A document session.
    Session(SessionId),
    /// Positions in a list the caller sent: the edits of an agent tool call, or the hunks
    /// of a proposal. They cross as `detail`, as numbers joined by commas, and are safe in
    /// an error report.
    Indexes(Vec<u32>),
}

impl Error {
    /// What the skeleton returns where a later row adds the logic.
    pub(crate) fn not_yet() -> Self {
        Self::Unsupported {
            code: ErrorCode::Capability,
        }
    }

    /// The error's kind.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::NotFound { .. } => ErrorKind::NotFound,
            Self::AlreadyExists { .. } => ErrorKind::AlreadyExists,
            Self::Invalid { .. } => ErrorKind::Invalid,
            Self::Conflict { .. } => ErrorKind::Conflict,
            Self::Unsupported { .. } => ErrorKind::Unsupported,
            Self::Denied { .. } => ErrorKind::Denied,
            Self::Closed => ErrorKind::Closed,
            Self::Busy => ErrorKind::Busy,
            Self::Interrupted { .. } => ErrorKind::Interrupted,
            Self::Cancelled => ErrorKind::Cancelled,
            Self::Storage { .. } => ErrorKind::Storage,
            Self::Corrupt { .. } => ErrorKind::Corrupt,
            Self::Internal { .. } => ErrorKind::Internal,
        }
    }

    /// The error's code.
    #[must_use]
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::NotFound { code, .. }
            | Self::AlreadyExists { code, .. }
            | Self::Invalid { code, .. }
            | Self::Conflict { code, .. }
            | Self::Unsupported { code }
            | Self::Denied { code, .. }
            | Self::Interrupted { code }
            | Self::Storage { code, .. }
            | Self::Corrupt { code, .. }
            | Self::Internal { code, .. } => *code,
            Self::Closed => ErrorCode::VaultClosed,
            Self::Busy => ErrorCode::VaultInUse,
            Self::Cancelled => ErrorCode::Cancelled,
        }
    }

    /// What the error is about.
    #[must_use]
    pub fn target(&self) -> &Target {
        match self {
            Self::NotFound { target, .. }
            | Self::AlreadyExists { target, .. }
            | Self::Invalid { target, .. }
            | Self::Conflict { target, .. }
            | Self::Denied { target, .. }
            | Self::Storage { target, .. }
            | Self::Corrupt { target, .. } => target,
            _ => &Target::None,
        }
    }

    /// Whether trying again may succeed: `busy`, `interrupted` (after refetching), and
    /// `storage` with `io` or `locked`.
    #[must_use]
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Busy | Self::Interrupted { .. } => true,
            Self::Storage { code, .. } => matches!(code, ErrorCode::Io | ErrorCode::Locked),
            _ => false,
        }
    }
}

impl From<&Error> for CoreError {
    fn from(error: &Error) -> Self {
        let (file_id, path) = match error.target() {
            Target::File(id) => (Some(*id), None),
            Target::Path(path) => (None, Some(path.clone())),
            Target::None | Target::Session(_) | Target::Indexes(_) => (None, None),
        };
        let mut detail = Vec::new();
        if let Target::Indexes(indexes) = error.target() {
            let list: Vec<String> = indexes.iter().map(u32::to_string).collect();
            detail.push(list.join(","));
        }
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            detail.push(cause.to_string());
            source = cause.source();
        }
        CoreError::new(
            error.kind(),
            error.code(),
            error.to_string(),
            error.is_retryable(),
            file_id,
            path,
            (!detail.is_empty()).then(|| detail.join(": ")),
        )
    }
}

impl From<Error> for CoreError {
    fn from(error: Error) -> Self {
        Self::from(&error)
    }
}

/// The mapping of `docs/design/storage.md`. `target` is `None`: the caller, which knows the
/// path and the `FileId`, fills it in with [`Error::with_target`].
impl From<StorageError> for Error {
    fn from(error: StorageError) -> Self {
        use StorageErrorKind as K;
        let StorageError { kind, source } = error;
        let target = Target::None;
        let code = match kind {
            K::NotFound | K::AlreadyExists => ErrorCode::File,
            K::Conflict => ErrorCode::ChangedInStorage,
            K::NotADirectory => ErrorCode::NotADirectory,
            K::IsADirectory => ErrorCode::IsADirectory,
            K::NotEmpty => ErrorCode::NotEmpty,
            K::InvalidPath => ErrorCode::PathRejected,
            K::NameTooLong => ErrorCode::NameTooLong,
            K::PermissionDenied => ErrorCode::PermissionDenied,
            K::PermissionLost => ErrorCode::PermissionLost,
            K::ReadOnly => ErrorCode::ReadOnlyVault,
            K::QuotaExceeded => ErrorCode::QuotaExceeded,
            K::NoSpace => ErrorCode::NoSpace,
            K::Locked => ErrorCode::Locked,
            K::Busy => ErrorCode::VaultInUse,
            K::Unsupported => ErrorCode::Capability,
            K::Closed => ErrorCode::VaultClosed,
            K::Corrupt => ErrorCode::StateStore,
            _ => ErrorCode::Io,
        };
        match kind {
            K::NotFound => Self::NotFound { code, target },
            K::AlreadyExists => Self::AlreadyExists { code, target },
            K::Conflict => Self::Conflict { code, target },
            K::NotADirectory | K::IsADirectory | K::NotEmpty | K::InvalidPath | K::NameTooLong => {
                Self::Invalid { code, target }
            }
            K::PermissionDenied | K::PermissionLost | K::ReadOnly => Self::Denied { code, target },
            K::Busy => Self::Busy,
            K::Unsupported => Self::Unsupported { code },
            K::Closed => Self::Closed,
            K::Corrupt => Self::Corrupt {
                code,
                target,
                source,
            },
            _ => Self::Storage {
                code,
                target,
                source,
            },
        }
    }
}

impl Error {
    /// Sets what the error is about, where the variant has a target.
    #[must_use]
    pub fn with_target(mut self, new: Target) -> Self {
        match &mut self {
            Self::NotFound { target, .. }
            | Self::AlreadyExists { target, .. }
            | Self::Invalid { target, .. }
            | Self::Conflict { target, .. }
            | Self::Denied { target, .. }
            | Self::Storage { target, .. }
            | Self::Corrupt { target, .. } => *target = new,
            _ => {}
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_holds_no_target() {
        let path = VaultPath::new("Secret/Plan.md").unwrap();
        let error = Error::NotFound {
            code: ErrorCode::File,
            target: Target::Path(path.clone()),
        };
        assert_eq!(error.to_string(), "not found (file)");
        assert!(!format!("{error:?}").contains("Secret"));

        let core = CoreError::from(error);
        assert_eq!(core.kind(), ErrorKind::NotFound);
        assert_eq!(core.fields().path, Some(&path));
        assert_eq!(
            serde_json::to_value(&core).unwrap(),
            serde_json::json!({
                "kind": "notFound",
                "code": "file",
                "message": "not found (file)",
                "retryable": false,
                "fileId": null,
                "path": "Secret/Plan.md",
                "detail": null,
            })
        );
    }

    #[test]
    fn storage_errors_map_with_retryable_and_detail() {
        let error = Error::from(StorageError::with_source(
            StorageErrorKind::Io,
            "disk on fire",
        ));
        assert!(error.is_retryable());
        let core = CoreError::from(&error);
        assert_eq!(core.kind(), ErrorKind::Storage);
        assert_eq!(core.fields().code, ErrorCode::Io);
        assert!(core.fields().retryable);
        assert_eq!(core.fields().detail, Some("disk on fire"));

        let quota = Error::from(StorageError::new(StorageErrorKind::QuotaExceeded));
        assert!(!quota.is_retryable());
        let conflict = Error::from(StorageError::new(StorageErrorKind::Conflict));
        assert_eq!(conflict.code(), ErrorCode::ChangedInStorage);
        assert!(!conflict.is_retryable());
        let denied = Error::from(StorageError::new(StorageErrorKind::PermissionDenied));
        assert_eq!(denied.kind(), ErrorKind::Denied);
        assert_eq!(denied.code(), ErrorCode::PermissionDenied);
        assert!(Error::from(StorageError::new(StorageErrorKind::Busy)).is_retryable());
        let path = VaultPath::new("a.md").unwrap();
        let missing = Error::from(StorageError::new(StorageErrorKind::NotFound))
            .with_target(Target::Path(path.clone()));
        assert_eq!(missing.target(), &Target::Path(path));
        assert!(Error::Busy.is_retryable());
        assert_eq!(Error::Closed.code(), ErrorCode::VaultClosed);
    }

    #[test]
    fn core_error_round_trips() {
        let core = CoreError::from(Error::Interrupted {
            code: ErrorCode::LeaderChanged,
        });
        let json = serde_json::to_string(&core).unwrap();
        assert_eq!(serde_json::from_str::<CoreError>(&json).unwrap(), core);
        assert!(core.fields().retryable);
        assert_eq!(core.to_string(), "interrupted (leaderChanged)");
    }
}
