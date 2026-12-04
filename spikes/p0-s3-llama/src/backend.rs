//! The draft `ModelBackend` trait. It builds on every target, wasm32 included, so that a
//! WebLLM backend (P3-02) and the llama.cpp backend (P3-03) can sit behind one shape.
//!
//! Draft only: P3-01 writes the real trait in `docs/design/model-backend.md`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use robsidian_core::env::{BoxStream, MaybeSend, MaybeSync};

/// Who said a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Instructions to the model.
    System,
    /// The person, or the core speaking for them.
    User,
    /// Earlier model output.
    Assistant,
}

/// One chat message.
#[derive(Debug, Clone)]
pub struct Message {
    /// Who said it.
    pub role: Role,
    /// The text.
    pub content: String,
}

impl Message {
    /// A message from `role`.
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
        }
    }
}

/// What the output must look like.
#[derive(Debug, Clone)]
pub enum Constraint {
    /// Free text.
    None,
    /// A GBNF grammar with its root rule.
    Gbnf {
        /// The grammar.
        grammar: String,
        /// The root rule's name.
        root: String,
    },
    /// A JSON Schema. A backend turns it into its own constraint (a GBNF grammar on
    /// llama.cpp, a JSON schema or grammar on WebLLM).
    JsonSchema(String),
}

/// Sampling settings.
#[derive(Debug, Clone, Copy)]
pub struct Sampling {
    /// Temperature. 0 means greedy.
    pub temperature: f32,
    /// Top-k, 0 for off.
    pub top_k: i32,
    /// Top-p, 1.0 for off.
    pub top_p: f32,
    /// Seed for the random draw.
    pub seed: u32,
}

impl Default for Sampling {
    fn default() -> Self {
        Self {
            temperature: 0.7,
            top_k: 40,
            top_p: 0.95,
            seed: 0,
        }
    }
}

/// One generation.
#[derive(Debug, Clone)]
pub struct GenerateRequest {
    /// The conversation so far.
    pub messages: Vec<Message>,
    /// The most tokens to produce.
    pub max_tokens: u32,
    /// How to draw tokens.
    pub sampling: Sampling,
    /// The shape the output must take.
    pub constraint: Constraint,
}

/// Why a generation stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    /// The model ended its turn (or the grammar was complete).
    Stop,
    /// `max_tokens` was reached.
    Length,
    /// [`Cancel::cancel`] was called, or the stream was dropped.
    Cancelled,
}

/// The last chunk of a generation, with its counts and times.
#[derive(Debug, Clone, Copy)]
pub struct Finish {
    /// Why it stopped.
    pub reason: FinishReason,
    /// Tokens in the prompt.
    pub prompt_tokens: u32,
    /// Tokens produced.
    pub output_tokens: u32,
    /// Time to read the prompt, in milliseconds.
    pub prompt_ms: f64,
    /// Time to produce the output, in milliseconds.
    pub output_ms: f64,
}

/// One item of a generation's stream.
#[derive(Debug, Clone)]
pub enum Chunk {
    /// More text, always whole UTF-8.
    Text(String),
    /// The end. Nothing follows it.
    Done(Finish),
}

/// A cancel switch shared by the caller and the backend. Checked before each token.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// Asks the generation to stop at the next token.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether [`Cancel::cancel`] was called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What a backend says about itself and its loaded model.
#[derive(Debug, Clone)]
pub struct BackendInfo {
    /// The backend, such as `llama.cpp`.
    pub backend: &'static str,
    /// The compute devices it found, such as `CPU` or `Vulkan0`.
    pub devices: Vec<String>,
    /// Layers placed on a GPU.
    pub gpu_layers: u32,
    /// The model's name from its file.
    pub model: String,
    /// Parameters.
    pub params: u64,
    /// Bytes of weights.
    pub weight_bytes: u64,
    /// Context length the backend was opened with.
    pub n_ctx: u32,
}

/// Errors from a backend.
#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    /// The model or its context could not be loaded.
    #[error("load: {0}")]
    Load(String),
    /// The prompt could not be built or did not fit.
    #[error("prompt: {0}")]
    Prompt(String),
    /// The constraint could not be compiled.
    #[error("constraint: {0}")]
    Constraint(String),
    /// The runtime failed while generating.
    #[error("decode: {0}")]
    Decode(String),
    /// The backend's worker is gone.
    #[error("backend closed")]
    Closed,
}

/// A local model runtime with one loaded model.
///
/// `generate` returns at once. The stream yields text chunks and ends with one
/// [`Chunk::Done`], or with an error. Dropping the stream cancels the generation.
/// Implementations run the model off the caller's thread natively; on the web the model
/// runs in JS and the stream is fed from its callbacks.
pub trait ModelBackend: MaybeSend + MaybeSync {
    /// The backend and its loaded model.
    fn info(&self) -> BackendInfo;

    /// Starts one generation.
    fn generate(
        &self,
        request: GenerateRequest,
        cancel: Cancel,
    ) -> BoxStream<'static, Result<Chunk, ModelError>>;
}

/// Splits a byte stream into whole UTF-8 text. Tokens can end inside a character.
#[derive(Debug, Default)]
pub struct Utf8Joiner {
    pending: Vec<u8>,
}

impl Utf8Joiner {
    /// Adds bytes and returns the text that is now complete.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(s) => {
                    out.push_str(s);
                    self.pending.clear();
                    return out;
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    out.push_str(std::str::from_utf8(&self.pending[..good]).unwrap_or_default());
                    match e.error_len() {
                        // An unfinished character: keep it for the next push.
                        None => {
                            self.pending.drain(..good);
                            return out;
                        }
                        // Bytes that can never be valid: replace them and go on.
                        Some(bad) => {
                            out.push(char::REPLACEMENT_CHARACTER);
                            self.pending.drain(..good + bad);
                        }
                    }
                }
            }
        }
    }

    /// Flushes what is left at the end.
    pub fn finish(&mut self) -> String {
        let out = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joiner_holds_a_split_character() {
        let mut j = Utf8Joiner::default();
        let bytes = "aé€".as_bytes();
        assert_eq!(j.push(&bytes[..2]), "a");
        assert_eq!(j.push(&bytes[2..4]), "é");
        assert_eq!(j.push(&bytes[4..]), "€");
        assert_eq!(j.finish(), "");
    }

    #[test]
    fn joiner_replaces_invalid_bytes() {
        let mut j = Utf8Joiner::default();
        assert_eq!(j.push(b"a\xffb"), "a\u{fffd}b");
    }

    #[test]
    fn cancel_is_shared() {
        let c = Cancel::default();
        let d = c.clone();
        d.cancel();
        assert!(c.is_cancelled());
    }
}
