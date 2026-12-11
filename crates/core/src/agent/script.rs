//! A scripted model and the scripted runs of the agent loop's tests (feature `test-util`,
//! docs/design/agent-loop.md, "The scripted model").
//!
//! The model is Rig's `openai` chat-completions wire over a transport that answers in this
//! process from a [`Script`]: nothing is sent anywhere, and the URL the wire names is never
//! contacted. It is the seam the on-device backends of P3-02 and P3-03 use too (P0-S2).
//!
//! The model keeps no state. It answers a request with the turn of its script that the
//! request has reached: the number of assistant messages in its history. So a model built
//! in a new process answers a resumed run's next live turn, whatever was replayed from the
//! log before it. Its final answer ends with a digest of every tool result in the request,
//! so a resumed run's answer equals an unbroken run's only if every tool told the model the
//! same thing.

use std::sync::Arc;

use futures_util::stream;
use rig_core::DynModel;
use rig_core::driver::{Exchange, Model, Opened, Opening, Transport};
use rig_core::error::ProviderError;
use rig_core::operation::Completion;
use rig_core::providers::openai::OpenAIConfig;
use rig_core::providers::openai::wire::{Chat, Dialect};
use rig_core::wire::{Body, Encoded, Mode, WireFrame};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The chat-completions dialect of the scripted model. Its URL is never contacted: the
/// transport takes the encoded request in this process.
const SCRIPTED: Dialect = Dialect::gateway("scripted", "http://scripted.invalid/v1", "UNUSED");

/// One reply of a script.
#[derive(Clone, Debug, PartialEq)]
pub enum Turn {
    /// Tool calls, by the tool's name on the wire and its JSON arguments, in one reply.
    Calls(Vec<(String, Value)>),
    /// The final answer. The model adds the digest of the tool results to it.
    Answer(String),
}

/// A scripted run: its prompt and the model's replies, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    /// Its name; the model's id is `script-{name}`.
    pub name: &'static str,
    /// The user's prompt.
    pub prompt: &'static str,
    /// The model's replies.
    pub turns: Vec<Turn>,
}

impl Script {
    /// The tool calls of the run, in order: `(turn, index, tool)`, turns from 1.
    ///
    /// # Panics
    ///
    /// With more than `u32::MAX` turns, or calls in one turn.
    #[must_use]
    pub fn calls(&self) -> Vec<(u32, u32, &str)> {
        let mut out = Vec::new();
        for (t, turn) in self.turns.iter().enumerate() {
            if let Turn::Calls(calls) = turn {
                for (i, (tool, _)) in calls.iter().enumerate() {
                    out.push((
                        u32::try_from(t + 1).expect("few turns"),
                        u32::try_from(i).expect("few calls"),
                        tool.as_str(),
                    ));
                }
            }
        }
        out
    }

    /// The scripted model of this run.
    #[must_use]
    pub fn model(self: &Arc<Self>) -> DynModel<Completion> {
        let wire = OpenAIConfig::with_key(&SCRIPTED, "").chat(format!("script-{}", self.name));
        Model::new(
            wire,
            Scripted {
                script: Arc::clone(self),
            },
        )
        .erase()
    }
}

/// The transport that answers from a script.
#[derive(Clone)]
struct Scripted {
    script: Arc<Script>,
}

impl Transport<Chat> for Scripted {
    fn send(&self, payload: Encoded, exchange: Exchange) -> Opening<WireFrame> {
        if exchange.mode == Mode::Streaming {
            return Opening::failed(ProviderError::request(
                "the scripted model answers unary requests only",
            ));
        }
        let Body::Bytes(body) = payload.request.body() else {
            return Opening::failed(ProviderError::request("not a chat request"));
        };
        match serde_json::from_slice::<Value>(body)
            .map_err(|e| format!("the request is not JSON: {e}"))
            .and_then(|request| self.reply(&request))
        {
            Ok(reply) => match serde_json::to_vec(&reply) {
                Ok(bytes) => Opening::ready(
                    Opened::new(stream::iter([Ok(WireFrame::Bytes(bytes))])).with_document(reply),
                ),
                Err(e) => Opening::failed(ProviderError::Response(e.to_string())),
            },
            Err(e) => Opening::failed(ProviderError::Provider(e)),
        }
    }
}

impl Scripted {
    /// The chat completion the script gives for `request`.
    fn reply(&self, request: &Value) -> Result<Value, String> {
        let messages = request["messages"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let turn = messages.iter().filter(|m| m["role"] == "assistant").count();
        let Some(reply) = self.script.turns.get(turn) else {
            return Err(format!(
                "the script {} has no turn {}",
                self.script.name,
                turn + 1
            ));
        };
        let (message, finish) = match reply {
            Turn::Calls(calls) => {
                let calls: Vec<Value> = calls
                    .iter()
                    .enumerate()
                    .map(|(i, (name, args))| {
                        json!({
                            "id": format!("call_{}_{i}", turn + 1),
                            "type": "function",
                            "function": {"name": name, "arguments": args.to_string()},
                        })
                    })
                    .collect();
                (
                    json!({"role": "assistant", "content": null, "tool_calls": calls}),
                    "tool_calls",
                )
            }
            Turn::Answer(text) => {
                let results: Vec<&Value> = messages
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .map(|m| &m["content"])
                    .collect();
                let mut hash = Sha256::new();
                for r in &results {
                    hash.update(r.to_string().as_bytes());
                    hash.update([0]);
                }
                let digest = hash.finalize();
                let text = format!(
                    "{text} [{} tool results, digest {:02x}{:02x}{:02x}{:02x}]",
                    results.len(),
                    digest[0],
                    digest[1],
                    digest[2],
                    digest[3]
                );
                (json!({"role": "assistant", "content": text}), "stop")
            }
        };
        Ok(json!({
            "id": format!("scripted-{}-{}", self.script.name, turn + 1),
            "object": "chat.completion",
            "created": 0,
            "model": format!("script-{}", self.script.name),
            "choices": [{"index": 0, "message": message, "finish_reason": finish}],
            "usage": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0},
        }))
    }
}

/// A Kanban board of three lanes, the last one complete.
pub const BOARD: &str = "---\n\nkanban-plugin: board\n\n---\n\n## Todo\n\n- [ ] Book the hotel\n- [ ] Buy a guide\n\n\n\n## Doing\n\n- [ ] Plan the days\n\n\n\n## Done\n\n**Complete**\n\n\n\n";

/// The plan, with its tasks on lines 6 to 8.
pub const PLAN: &str = "---\ntags: [project]\n---\n# Plan\n\n- [ ] call Ana 📅 2026-12-10 #work\n- [ ] book flights #travel\n- [x] pack bags\n\nSee [[Lisbon trip]].\n";

/// The notes of the vault the scripts are written against, by path.
pub const FIXTURE: [(&str, &str); 6] = [
    ("Projects/Plan.md", PLAN),
    ("Projects/Board.md", BOARD),
    (
        "Lisbon trip.md",
        "# Lisbon trip\n\nFlights on Friday. Visit Belem and the castle.\n",
    ),
    (
        "Lisbon food.md",
        "# Lisbon food\n\nPasteis de nata in Belem. Bacalhau on Saturday.\n",
    ),
    (
        "Ideas.md",
        "# Ideas\n\n- A garden journal\n- Learn Portuguese\n",
    ),
    (
        "Daily/2026-12-01.md",
        "# 1 December\n\nTalked to Ana about the trip.\n",
    ),
];

fn call(tool: &str, args: Value) -> (String, Value) {
    (tool.to_owned(), args)
}

/// A search and an answer: two turns.
#[must_use]
pub fn short() -> Script {
    Script {
        name: "short",
        prompt: "What do my notes say about Lisbon?",
        turns: vec![
            Turn::Calls(vec![call("vault_search", json!({"query": "Lisbon"}))]),
            Turn::Answer("Two notes are about Lisbon: Lisbon trip and Lisbon food.".to_owned()),
        ],
    }
}

/// A read, a proposed edit and an answer: three turns.
#[must_use]
pub fn edit() -> Script {
    Script {
        name: "edit",
        prompt: "Add the flight time to my Lisbon trip note.",
        turns: vec![
            Turn::Calls(vec![call("vault_read", json!({"path": "Lisbon trip"}))]),
            Turn::Calls(vec![call(
                "vault_propose_edit",
                json!({
                    "path": "Lisbon trip.md",
                    "edits": [{"old": "Flights on Friday.", "new": "Flights on Friday at 9:40."}],
                    "summary": "Add the flight time",
                }),
            )]),
            Turn::Answer("I proposed adding the flight time; review it.".to_owned()),
        ],
    }
}

/// The longest scripted run: fifteen turns, every one of the twelve tools, and a reply
/// with two calls. Fourteen turns call tools, the fifteenth answers.
#[must_use]
pub fn longest() -> Script {
    let rev = crate::kanban::rev_of(BOARD);
    Script {
        name: "longest",
        prompt: "Get my Lisbon trip ready: check my notes, tasks and board, and propose what \
                 should change.",
        turns: vec![
            Turn::Calls(vec![call("vault_search", json!({"query": "Lisbon"}))]),
            Turn::Calls(vec![call("vault_read", json!({"path": "Lisbon trip"}))]),
            Turn::Calls(vec![call(
                "vault_read",
                json!({"path": "Projects", "view": "tree"}),
            )]),
            Turn::Calls(vec![call(
                "vault_read",
                json!({"path": "Projects/Plan", "view": "metadata"}),
            )]),
            Turn::Calls(vec![call("tasks_list", json!({"status": "todo"}))]),
            Turn::Calls(vec![call(
                "board_read",
                json!({"path": "Projects/Board.md"}),
            )]),
            Turn::Calls(vec![call("vault_query", json!({"query": "Belem"}))]),
            Turn::Calls(vec![call(
                "vault_propose_edit",
                json!({
                    "path": "Lisbon trip.md",
                    "edits": [{"old": "Flights on Friday.", "new": "Flights on Friday at 9:40."}],
                    "summary": "Add the flight time",
                }),
            )]),
            Turn::Calls(vec![call(
                "vault_tag",
                json!({"path": "Lisbon trip.md", "add": ["travel"], "summary": "Tag the trip"}),
            )]),
            Turn::Calls(vec![call(
                "vault_link",
                json!({"path": "Lisbon food.md", "target": "Lisbon trip", "summary": "Link the trip"}),
            )]),
            Turn::Calls(vec![call(
                "vault_create_note",
                json!({
                    "path": "Trips/Packing list.md",
                    "text": "# Packing list\n\n- [ ] passport\n- [ ] adapter\n",
                    "summary": "A packing list for the trip",
                }),
            )]),
            Turn::Calls(vec![call(
                "vault_move_note",
                json!({"from": "Ideas.md", "to": "Archive/Ideas.md", "summary": "Archive old ideas"}),
            )]),
            Turn::Calls(vec![call(
                "task_set_status",
                json!({
                    "path": "Projects/Plan.md",
                    "line": 7,
                    "text": "book flights #travel",
                    "status": "x",
                    "summary": "The flights are booked",
                }),
            )]),
            Turn::Calls(vec![
                call(
                    "board_move_card",
                    json!({
                        "path": "Projects/Board.md",
                        "rev": rev,
                        "from_lane": 0,
                        "from_card": 0,
                        "to_lane": 1,
                        "to_card": 0,
                        "summary": "Start on the hotel",
                    }),
                ),
                call("vault_search", json!({"query": "Ana"})),
            ]),
            Turn::Answer(
                "I proposed seven changes for your Lisbon trip; review them in the panel."
                    .to_owned(),
            ),
        ],
    }
}

/// Every scripted run, the longest last.
#[must_use]
pub fn scripts() -> Vec<Script> {
    vec![short(), edit(), longest()]
}
