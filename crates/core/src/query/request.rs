//! The request and reply of a query (docs/design/query-language.md, "For the rows that build
//! on it", P5-01c): what the search panel, `query` blocks (P5-02) and the agent's query tool
//! (P5-08) send, and what they get back.

use serde::{Deserialize, Serialize};

use super::QueryError;
use crate::api::SearchHit;

/// A query to run on a vault's index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct QueryRequest {
    /// The query text, in Obsidian's search syntax.
    pub query: String,
    /// The panel's Match case toggle: a `match-case:` around the whole query.
    pub match_case: bool,
    /// The order of the hits.
    pub order: QueryOrder,
    /// The most hits to return; at most 500.
    pub limit: u32,
}

/// The order of a query's hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum QueryOrder {
    /// Best match first (a match in the name counts more), then by path, when the query has
    /// a full-text term to rank by; by path otherwise.
    #[default]
    Best,
    /// By path, always. Paths compare in bytes.
    Path,
}

/// What a query gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QueryReply {
    /// The query ran.
    Hits {
        /// The notes and files that match, in the order asked for, at most `limit`.
        hits: Vec<SearchHit>,
        /// The query read more note text than a query may (64 MiB, or 16 MiB of lines,
        /// sections and tasks): `hits` are the first hits, and there may be more. The same
        /// query on the same index is cut at the same place.
        truncated: bool,
    },
    /// The query does not parse, or uses what does not run yet (`block:`, `[property]`).
    Invalid {
        /// What is wrong and where, in order of position.
        errors: Vec<QueryError>,
    },
}
