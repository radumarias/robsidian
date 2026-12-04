//! The llama.cpp backend, through `llama-cpp-2`.
//!
//! One worker thread per loaded model owns the model and one context and runs jobs one at
//! a time. llama.cpp calls block, so they never run on the caller's thread; chunks go
//! back over an `async-channel`, whose receiver is the stream.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use llama_cpp_2::token::data::LlamaTokenData;
use llama_cpp_2::token::data_array::LlamaTokenDataArray;
use robsidian_core::env::BoxStream;

use crate::backend::{
    BackendInfo, Cancel, Chunk, Constraint, Finish, FinishReason, GenerateRequest, Message,
    ModelBackend, ModelError, Role, Utf8Joiner,
};

/// How to open a model.
#[derive(Debug, Clone, Copy)]
pub struct LoadOptions {
    /// Layers to put on a GPU. 0 keeps everything on the CPU; a large number offloads all.
    pub gpu_layers: u32,
    /// Context length in tokens.
    pub n_ctx: u32,
    /// CPU threads for generation and for the prompt.
    pub threads: i32,
    /// Prompt tokens per decode call.
    pub n_batch: u32,
    /// Apply the grammar to every candidate before sampling. Off: sample first, and only
    /// when the grammar refuses the token, apply it to all candidates and sample again
    /// (what llama.cpp's own `common_sampler` does).
    pub grammar_first: bool,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            gpu_layers: 0,
            n_ctx: 2048,
            threads: 4,
            n_batch: 512,
            grammar_first: false,
        }
    }
}

/// llama.cpp's process-wide state. `LlamaBackend::init` may run once per process, so
/// every model shares this one.
fn runtime() -> Result<&'static LlamaBackend, ModelError> {
    static RUNTIME: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            let mut backend = LlamaBackend::init().map_err(|e| e.to_string())?;
            if std::env::var_os("P0S3_LLAMA_LOGS").is_none() {
                backend.void_logs();
            }
            Ok(backend)
        })
        .as_ref()
        .map_err(|e| ModelError::Load(e.clone()))
}

/// The ggml devices this build can use, as `backend:name (description)`.
pub fn devices() -> Vec<String> {
    let _ = runtime();
    llama_cpp_2::list_llama_ggml_backend_devices()
        .into_iter()
        .map(|d| format!("{}:{} ({})", d.backend, d.name, d.description))
        .collect()
}

type Sink = async_channel::Sender<Result<Chunk, ModelError>>;

struct Job {
    request: GenerateRequest,
    cancel: Cancel,
    out: Sink,
}

/// A loaded GGUF model behind [`ModelBackend`].
pub struct LlamaCppBackend {
    jobs: mpsc::Sender<Job>,
    info: BackendInfo,
}

impl LlamaCppBackend {
    /// Loads `path` on a new worker thread and waits until it is ready.
    ///
    /// # Errors
    ///
    /// [`ModelError::Load`] when llama.cpp cannot open the file or make a context.
    pub fn load(path: &Path, options: LoadOptions) -> Result<Self, ModelError> {
        runtime()?;
        let (jobs, job_rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::channel();
        let path = path.to_path_buf();
        thread::Builder::new()
            .name("llama".into())
            .spawn(move || worker(&path, options, &ready_tx, &job_rx))
            .map_err(|e| ModelError::Load(e.to_string()))?;
        let info = ready_rx.recv().map_err(|_| ModelError::Closed)??;
        Ok(Self { jobs, info })
    }
}

impl ModelBackend for LlamaCppBackend {
    fn info(&self) -> BackendInfo {
        self.info.clone()
    }

    fn generate(
        &self,
        request: GenerateRequest,
        cancel: Cancel,
    ) -> BoxStream<'static, Result<Chunk, ModelError>> {
        // Bounded, so a slow reader holds the model back instead of buffering forever.
        let (out, rx) = async_channel::bounded(64);
        if let Err(mpsc::SendError(job)) = self.jobs.send(Job {
            request,
            cancel,
            out,
        }) {
            let _ = job.out.try_send(Err(ModelError::Closed));
        }
        Box::pin(rx)
    }
}

fn worker(
    path: &PathBuf,
    options: LoadOptions,
    ready: &mpsc::Sender<Result<BackendInfo, ModelError>>,
    jobs: &mpsc::Receiver<Job>,
) {
    let opened = (|| {
        let rt = runtime()?;
        let model_params = LlamaModelParams::default().with_n_gpu_layers(options.gpu_layers);
        let model = LlamaModel::load_from_file(rt, path, &model_params)
            .map_err(|e| ModelError::Load(e.to_string()))?;
        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(options.n_ctx))
            .with_n_batch(options.n_batch)
            .with_n_threads(options.threads)
            .with_n_threads_batch(options.threads);
        Ok::<_, ModelError>((model, ctx_params))
    })();
    let (model, ctx_params) = match opened {
        Ok(v) => v,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let mut ctx = match model.new_context(rt, ctx_params) {
        Ok(ctx) => ctx,
        Err(e) => {
            let _ = ready.send(Err(ModelError::Load(e.to_string())));
            return;
        }
    };
    let info = BackendInfo {
        backend: "llama.cpp",
        devices: devices(),
        gpu_layers: options.gpu_layers,
        model: model
            .meta_val_str("general.name")
            .unwrap_or_else(|_| "unnamed".into()),
        params: model.n_params(),
        weight_bytes: model.size(),
        n_ctx: ctx.n_ctx(),
    };
    if ready.send(Ok(info)).is_err() {
        return;
    }
    while let Ok(job) = jobs.recv() {
        let result = run(&model, &mut ctx, options, &job);
        match result {
            Ok(finish) => {
                let _ = job.out.send_blocking(Ok(Chunk::Done(finish)));
            }
            Err(e) => {
                let _ = job.out.send_blocking(Err(e));
            }
        }
    }
}

/// Qwen's ChatML. A real backend applies the template stored in the GGUF; the spike's
/// test model has none, and the Qwen family all use this one.
fn chatml(messages: &[Message]) -> String {
    let mut s = String::new();
    for m in messages {
        let role = match m.role {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        s.push_str("<|im_start|>");
        s.push_str(role);
        s.push('\n');
        s.push_str(&m.content);
        s.push_str("<|im_end|>\n");
    }
    s.push_str("<|im_start|>assistant\n");
    s
}

/// The grammar sampler, if the request has a constraint, and the sampling chain.
fn samplers(
    model: &LlamaModel,
    request: &GenerateRequest,
) -> Result<(Option<LlamaSampler>, LlamaSampler), ModelError> {
    let grammar = match &request.constraint {
        Constraint::None => None,
        Constraint::Gbnf { grammar, root } => Some(
            LlamaSampler::grammar(model, grammar, root)
                .map_err(|e| ModelError::Constraint(e.to_string()))?,
        ),
        Constraint::JsonSchema(schema) => {
            let grammar = llama_cpp_2::json_schema_to_grammar(schema)
                .map_err(|e| ModelError::Constraint(e.to_string()))?;
            Some(
                LlamaSampler::grammar(model, &grammar, "root")
                    .map_err(|e| ModelError::Constraint(e.to_string()))?,
            )
        }
    };
    let s = request.sampling;
    let mut chain = Vec::new();
    if s.temperature <= 0.0 {
        chain.push(LlamaSampler::greedy());
    } else {
        if s.top_k > 0 {
            chain.push(LlamaSampler::top_k(s.top_k));
        }
        if s.top_p < 1.0 {
            chain.push(LlamaSampler::top_p(s.top_p, 1));
        }
        chain.push(LlamaSampler::temp(s.temperature));
        chain.push(LlamaSampler::dist(s.seed));
    }
    Ok((grammar, LlamaSampler::chain_simple(chain)))
}

/// Draws the next token at batch index `idx`, under the grammar if there is one.
fn next_token(
    ctx: &LlamaContext<'_>,
    idx: i32,
    grammar: Option<&mut LlamaSampler>,
    chain: &mut LlamaSampler,
    grammar_first: bool,
) -> Result<LlamaToken, ModelError> {
    let Some(grammar) = grammar else {
        // `sample` also accepts the token into the chain.
        return Ok(chain.sample(ctx, idx));
    };
    let pick = |data: &LlamaTokenDataArray| {
        data.selected_token()
            .ok_or_else(|| ModelError::Decode("the grammar left no token".into()))
    };
    let mut data = ctx.token_data_array_ith(idx);
    if grammar_first {
        grammar.apply(&mut data);
        chain.apply(&mut data);
    } else {
        chain.apply(&mut data);
        let mut one =
            LlamaTokenDataArray::new(vec![LlamaTokenData::new(pick(&data)?, 1.0, 0.0)], false);
        grammar.apply(&mut one);
        if !one.data[0].logit().is_finite() {
            data = ctx.token_data_array_ith(idx);
            grammar.apply(&mut data);
            chain.apply(&mut data);
        }
    }
    let token = pick(&data)?;
    grammar.accept(token);
    chain.accept(token);
    Ok(token)
}

fn decode_err(e: impl std::fmt::Display) -> ModelError {
    ModelError::Decode(e.to_string())
}

fn run(
    model: &LlamaModel,
    ctx: &mut LlamaContext<'_>,
    options: LoadOptions,
    job: &Job,
) -> Result<Finish, ModelError> {
    let LoadOptions {
        n_batch,
        grammar_first,
        ..
    } = options;
    let request = &job.request;
    // Each job starts from an empty cache. A real backend would keep the shared prefix
    // (the system prompt) and only drop what follows it.
    ctx.clear_kv_cache();
    let (mut grammar, mut chain) = samplers(model, request)?;

    let vocab = model.vocab();
    let prompt = vocab.tokenize(chatml(&request.messages).as_bytes(), false, true);
    let n_ctx = usize::try_from(ctx.n_ctx()).unwrap_or(usize::MAX);
    let max_tokens = usize::try_from(request.max_tokens).unwrap_or(usize::MAX);
    if prompt.is_empty() || prompt.len() + max_tokens > n_ctx {
        return Err(ModelError::Prompt(format!(
            "{} prompt tokens + {} max tokens do not fit a context of {n_ctx}",
            prompt.len(),
            max_tokens
        )));
    }

    // Read the prompt in batches; only its last token needs logits.
    let started = Instant::now();
    let batch_size = usize::try_from(n_batch).unwrap_or(512);
    let mut batch = LlamaBatch::new(batch_size, 1);
    let mut pos: i32 = 0;
    for (i, piece) in prompt.chunks(batch_size).enumerate() {
        batch.clear();
        let last_piece = (i + 1) * batch_size >= prompt.len();
        for (j, &token) in piece.iter().enumerate() {
            let is_last = last_piece && j + 1 == piece.len();
            batch.add(token, pos, &[0], is_last).map_err(decode_err)?;
            pos += 1;
        }
        ctx.decode(&mut batch).map_err(decode_err)?;
    }
    let prompt_ms = started.elapsed().as_secs_f64() * 1000.0;

    let started = Instant::now();
    let mut joiner = Utf8Joiner::default();
    let mut produced = 0u32;
    let mut reason = FinishReason::Length;
    while produced < request.max_tokens {
        if job.cancel.is_cancelled() || job.out.is_closed() {
            reason = FinishReason::Cancelled;
            break;
        }
        let token = next_token(
            ctx,
            batch.n_tokens() - 1,
            grammar.as_mut(),
            &mut chain,
            grammar_first,
        )?;
        if vocab.is_eog(token) {
            reason = FinishReason::Stop;
            break;
        }
        produced += 1;
        let text = joiner.push(&vocab.token_to_piece(token, false, None));
        if !text.is_empty() && job.out.send_blocking(Ok(Chunk::Text(text))).is_err() {
            reason = FinishReason::Cancelled;
            break;
        }
        batch.clear();
        batch.add(token, pos, &[0], true).map_err(decode_err)?;
        pos += 1;
        ctx.decode(&mut batch).map_err(decode_err)?;
    }
    let rest = joiner.finish();
    if !rest.is_empty() {
        let _ = job.out.send_blocking(Ok(Chunk::Text(rest)));
    }
    Ok(Finish {
        reason,
        prompt_tokens: u32::try_from(prompt.len()).unwrap_or(u32::MAX),
        output_tokens: produced,
        prompt_ms,
        output_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Quantizes a GGUF file with llama.cpp's own quantizer.
///
/// # Errors
///
/// When the type is unknown or llama.cpp reports a failure.
#[allow(unsafe_code)]
pub fn quantize(input: &Path, output: &Path, kind: &str) -> Result<(), ModelError> {
    use std::ffi::CString;
    runtime()?;
    let ftype = match kind {
        "q4_k_m" => llama_cpp_sys_2::LLAMA_FTYPE_MOSTLY_Q4_K_M,
        "q8_0" => llama_cpp_sys_2::LLAMA_FTYPE_MOSTLY_Q8_0,
        other => return Err(ModelError::Load(format!("unknown quant type {other}"))),
    };
    let cstr = |p: &Path| {
        CString::new(p.to_string_lossy().as_bytes()).map_err(|e| ModelError::Load(e.to_string()))
    };
    let (input, output) = (cstr(input)?, cstr(output)?);
    // SAFETY: the params come from llama.cpp's own default, and the paths are valid
    // C strings that outlive the call.
    let rc = unsafe {
        let mut params = llama_cpp_sys_2::llama_model_quantize_default_params();
        params.ftype = ftype;
        llama_cpp_sys_2::llama_model_quantize(input.as_ptr(), output.as_ptr(), &raw const params)
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(ModelError::Load(format!(
            "llama_model_quantize returned {rc}"
        )))
    }
}
