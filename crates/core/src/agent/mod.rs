//! The on-device agent's tools (docs/design/agent-tools.md). Feature `agent`.
//!
//! A tool reads or proposes, nothing else. Tools reach the vault only through
//! [`ToolScope`], which holds the [`Vault`](crate::Vault) in a field private to
//! [`scope`]: Rust's field privacy is per module, so [`tools`] cannot reach it. The methods
//! of `ToolScope` are the full list of what a tool may do. P3-07 wraps each tool in Rig's
//! `Tool` trait.

pub mod scope;
pub mod tools;

pub use scope::{ToolCallKey, ToolError, ToolOutput, ToolScope};
pub use tools::{EditArg, ProposeEdit, ProposeEditArgs};
