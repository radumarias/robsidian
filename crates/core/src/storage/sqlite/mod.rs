//! The SQLite stores: [`SqliteStorage`] (a file table: the browser backend), the
//! [`StateStore`] and [`SqliteVault`], which puts both in one database.
//!
//! Every target builds this module. Natively a database is in memory or in a file, which
//! tests the schema and the colocated transaction without a browser; on Wasm it is in OPFS
//! through the sahpool VFS ([`SqliteVault::open_browser`]).

mod db;
mod files;
mod state;

#[cfg(target_family = "wasm")]
mod browser;

pub use files::SqliteStorage;
pub use state::{SqliteVault, StateStore};

/// Content is stored in chunks of this many bytes. A note is usually one row.
pub const CHUNK_BYTES: usize = 256 * 1024;

/// The newest schema version this core knows, kept in `PRAGMA user_version`. A core
/// refuses a database whose version is newer than its own. Version 1 is the `fs_` schema;
/// version 2 adds the document model's tables, version 3 the link-rewrite journal and
/// version 4 the agent's proposed edits (`vault::persist::MIGRATIONS`), which the vault
/// runs through `StateStore::migrate` when it opens.
pub const SCHEMA_VERSION: i64 = 4;

/// The version a new database starts at: the `fs_` schema only.
pub(crate) const FS_SCHEMA_VERSION: i64 = 1;
