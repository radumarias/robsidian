//! Shared Rust core for every Robsidian client.
//!
//! Builds natively and for `wasm32-unknown-unknown`. The shape is fixed by
//! `docs/design/core-api.md`; this crate is its skeleton (row P0-03b). Methods whose logic
//! belongs to later rows return [`Error::Unsupported`] with
//! [`ErrorCode::Capability`](api::ErrorCode::Capability); none of them panics.
//!
//! | Module | Holds |
//! |---|---|
//! | [`api`] | Every type that crosses a boundary: ids, paths, records, events, [`api::CoreError`] |
//! | [`vault`] | [`Vault`], [`VaultConfig`], [`DocSession`](vault::DocSession), [`Subscription`](vault::Subscription) |
//! | [`storage`] | The [`Storage`](storage::Storage) trait, the memory and SQLite backends, the opaque [`StateStore`](storage::StateStore) |
//! | [`env`] | The host [`Env`](env::Env) trait, [`MaybeSend`](env::MaybeSend), [`BoxFuture`](env::BoxFuture) |
//! | [`error`] | [`Error`], [`Result`] and the mapping to [`api::CoreError`] |
//!
//! [`markdown`] parses one note into [`markdown::NoteMetadata`] (row P0-04).
//! [`links`] resolves wikilinks, embeds and Markdown links the way Obsidian does (row P1-03).
//! [`index`] keeps a vault's notes, links, tags, aliases, headings, tasks and full text
//! in an in-memory SQLite database (row P1-04a).
//! [`query`] parses the search language into an AST, or into errors with positions (row P5-01b).
//! [`protocol`] decodes and answers the worker protocol's messages (row P0-05a).
//! `agent` (feature `agent`) holds the agent's tools and the boundary they keep (row P3-06a),
//! and the agent loop on Rig and rig-durable (row P3-07).

#![deny(clippy::await_holding_lock, clippy::await_holding_refcell_ref)]

#[cfg(feature = "agent")]
pub mod agent;
pub mod api;
pub mod env;
pub mod error;
pub mod index;
pub mod kanban;
pub mod links;
pub mod markdown;
pub(crate) mod model;
pub mod properties;
pub mod protocol;
pub mod query;
mod sqlite_conn;
pub mod storage;
pub mod vault;

pub use error::{Error, Result};
pub use vault::{Vault, VaultConfig};

/// Returns the crate name. Used by the facades until they expose the real API.
#[must_use]
pub fn crate_name() -> &'static str {
    "robsidian-core"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_itself() {
        assert_eq!(crate_name(), "robsidian-core");
    }
}
