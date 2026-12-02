//! Records about vaults and files.

use serde::{Deserialize, Serialize};

use super::{FileId, Timestamp, VaultId, VaultPath};

/// Which storage a vault opens on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[non_exhaustive]
pub enum StorageSpec {
    /// In memory, for tests and a scratch vault.
    Memory,
    /// The browser backend: SQLite in OPFS, one pool and one Web Lock per vault (P1-01a).
    Browser {
        /// The vault to open.
        vault_id: VaultId,
    },
    /// A real folder on a native device (P2-04).
    Folder {
        /// The folder's absolute path on the device.
        path: String,
    },
}

/// Options for opening a vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VaultOptions {
    /// Every write fails with `denied`/`readOnlyVault`.
    pub read_only: bool,
    /// How long a document must go without edits before it is written to storage.
    pub write_debounce_ms: u32,
}

impl Default for VaultOptions {
    /// Writable, with a 500 ms debounce (a starting value; P1-05a tunes it).
    fn default() -> Self {
        Self {
            read_only: false,
            write_debounce_ms: 500,
        }
    }
}

/// What a client learns about an open vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VaultInfo {
    /// The vault's local id.
    pub vault_id: VaultId,
    /// The vault's display name. Not safe in an error report. Empty until the vault
    /// registry (P1-01a) supplies names.
    pub name: String,
    /// Where the vault is in its lifecycle.
    pub state: VaultState,
    /// What the vault's storage can do.
    pub caps: StorageCaps,
    /// Whether the vault was opened read-only.
    pub read_only: bool,
}

/// A vault's lifecycle: `opening → scanning → ready → closing → closed`, with `failed`
/// reachable from `opening` and `scanning`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum VaultState {
    /// `open` has not returned.
    Opening,
    /// Reads, writes and document sessions work; index queries wait for `ready`.
    Scanning,
    /// Everything works.
    Ready,
    /// Nothing works; calls return `closed`.
    Closing,
    /// Nothing works; calls return `closed`.
    Closed,
    /// Only `info` and `close` work. A `warning` event carried the cause.
    Failed,
}

/// What a storage backend can do (the flags of `docs/design/storage.md`). Build one from
/// [`StorageCaps::default`] and set fields: the struct is `#[non_exhaustive]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a set of independent capability flags"
)]
pub struct StorageCaps {
    /// A reader, also after a crash, sees old or new bytes, never a mix.
    pub atomic_write: bool,
    /// A rename of a file or a whole folder is one step.
    pub atomic_rename: bool,
    /// A batch of operations is all or nothing.
    pub atomic_batch: bool,
    /// A change survives a kill of the process once its future resolves.
    pub durable: bool,
    /// `watch` returns a stream.
    pub watch: bool,
    /// Something other than this handle can change the files.
    pub external_writers: bool,
    /// `a.md` and `A.md` can both exist.
    pub case_sensitive: bool,
    /// The NFC and NFD spellings of a name are different files.
    pub normalization_sensitive: bool,
    /// Random access to a file works.
    pub random_access: bool,
    /// Data outlives the process.
    pub persistent: bool,
    /// Longest name of one segment, in UTF-8 bytes.
    pub max_name_bytes: u32,
    /// Longest vault-relative path, in UTF-8 bytes.
    pub max_path_bytes: u32,
}

impl Default for StorageCaps {
    /// Every flag off, names up to 255 bytes, paths up to 1,024 bytes.
    fn default() -> Self {
        Self {
            atomic_write: false,
            atomic_rename: false,
            atomic_batch: false,
            durable: false,
            watch: false,
            external_writers: false,
            case_sensitive: false,
            normalization_sensitive: false,
            random_access: false,
            persistent: false,
            max_name_bytes: 255,
            max_path_bytes: 1024,
        }
    }
}

/// What a file is to the core. Canvas files get their own kind in phase 7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum FileKind {
    /// A file whose extension is `md`, compared without case.
    Note,
    /// Every other file.
    Attachment,
}

/// One file the core tracks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    /// The file's id.
    pub id: FileId,
    /// Where it is now.
    pub path: VaultPath,
    /// Note or attachment.
    pub kind: FileKind,
    /// Size in bytes (≤ 2^53 on the web).
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub size: u64,
    /// Last modified, as storage reports it.
    pub modified: Timestamp,
}

/// One level of a folder.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DirListing {
    /// Sub-folders.
    pub folders: Vec<VaultPath>,
    /// Files.
    pub files: Vec<FileEntry>,
}

/// Options for `rename` and `rename_folder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RenameOptions {
    /// Rewrite links to the renamed files in other notes (P1-08a).
    pub update_links: bool,
}

/// How `delete` and `delete_folder` remove.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum DeleteMode {
    /// Move into the vault's `.trash/` folder, as Obsidian does.
    Trash,
    /// Remove for good.
    Permanent,
}
