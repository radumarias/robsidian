//! The spike's driver: quantize, bench, the 100-run JSON check and a cancel check.
//!
//! ```text
//! p0-s3-llama info     <model.gguf> [--gpu-layers N]
//! p0-s3-llama quantize <in.gguf> <out.gguf> q4_k_m|q8_0
//! p0-s3-llama grammar  decision|tool
//! p0-s3-llama bench    <model.gguf> [--threads N] [--gpu-layers N] [--reps N] [--grammar-first]
//! p0-s3-llama json     <model.gguf> [--schema decision|tool] [--runs N] [--threads N] [--gpu-layers N] [--grammar-first]
//! p0-s3-llama cancel   <model.gguf>
//! ```

use std::future::{Future, poll_fn};
use std::path::Path;
use std::pin::{Pin, pin};
use std::process::ExitCode;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread;

use futures_core::Stream;
use p0_s3_llama::backend::{
    Cancel, Chunk, Constraint, Finish, FinishReason, GenerateRequest, Message, ModelBackend,
    ModelError, Role, Sampling,
};
use p0_s3_llama::llama::{self, LlamaCppBackend, LoadOptions};
use p0_s3_llama::schemas;

struct ThreadWaker(thread::Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// A one-thread executor, enough to drive the backend's stream.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        thread::park();
    }
}

/// Runs one generation to its end. `on_text` sees each chunk and may cancel.
fn generate(
    backend: &dyn ModelBackend,
    request: GenerateRequest,
    cancel: &Cancel,
    mut on_text: impl FnMut(&str),
) -> Result<(String, Finish), ModelError> {
    let mut stream = backend.generate(request, cancel.clone());
    block_on(async {
        let mut text = String::new();
        loop {
            let item = poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await;
            match item {
                Some(Ok(Chunk::Text(t))) => {
                    on_text(&t);
                    text.push_str(&t);
                }
                Some(Ok(Chunk::Done(finish))) => return Ok((text, finish)),
                Some(Err(e)) => return Err(e),
                None => return Err(ModelError::Closed),
            }
        }
    })
}

struct Args {
    rest: Vec<String>,
}

impl Args {
    fn flag<T: std::str::FromStr>(&self, name: &str, default: T) -> T {
        self.rest
            .iter()
            .position(|a| a == name)
            .and_then(|i| self.rest.get(i + 1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }

    fn pos(&self, i: usize) -> Option<&str> {
        self.rest.get(i).map(String::as_str)
    }
}

fn load(args: &Args, n_ctx: u32) -> Result<LlamaCppBackend, ModelError> {
    let path = args
        .pos(1)
        .ok_or_else(|| ModelError::Load("no model path".into()))?;
    let options = LoadOptions {
        gpu_layers: args.flag("--gpu-layers", 0),
        n_ctx,
        threads: args.flag("--threads", 4),
        n_batch: 512,
        grammar_first: args.rest.iter().any(|a| a == "--grammar-first"),
    };
    let started = std::time::Instant::now();
    let backend = LlamaCppBackend::load(Path::new(path), options)?;
    let info = backend.info();
    println!(
        "loaded {:?}: {:.0} M params, {:.0} MB weights, n_ctx {}, threads {}, gpu layers {}, grammar first {}, in {} ms",
        info.model,
        info.params as f64 / 1e6,
        info.weight_bytes as f64 / 1e6,
        info.n_ctx,
        options.threads,
        info.gpu_layers,
        options.grammar_first,
        started.elapsed().as_millis()
    );
    println!("devices: {:?}", info.devices);
    Ok(backend)
}

const NOTES: [&str; 5] = [
    "# Dentist\nCall the clinic before Friday to move the cleaning. Bring the insurance card.",
    "# Q3 report\nDraft the summary, check the numbers with Ana, send it to the team by the 30th.",
    "# Garden\nWater the tomatoes. Order mulch. Maybe build a second raised bed next spring.",
    "# Reading list\nFinish 'The Overstory'. Start a note on chapter 4. Lend the book to Sam.",
    "# Trip to Lisbon\nBook the flight, find a hotel near Alfama, renew the passport (expires in May).",
];

fn decision_request(i: usize) -> GenerateRequest {
    GenerateRequest {
        messages: vec![
            Message::new(
                Role::System,
                "You read one note and answer with one JSON object that fits the schema.",
            ),
            Message::new(
                Role::User,
                format!(
                    "Note:\n{}\n\nQuestion: does this note hold a task due this week?",
                    NOTES[i % NOTES.len()]
                ),
            ),
        ],
        max_tokens: 400,
        sampling: Sampling {
            temperature: 0.8,
            top_k: 40,
            top_p: 0.95,
            seed: u32::try_from(i).unwrap_or(0),
        },
        constraint: Constraint::JsonSchema(schemas::DECISION_SCHEMA.into()),
    }
}

fn tool_request(i: usize) -> GenerateRequest {
    let mut r = decision_request(i);
    r.messages[0].content =
        "You are a notes agent. Call one tool: search_notes or add_task. Answer with the call as JSON."
            .into();
    r.messages[1].content = format!(
        "Note:\n{}\n\nAdd the next task from this note, or search for related notes.",
        NOTES[i % NOTES.len()]
    );
    r.constraint = Constraint::JsonSchema(schemas::TOOL_CALL_SCHEMA.into());
    r
}

type MakeRequest = fn(usize) -> GenerateRequest;
type CheckOutput = fn(&str) -> Result<(), String>;

fn cmd_json(args: &Args) -> Result<bool, ModelError> {
    let schema = args.flag("--schema", "decision".to_string());
    let runs: usize = args.flag("--runs", 100);
    let backend = load(args, 1024)?;
    let (make, check): (MakeRequest, CheckOutput) = match schema.as_str() {
        "tool" => (tool_request, schemas::check_tool_call),
        _ => (decision_request, schemas::check_decision),
    };
    let (mut parsed, mut fits, mut tokens, mut ms) = (0, 0, 0u64, 0.0);
    let mut stopped = 0;
    let mut distinct = std::collections::BTreeSet::new();
    for i in 0..runs {
        let (text, finish) = generate(&backend, make(i), &Cancel::default(), |_| {})?;
        tokens += u64::from(finish.output_tokens);
        ms += finish.output_ms;
        if finish.reason == FinishReason::Stop {
            stopped += 1;
        }
        let p = schemas::parses(&text);
        let c = check(&text);
        parsed += usize::from(p.is_ok());
        fits += usize::from(c.is_ok());
        distinct.insert(text.clone());
        let verdict = match (&p, &c) {
            (Ok(_), Ok(())) => "ok".to_string(),
            (Err(e), _) | (Ok(_), Err(e)) => format!("FAIL {e}"),
        };
        println!(
            "run {i:3} {:?} {:3} tok {verdict}: {}",
            finish.reason, finish.output_tokens, text
        );
    }
    println!(
        "schema {schema}: {parsed}/{runs} parse as JSON, {fits}/{runs} fit the schema, \
         {stopped}/{runs} ended by the grammar, {} distinct outputs, \
         {:.1} tokens per output, {:.1} tok/s while constrained",
        distinct.len(),
        tokens as f64 / runs as f64,
        tokens as f64 / (ms / 1000.0)
    );
    Ok(parsed == runs && fits == runs)
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn cmd_bench(args: &Args) -> Result<bool, ModelError> {
    let reps: usize = args.flag("--reps", 3);
    let backend = load(args, 2048)?;
    let paragraph = "Notes app meeting. We reviewed the sync design, the editor and the search \
                     index. Ana will write the storage test plan. Sam takes the Android build. \
                     Open question: which local model runs well on older phones? ";
    let long = paragraph.repeat(12);
    let cases = [
        (
            "pp ~500 + tg 128, free text",
            long.as_str(),
            Constraint::None,
            128,
        ),
        (
            "tg 128, free text",
            "Write a short note about a garden.",
            Constraint::None,
            128,
        ),
        (
            "tg, JSON schema (decision)",
            "Is there a task in: call the dentist before Friday?",
            Constraint::JsonSchema(schemas::DECISION_SCHEMA.into()),
            400,
        ),
    ];
    for (name, prompt, constraint, max_tokens) in cases {
        let (mut pp, mut tg, mut pt, mut ot) = (Vec::new(), Vec::new(), 0, 0);
        for rep in 0..reps {
            let request = GenerateRequest {
                messages: vec![Message::new(Role::User, prompt)],
                max_tokens,
                sampling: Sampling {
                    seed: u32::try_from(rep).unwrap_or(0),
                    ..Sampling::default()
                },
                constraint: constraint.clone(),
            };
            let (_, f) = generate(&backend, request, &Cancel::default(), |_| {})?;
            pp.push(f64::from(f.prompt_tokens) / (f.prompt_ms / 1000.0));
            tg.push(f64::from(f.output_tokens) / (f.output_ms / 1000.0));
            pt = f.prompt_tokens;
            ot = f.output_tokens;
        }
        println!(
            "{name}: prompt {pt} tok at {:.1} tok/s, output {ot} tok at {:.1} tok/s (median of {reps})",
            median(pp),
            median(tg)
        );
    }
    Ok(true)
}

fn cmd_cancel(args: &Args) -> Result<bool, ModelError> {
    let backend = load(args, 1024)?;
    let request = GenerateRequest {
        messages: vec![Message::new(Role::User, "Write a long story.")],
        max_tokens: 500,
        sampling: Sampling::default(),
        constraint: Constraint::None,
    };
    let cancel = Cancel::default();
    let mut seen = 0;
    let (_, finish) = generate(&backend, request.clone(), &cancel, |_| {
        seen += 1;
        if seen == 5 {
            cancel.cancel();
        }
    })?;
    println!(
        "cancel after 5 chunks: {:?} after {} tokens",
        finish.reason, finish.output_tokens
    );
    let ok_cancel = finish.reason == FinishReason::Cancelled && finish.output_tokens < 10;

    // Dropping the stream also stops the worker; the next job must still run.
    drop(backend.generate(request.clone(), Cancel::default()));
    let mut short = request;
    short.max_tokens = 8;
    let (_, finish) = generate(&backend, short, &Cancel::default(), |_| {})?;
    println!(
        "after a dropped stream: {:?}, {} tokens",
        finish.reason, finish.output_tokens
    );
    Ok(ok_cancel && finish.output_tokens > 0)
}

fn main() -> ExitCode {
    let args = Args {
        rest: std::env::args().skip(1).collect(),
    };
    let result = match args.pos(0) {
        Some("info") => load(&args, 512).map(|_| true),
        Some("quantize") => match (args.pos(1), args.pos(2), args.pos(3)) {
            (Some(i), Some(o), Some(k)) => {
                let started = std::time::Instant::now();
                llama::quantize(Path::new(i), Path::new(o), k).map(|()| {
                    println!("quantized in {} s", started.elapsed().as_secs());
                    true
                })
            }
            _ => Err(ModelError::Load("quantize <in> <out> <type>".into())),
        },
        Some("grammar") => {
            let schema = if args.pos(1) == Some("tool") {
                schemas::TOOL_CALL_SCHEMA
            } else {
                schemas::DECISION_SCHEMA
            };
            llama_cpp_2::json_schema_to_grammar(schema)
                .map(|g| {
                    print!("{g}");
                    true
                })
                .map_err(|e| ModelError::Constraint(e.to_string()))
        }
        Some("bench") => cmd_bench(&args),
        Some("json") => cmd_json(&args),
        Some("cancel") => cmd_cancel(&args),
        _ => Err(ModelError::Load(
            "usage: info|quantize|grammar|bench|json|cancel (see the source)".into(),
        )),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("check failed");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
