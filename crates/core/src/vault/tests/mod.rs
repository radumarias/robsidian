//! The document model's example tests (docs/design/document-model-impl-plan.md, Tests).
//! Each example the note tags `[P1-02b]` has a test with its number in its name.

#![cfg_attr(
    target_family = "wasm",
    allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
)]
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

#[cfg(all(feature = "agent", not(target_family = "wasm")))]
mod agent_loop;
mod agent_tools;
mod attachments;
mod deletes;
mod extra;
mod index;
mod join;
mod kanban;
mod mend;
mod outside;
mod path_map;
mod properties;
#[cfg(feature = "agent")]
mod proposals;
mod random;
mod relink;
#[cfg(not(target_family = "wasm"))]
mod relink_prop;
mod review;
mod sessions;
mod tasks;
mod twins;

use std::sync::Arc;

use super::testkit::{Backend, Device};
use crate::api::{RenameOptions, VaultOptions};
use crate::env::ManualEnv;

/// A fresh clock and random source for one test.
fn env(seed: u64) -> Arc<ManualEnv> {
    Arc::new(ManualEnv::new(seed))
}

/// Two devices that have exchanged everything and attached, as most examples start.
fn pair(env: &Arc<ManualEnv>, backend: Backend) -> (Device, Device) {
    let a = Device::new(env, backend);
    let b = Device::new(env, backend);
    a.run(a.vault.attach_as_creator()).unwrap();
    b.run(b.vault.attach_as_creator()).unwrap();
    (a, b)
}
