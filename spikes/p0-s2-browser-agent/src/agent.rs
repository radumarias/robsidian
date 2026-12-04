//! The Wasm side: the WebLLM transport, the vault tool and the session the page drives.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use futures::stream;
use rig_durable::rig_agent::AgentBuilder;
use rig_durable::rig_core::completion::ToolAnnotations;
use rig_durable::rig_core::driver::{Exchange, Model, Opened, Opening, Transport};
use rig_durable::rig_core::error::ProviderError;
use rig_durable::rig_core::providers::openai::OpenAIConfig;
use rig_durable::rig_core::providers::openai::wire::{Chat, Dialect};
use rig_durable::rig_core::tool::{Tool, ToolContext, ToolExecutionError};
use rig_durable::rig_core::wire::{Body, Encoded, Mode, WireFrame};
use rig_durable::{DurableAgent, DurableOptions, OpfsStorage, RunId, RunInput, Seq, Storage};
use robsidian_core::api::VaultPath;
use robsidian_core::env::Env;
use robsidian_core::storage::SqliteVault;
use robsidian_core::{Vault, VaultConfig};
use robsidian_core_wasm::env::WebEnv;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::qwen;

#[wasm_bindgen]
extern "C" {
    /// Set by the worker: takes a WebLLM chat-completions request as JSON and resolves to
    /// the completion as JSON. It runs the model in this worker; nothing leaves the device.
    #[wasm_bindgen(js_name = p0s2Complete, catch)]
    async fn complete(request: String) -> Result<JsValue, JsValue>;
}

#[wasm_bindgen(start)]
fn start() {
    console_error_panic_hook::set_once();
}

/// An OpenAI-shaped dialect whose requests never reach HTTP: the transport below takes
/// the encoded request in process.
const WEBLLM: Dialect = Dialect::gateway("webllm", "http://webllm.invalid/v1", "UNUSED");

const PREAMBLE: &str = "You are the assistant inside a Markdown notes app. The user's notes \
are reachable only through the search_notes tool. For any question about the user's notes, \
plans, lists or anything they wrote down, first call search_notes with a short keyword \
query, then answer in one or two sentences from what it returns and name the note you used.";

/// What the page sets for a session.
#[derive(Clone, Debug, Deserialize)]
struct Settings {
    model_id: String,
    /// `free`: the prompt asks for the call format. `tag`: WebLLM also constrains every
    /// call with an xgrammar structural tag.
    mode: String,
    temperature: f64,
    max_tokens: u32,
    enable_thinking: bool,
    max_turns: usize,
    log_db: String,
    notes: Vec<Note>,
}

#[derive(Clone, Debug, Deserialize)]
struct Note {
    path: String,
    text: String,
}

/// One model call as the transport saw it.
#[derive(Clone, Debug, Serialize)]
struct CallRecord {
    wall_ms: f64,
    prompt_tokens: u64,
    completion_tokens: u64,
    /// WebLLM's own numbers for this call (`usage.extra`).
    stats: Value,
    finish_reason: String,
    raw: String,
    parsed: qwen::Parsed,
}

/// One call of the vault tool.
#[derive(Clone, Debug, Serialize)]
struct ToolRecord {
    query: String,
    limit: u32,
    widened: bool,
    hits: Vec<String>,
    ms: f64,
}

#[derive(Default)]
struct Records {
    calls: Vec<CallRecord>,
    tools: Vec<ToolRecord>,
}

type Shared = Rc<RefCell<Records>>;

fn now() -> f64 {
    js_sys::Date::now()
}

/// The transport: each request Rig encodes for the chat-completions wire is rewritten
/// for WebLLM and run in this worker.
#[derive(Clone)]
struct WebLlm {
    settings: Rc<Settings>,
    records: Shared,
}

impl Transport<Chat> for WebLlm {
    fn send(&self, payload: Encoded, exchange: Exchange) -> Opening<WireFrame> {
        if exchange.mode == Mode::Streaming {
            return Opening::failed(ProviderError::request(
                "the spike's WebLLM transport answers unary requests only",
            ));
        }
        let this = self.clone();
        Opening::new(async move {
            let body = match payload.request.body() {
                Body::Bytes(bytes) => bytes.clone(),
                Body::Multipart(_) => {
                    return Err(ProviderError::request("multipart is not a chat request"));
                }
            };
            let request: Value = serde_json::from_slice(&body)
                .map_err(|e| ProviderError::request(format!("request is not JSON: {e}")))?;
            let reply = this.run(&request).await?;
            let bytes =
                serde_json::to_vec(&reply).map_err(|e| ProviderError::Response(e.to_string()))?;
            Ok(Opened::new(stream::iter([Ok(WireFrame::Bytes(bytes))])).with_document(reply))
        })
    }
}

impl WebLlm {
    async fn run(&self, request: &Value) -> Result<Value, ProviderError> {
        let tools = qwen::tools_of(request);
        let mut webllm = json!({
            "messages": qwen::to_plain_messages(request),
            "temperature": self.settings.temperature,
            "max_tokens": self.settings.max_tokens,
            "seed": 1,
            "extra_body": {"enable_thinking": self.settings.enable_thinking},
        });
        if self.settings.mode == "tag" && !tools.is_empty() {
            webllm["response_format"] = json!({
                "type": "structural_tag",
                "structural_tag": qwen::structural_tag(&tools),
            });
        }
        let started = now();
        let reply = complete(webllm.to_string())
            .await
            .map_err(|e| ProviderError::Provider(format!("WebLLM: {}", js_text(&e))))?;
        let wall_ms = now() - started;
        let reply: Value = serde_json::from_str(&reply.as_string().unwrap_or_default())
            .map_err(|e| ProviderError::Response(format!("WebLLM reply is not JSON: {e}")))?;
        let choice = &reply["choices"][0];
        let raw = choice["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let finish_reason = choice["finish_reason"]
            .as_str()
            .unwrap_or("stop")
            .to_owned();
        let mut parsed = qwen::parse_output(&raw, &tools);
        for call in &mut parsed.calls {
            qwen::coerce(call, &tools);
        }
        let usage = &reply["usage"];
        let prompt_tokens = usage["prompt_tokens"].as_u64().unwrap_or(0);
        let completion_tokens = usage["completion_tokens"].as_u64().unwrap_or(0);

        let tool_calls: Vec<Value> = parsed
            .calls
            .iter()
            .enumerate()
            .map(|(i, call)| {
                json!({
                    "id": format!("call_{}_{i}", self.records.borrow().calls.len()),
                    "type": "function",
                    "function": {"name": call.name, "arguments": call.arguments.to_string()},
                })
            })
            .collect();
        let mut message = json!({"role": "assistant", "content": parsed.text});
        let finish = if tool_calls.is_empty() {
            finish_reason.clone()
        } else {
            message["tool_calls"] = Value::Array(tool_calls);
            "tool_calls".to_owned()
        };
        self.records.borrow_mut().calls.push(CallRecord {
            wall_ms,
            prompt_tokens,
            completion_tokens,
            stats: usage.get("extra").cloned().unwrap_or(Value::Null),
            finish_reason,
            raw,
            parsed,
        });
        Ok(json!({
            "id": format!("webllm-{}", self.records.borrow().calls.len()),
            "object": "chat.completion",
            "created": 0,
            "model": self.settings.model_id,
            "choices": [{"index": 0, "message": message, "finish_reason": finish}],
            "usage": {
                "prompt_tokens": prompt_tokens,
                "completion_tokens": completion_tokens,
                "total_tokens": prompt_tokens + completion_tokens,
            },
        }))
    }
}

fn js_text(value: &JsValue) -> String {
    value
        .as_string()
        .or_else(|| {
            js_sys::Reflect::get(value, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| format!("{value:?}"))
}

/// The vault tool: full-text search over the notes through `robsidian-core`'s index.
struct SearchNotes {
    vault: Vault,
    records: Shared,
}

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
    limit: Option<u32>,
}

impl SearchNotes {
    async fn search(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<VaultPathHit>, ToolExecutionError> {
        let hits = self
            .vault
            .search(query.to_owned(), limit)
            .await
            .map_err(|e| ToolExecutionError::other(e.to_string()))?;
        Ok(hits
            .into_iter()
            .map(|hit| VaultPathHit {
                id: hit.id,
                path: hit.path.as_str().to_owned(),
                snippet: hit.snippet.text,
            })
            .collect())
    }
}

struct VaultPathHit {
    id: robsidian_core::api::FileId,
    path: String,
    snippet: String,
}

impl Tool for SearchNotes {
    const NAME: &'static str = "search_notes";
    type Args = SearchArgs;
    type Output = String;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Full-text search over the user's notes. Returns the best matching notes with their \
         path and the start of their text."
            .into()
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "One to three keywords"},
                "limit": {"type": "integer", "description": "How many notes, 1 to 5 (default 3)"},
            },
            "required": ["query"],
        })
    }

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations::default().with_read_only(true)
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: SearchArgs,
    ) -> Result<String, ToolExecutionError> {
        let started = now();
        let limit = args.limit.unwrap_or(3).clamp(1, 5);
        let mut hits = self.search(&args.query, limit).await?;
        // The core's query wants every word; a model's query often has one word too
        // many. Then each word is searched alone and notes are ranked by words matched.
        let widened = hits.is_empty();
        if widened {
            let mut score: BTreeMap<String, (usize, VaultPathHit)> = BTreeMap::new();
            for word in args
                .query
                .split_whitespace()
                .filter(|w| w.chars().count() >= 3)
            {
                for hit in self.search(word, limit).await? {
                    score.entry(hit.path.clone()).or_insert((0, hit)).0 += 1;
                }
            }
            let mut ranked: Vec<_> = score.into_values().collect();
            ranked.sort_by_key(|(matched, _)| std::cmp::Reverse(*matched));
            hits = ranked
                .into_iter()
                .take(limit as usize)
                .map(|(_, hit)| hit)
                .collect();
        }
        let mut out = Vec::new();
        for hit in &hits {
            let text = self.vault.read_text(hit.id).await.unwrap_or_default();
            let excerpt: String = text.chars().take(500).collect();
            out.push(json!({"path": hit.path, "match": hit.snippet, "text": excerpt}));
        }
        self.records.borrow_mut().tools.push(ToolRecord {
            query: args.query,
            limit,
            widened,
            hits: hits.iter().map(|h| h.path.clone()).collect(),
            ms: now() - started,
        });
        if out.is_empty() {
            return Ok("No note matches.".into());
        }
        Ok(Value::Array(out).to_string())
    }
}

struct Session {
    durable: DurableAgent<OpfsStorage>,
    records: Shared,
}

thread_local! {
    static SESSION: RefCell<Option<Rc<Session>>> = const { RefCell::new(None) };
}

fn fail(message: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&message.to_string())
}

fn chain(error: &dyn std::error::Error) -> String {
    let mut line = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        line.push_str(": ");
        line.push_str(&cause.to_string());
        source = cause.source();
    }
    line
}

/// Opens the vault (in memory, seeded with `settings.notes`), the event log in OPFS and
/// the agent. Returns what it took, as JSON.
///
/// # Errors
///
/// When the settings do not parse, a note cannot be written, or OPFS cannot be opened
/// (outside a dedicated worker, or another worker holds the pool).
#[wasm_bindgen]
pub async fn open_session(settings: String) -> Result<String, JsValue> {
    let settings: Settings = serde_json::from_str(&settings).map_err(fail)?;
    let t0 = now();
    let env: Arc<dyn Env> = Arc::new(WebEnv);
    let sqlite = SqliteVault::memory(Arc::clone(&env)).map_err(fail)?;
    let vault = Vault::open(VaultConfig::from_sqlite(sqlite, env))
        .await
        .map_err(fail)?;
    for note in &settings.notes {
        let path = VaultPath::new(note.path.clone()).map_err(fail)?;
        vault
            .create_note(path, note.text.clone())
            .await
            .map_err(fail)?;
    }
    vault.ready().await.map_err(fail)?;
    let vault_ms = now() - t0;

    let t1 = now();
    let storage = OpfsStorage::open(&settings.log_db)
        .await
        .map_err(|e| fail(chain(&e)))?;
    let log_ms = now() - t1;

    let records = Shared::default();
    let settings = Rc::new(settings);
    let wire = OpenAIConfig::with_key(&WEBLLM, "").chat(settings.model_id.clone());
    let model = Model::new(
        wire,
        WebLlm {
            settings: Rc::clone(&settings),
            records: Rc::clone(&records),
        },
    );
    let agent = AgentBuilder::new(model)
        .preamble(PREAMBLE)
        .tool(SearchNotes {
            vault,
            records: Rc::clone(&records),
        })
        .default_max_turns(settings.max_turns)
        .build();
    let options = DurableOptions::default()
        .with_owner("p0-s2-worker")
        .with_reclaim_own_leases(true);
    let durable = DurableAgent::new(agent, storage, options).map_err(|e| fail(chain(&e)))?;
    SESSION.with(|s| *s.borrow_mut() = Some(Rc::new(Session { durable, records })));
    Ok(json!({
        "notes": settings.notes.len(),
        "vault_open_ms": vault_ms,
        "log_open_ms": log_ms,
    })
    .to_string())
}

/// Runs `prompt` as the durable run `run_id` and returns, as JSON, the answer, every
/// model call and tool call it made, and the run's events in the log.
///
/// # Errors
///
/// When no session is open. A failed run is reported in the JSON, not as an error.
#[wasm_bindgen]
pub async fn run_prompt(prompt: String, run_id: String) -> Result<String, JsValue> {
    let session = SESSION
        .with(|s| s.borrow().clone())
        .ok_or_else(|| fail("no session: call open_session first"))?;
    {
        let mut records = session.records.borrow_mut();
        records.calls.clear();
        records.tools.clear();
    }
    let run = RunId::new(run_id).map_err(fail)?;
    let started = now();
    // Boxed: the run's future is large (about 42 KB) and only awaited here.
    let result = Box::pin(session.durable.start(
        run.clone(),
        RunInput::new(prompt),
        ToolContext::new(),
    ))
    .await;
    let wall_ms = now() - started;
    let (output, error) = match result {
        Ok(response) => (Some(response.output()), None),
        Err(error) => (None, Some(chain(&error))),
    };
    let events = session
        .durable
        .storage()
        .load(&run, Seq::ZERO)
        .await
        .map_err(|e| fail(chain(&e)))?;
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for event in &events {
        *kinds.entry(event.kind.clone()).or_default() += 1;
    }
    let records = session.records.borrow();
    Ok(json!({
        "output": output,
        "error": error,
        "wall_ms": wall_ms,
        "calls": records.calls,
        "tools": records.tools,
        "log": {
            "events": events.len(),
            "bytes": events.iter().map(|e| e.body.len()).sum::<usize>(),
            "kinds": kinds,
        },
    })
    .to_string())
}
