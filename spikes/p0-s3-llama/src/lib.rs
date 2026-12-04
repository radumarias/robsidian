//! P0-S3 spike: llama.cpp behind a draft `ModelBackend`. Throwaway code; see
//! `docs/spikes/P0-S3.md`.

pub mod backend;
#[cfg(feature = "llama")]
pub mod llama;
pub mod schemas;
