//! P0-S2: a Rig agent compiled to Wasm that drives the 2B model through WebLLM.
//!
//! - [`qwen`]: rewrites Rig's OpenAI-shaped request into plain Qwen3.5 messages (WebLLM
//!   has no tool support for this model) and parses the model's text back into calls.
//!   Target-independent, tested natively.
//! - `agent` (Wasm only): the Rig transport that hands each request to WebLLM through a
//!   JS function in the same worker, the `search_notes` vault tool on `robsidian-core`,
//!   and the session the page drives: one `rig-durable` run per prompt, its event log in
//!   OPFS SQLite.

pub mod qwen;

#[cfg(target_family = "wasm")]
mod agent;
