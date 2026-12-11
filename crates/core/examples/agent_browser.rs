//! The browser half of the agent loop's kill test and its two numbers (row P3-07,
//! docs/design/agent-loop.md, "The kill test" and "Numbers"): the core's agent loop in a
//! dedicated worker, its vault and its run log in OPFS, as the web app runs it.
//!
//! `scripts/agent-browser/run.mjs` builds this for `wasm32-unknown-unknown`, serves it with
//! `scripts/agent-browser/worker.js` and drives Chromium: it kills the worker at every append
//! of a scripted run, by reloading the page or terminating the worker, resumes the run in a
//! new worker, and checks that no tool ran twice. The functions here are what one worker
//! does; the checks are in the script. Each returns JSON text and tells the page of each
//! tool call and of the kill through `report`.
//!
//! Natively this is empty.

#![cfg(target_family = "wasm")]
#![allow(
    clippy::arc_with_non_send_sync,
    reason = "single-threaded Wasm; the hooks hold JavaScript values"
)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    reason = "a test harness; its errors are text for the script"
)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use common::performance_now;
use rig_durable::{Event, OpfsStorage, RunId, Seq, Storage, kind};
use robsidian_core::agent::kill::{Appended, KillAt, KillSwitch, When};
use robsidian_core::agent::script::{self, FIXTURE, Script};
use robsidian_core::agent::{AgentLoop, AgentSettings, ToolProbe};
use robsidian_core::api::{ErrorKind, ProposedEdit, VaultId, VaultPath};
use robsidian_core::env::Env;
use robsidian_core::storage::SqliteVault;
use robsidian_core::{Vault, VaultConfig};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

/// The run every worker drives.
const RUN: &str = "chat-1";

fn run_id(name: &str) -> RunId {
    RunId::new(name).expect("a valid run id")
}

fn fail(what: &str, e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&format!("{what}: {e}"))
}

/// An error with its causes, for the script's report.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

fn script_named(name: &str) -> Result<Arc<Script>, JsValue> {
    script::scripts()
        .into_iter()
        .find(|s| s.name == name)
        .map(Arc::new)
        .ok_or_else(|| fail("no script", name))
}

/// Tells the page `message`, as JSON text.
fn tell(report: &js_sys::Function, message: &Value) {
    let _ = report.call1(&JsValue::NULL, &JsValue::from_str(&message.to_string()));
}

/// A probe that tells the page of each tool call as it starts to run.
fn probe(report: &js_sys::Function) -> ToolProbe {
    let report = report.clone();
    Arc::new(move |tool: &str, key: &str| {
        tell(
            &report,
            &json!({ "type": "tool", "tool": tool, "key": key }),
        );
    })
}

/// Opens the vault `id` in OPFS. After a reload or a terminated worker the old worker's
/// handles outlive it for a moment, so a busy pool is tried again, as the web host does.
/// Returns the vault and the storage it was built on, whose pool holds the run log too.
async fn open_vault(id: VaultId, env: &Arc<dyn Env>) -> Result<(Vault, SqliteVault), JsValue> {
    let until = performance_now() + 10_000.0;
    let sqlite = loop {
        match SqliteVault::open_browser(id, Arc::clone(env)).await {
            Ok(sqlite) => break sqlite,
            Err(e) if e.kind() == ErrorKind::Busy && performance_now() < until => {
                env.sleep(Duration::from_millis(50)).await;
            }
            Err(e) => return Err(fail("open the vault", e)),
        }
    };
    let vault = Vault::open(VaultConfig::from_sqlite(sqlite.clone(), Arc::clone(env)))
        .await
        .map_err(|e| fail("open the vault", e))?;
    Ok((vault, sqlite))
}

thread_local! {
    /// The mutation of `run.mjs --two-tabs --mutation old-pool`: the run log in rig-durable's
    /// own pool for the origin, as P3-07 kept it, instead of in the vault's pool.
    static ORIGIN_POOL: Cell<bool> = const { Cell::new(false) };
}

/// Puts this worker's run logs in rig-durable's pool for the origin (the old way), for the
/// mutation check of the two-tab test.
#[wasm_bindgen]
pub fn use_origin_pool() {
    ORIGIN_POOL.with(|on| on.set(true));
}

/// The run log: a file of its own in the vault's pool, under the vault's hold on it.
async fn open_log(id: VaultId, sqlite: &SqliteVault) -> Result<OpfsStorage, JsValue> {
    if ORIGIN_POOL.with(Cell::get) {
        return OpfsStorage::open(&format!("agent-{id}.sqlite3"))
            .await
            .map_err(|e| fail("open the log", chain(&e)));
    }
    robsidian_core::agent::log::open_browser(sqlite).map_err(|e| fail("open the log", chain(&e)))
}

/// A third tab's try at a vault another worker holds: opens it once, with no waiting, and
/// says whether it could. The vault's lock is what keeps a second tab of the same vault out
/// of its run log.
#[wasm_bindgen]
pub async fn contend(vault: String) -> Result<String, JsValue> {
    let id = parse_vault(&vault)?;
    match SqliteVault::open_browser(id, common::env()).await {
        Ok(sqlite) => {
            let _ = sqlite.close();
            Ok(json!({ "opened": true }).to_string())
        }
        Err(e) => Ok(
            json!({ "opened": false, "kind": format!("{:?}", e.kind()).to_lowercase() })
                .to_string(),
        ),
    }
}

fn parse_vault(id: &str) -> Result<VaultId, JsValue> {
    VaultId::parse(id).map_err(|e| fail("the vault id", e))
}

/// What a proposal says, without its id and time, as the native test compares them.
fn shape(p: &ProposedEdit) -> String {
    let hunks: Vec<_> = p
        .hunks
        .iter()
        .map(|h| (h.start, h.end, h.removed.clone(), h.inserted.clone()))
        .collect();
    format!(
        "{} {:?} {:?} {hunks:?}",
        p.path.as_str(),
        p.summary,
        p.change
    )
}

async fn shapes(vault: &Vault) -> Result<Vec<String>, JsValue> {
    let mut all: Vec<String> = vault
        .proposals(None)
        .await
        .map_err(|e| fail("the proposals", e))?
        .iter()
        .map(shape)
        .collect();
    all.sort();
    Ok(all)
}

/// The fixture notes that are not as the fixture wrote them.
async fn changed_notes(vault: &Vault) -> Result<Vec<String>, JsValue> {
    let mut changed = Vec::new();
    for (path, text) in FIXTURE {
        let id = vault
            .id_for_path(&VaultPath::new(path).map_err(|e| fail(path, e))?)
            .await
            .map_err(|e| fail(path, e))?;
        let now = match id {
            Some(id) => Some(vault.read_text(id).await.map_err(|e| fail(path, e))?),
            None => None,
        };
        if now.as_deref() != Some(text) {
            changed.push(path.to_owned());
        }
    }
    Ok(changed)
}

/// The bytes of a run's log, as [`Appended::bytes`] counts them: each body and kind.
async fn log_bytes(log: &impl Storage, run: &RunId) -> Result<(usize, usize), JsValue> {
    let events = log
        .load(run, Seq::ZERO)
        .await
        .map_err(|e| fail("load the log", e))?;
    let bytes = events.iter().map(|e| e.body.len() + e.kind.len()).sum();
    Ok((events.len(), bytes))
}

/// Whether the model was ever told that a call might not have taken effect.
async fn interrupted_with_answer(log: &impl Storage) -> Result<bool, JsValue> {
    let events = log
        .load(&run_id(RUN), Seq::ZERO)
        .await
        .map_err(|e| fail("load the log", e))?;
    for stored in events {
        if let Event::ToolCallInterrupted(i) = stored.decode().map_err(|e| fail("decode", e))?
            && i.answer.is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What each tool call of the run returned to the model, in log order. The script compares
/// them with the reference's: a note's modification time differs between the new vaults of
/// each kill point, so the answer's digest cannot be compared across them.
async fn tool_results(log: &impl Storage) -> Result<Vec<Value>, JsValue> {
    let events = log
        .load(&run_id(RUN), Seq::ZERO)
        .await
        .map_err(|e| fail("load the log", e))?;
    let mut out = Vec::new();
    for stored in events {
        if let Event::ToolCallFinished(f) = stored.decode().map_err(|e| fail("decode", e))? {
            let outcome = serde_json::to_value(&f.outcome).map_err(|e| fail("encode", e))?;
            out.push(json!({ "turn": f.turn, "index": f.index, "outcome": outcome }));
        }
    }
    Ok(out)
}

fn appended_json(a: &Appended) -> Value {
    json!({ "n": a.n, "kinds": a.kinds, "bytes": a.bytes })
}

/// The unbroken run of `script` in a new vault `vault`: its answer, its appends and
/// proposals, then a fork before each of its turns, and the fork before its last turn
/// resumed ("answer again").
#[wasm_bindgen]
pub async fn reference(
    vault: String,
    script: String,
    report: js_sys::Function,
) -> Result<String, JsValue> {
    let env = common::env();
    let id = parse_vault(&vault)?;
    let script = script_named(&script)?;
    let (vault, sqlite) = open_vault(id, &env).await?;
    for (path, text) in FIXTURE {
        vault
            .create_note(
                VaultPath::new(path).map_err(|e| fail(path, e))?,
                text.to_owned(),
            )
            .await
            .map_err(|e| fail(path, e))?;
    }
    vault
        .ready()
        .await
        .map_err(|e| fail("index the vault", e))?;
    let log = open_log(id, &sqlite).await?;
    let appends = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&appends);
    let switch = KillSwitch::new(log.clone(), None).on_append(Arc::new(move |a: &Appended| {
        seen.borrow_mut().push(appended_json(a));
    }));
    let agent = AgentLoop::with_probe(
        &vault,
        script.model(),
        switch,
        AgentSettings::default(),
        probe(&report),
    )
    .map_err(|e| fail("build the agent", e))?;
    let started = performance_now();
    let response = agent
        .start(run_id(RUN), script.prompt, Vec::new())
        .await
        .map_err(|e| fail("the run", e))?;
    let run_ms = performance_now() - started;
    // The run's appends; the forks below append through the same log.
    let run_appends = appends.borrow().clone();
    vault.ready().await.map_err(|e| fail("settle", e))?;
    let proposals = shapes(&vault).await?;
    let changed = changed_notes(&vault).await?;

    // A fork before each turn: the bytes it copies.
    let turns = u32::try_from(script.turns.len()).expect("few turns");
    let mut forks = Vec::new();
    for turn in 1..=turns {
        let to = run_id(&format!("fork-{turn}"));
        match agent.durable().fork(&run_id(RUN), turn, to.clone()).await {
            Ok(forked) => {
                let (events, bytes) = log_bytes(&log, &to).await?;
                forks.push(json!({
                    "turn": turn, "events": events, "bytes": bytes,
                    "dropped": forked.dropped.len(),
                }));
            }
            Err(e) => forks.push(json!({ "turn": turn, "error": e.to_string() })),
        }
    }
    // "Answer again": the fork before the last turn, resumed to its end.
    let again = run_id(&format!("fork-{turns}"));
    let answer_again = match agent.resume(again.clone()).await {
        Ok(r) => {
            let (events, bytes) = log_bytes(&log, &again).await?;
            json!({ "output": r.output(), "events": events, "bytes": bytes })
        }
        Err(e) => json!({ "error": e.to_string() }),
    };
    let (events, bytes) = log_bytes(&log, &run_id(RUN)).await?;
    Ok(json!({
        "output": response.output(),
        "results": tool_results(&log).await?,
        "appends": run_appends,
        "events": events,
        "bytes": bytes,
        "proposals": proposals,
        "changed": changed,
        "calls": script.calls().iter().map(|(t, i, tool)| json!([t, i, tool])).collect::<Vec<_>>(),
        "keyed": script.calls().iter().filter(|(_, _, tool)| robsidian_core::agent::TOOLS
            .iter()
            .any(|t| t.name == *tool && t.replay == robsidian_core::agent::ReplayClass::Keyed))
            .count(),
        "forks": forks,
        "answerAgain": answer_again,
        "runMs": run_ms,
    })
    .to_string())
}

/// The first process: a new vault `vault` with the fixture, and `script`'s run started on a
/// log that kills at `append` (before or after its commit). Tells the page `killed` then,
/// and never returns; it errs if the run ends first.
#[wasm_bindgen]
pub async fn first(
    vault: String,
    script: String,
    append: usize,
    after_commit: bool,
    report: js_sys::Function,
) -> Result<String, JsValue> {
    let env = common::env();
    let id = parse_vault(&vault)?;
    let script = script_named(&script)?;
    let (vault, sqlite) = open_vault(id, &env).await?;
    for (path, text) in FIXTURE {
        vault
            .create_note(
                VaultPath::new(path).map_err(|e| fail(path, e))?,
                text.to_owned(),
            )
            .await
            .map_err(|e| fail(path, e))?;
    }
    vault
        .ready()
        .await
        .map_err(|e| fail("index the vault", e))?;
    let log = open_log(id, &sqlite).await?;
    let at = KillAt {
        append,
        when: if after_commit {
            When::AfterCommit
        } else {
            When::BeforeCommit
        },
    };
    let on_kill = report.clone();
    let switch = KillSwitch::new(log, Some(at)).on_kill(Arc::new(move |at: &KillAt| {
        tell(
            &on_kill,
            &json!({ "type": "killed", "append": at.append, "after": at.when == When::AfterCommit }),
        );
    }));
    let agent = AgentLoop::with_probe(
        &vault,
        script.model(),
        switch,
        AgentSettings::default(),
        probe(&report),
    )
    .map_err(|e| fail("build the agent", e))?;
    let result = agent.start(run_id(RUN), script.prompt, Vec::new()).await;
    Err(fail("the run ended before the kill", format!("{result:?}")))
}

/// The second process, after the kill: opens the vault and the log again, resumes the run
/// (or starts it, when the kill came before its first event or after its last), and returns
/// what the script checks, with the times of the resume.
#[wasm_bindgen]
pub async fn second(
    vault: String,
    script: String,
    report: js_sys::Function,
) -> Result<String, JsValue> {
    let t0 = performance_now();
    let env = common::env();
    let id = parse_vault(&vault)?;
    let script = script_named(&script)?;
    let (vault, sqlite) = open_vault(id, &env).await?;
    let t_vault = performance_now();
    let log = open_log(id, &sqlite).await?;
    let t_log = performance_now();

    // The time of the commit of `RunResumed`, and of the first append after it: the first
    // live step's intent, durable.
    let resumed_at = Rc::new(Cell::new(None::<f64>));
    let live_at = Rc::new(Cell::new(None::<f64>));
    let live_kinds = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let (r, l, k) = (
        Rc::clone(&resumed_at),
        Rc::clone(&live_at),
        Rc::clone(&live_kinds),
    );
    let switch = KillSwitch::new(log.clone(), None).on_append(Arc::new(move |a: &Appended| {
        if a.kinds == [kind::RUN_RESUMED] {
            r.set(Some(performance_now()));
        } else if r.get().is_some() && l.get().is_none() {
            l.set(Some(performance_now()));
            k.borrow_mut().extend(a.kinds.iter().copied());
        }
    }));
    let agent = AgentLoop::with_probe(
        &vault,
        script.model(),
        switch,
        AgentSettings::default(),
        probe(&report),
    )
    .map_err(|e| fail("build the agent", e))?;
    let open = agent
        .open_runs()
        .await
        .map_err(|e| fail("open runs", e))?
        .contains(&run_id(RUN));
    let t_resume = performance_now();
    let response = if open {
        agent.resume(run_id(RUN)).await
    } else {
        agent.start(run_id(RUN), script.prompt, Vec::new()).await
    }
    .map_err(|e| fail("the resumed run", e))?;
    let t_end = performance_now();
    vault.ready().await.map_err(|e| fail("settle", e))?;
    let since = |t: Option<f64>| t.map(|t| t - t_resume);
    Ok(json!({
        "open": open,
        "output": response.output(),
        "proposals": shapes(&vault).await?,
        "changed": changed_notes(&vault).await?,
        "interruptedWithAnswer": interrupted_with_answer(&log).await?,
        "results": tool_results(&log).await?,
        "liveKinds": *live_kinds.borrow(),
        "ms": {
            "openVault": t_vault - t0,
            "openLog": t_log - t_vault,
            "resumeToResumed": since(resumed_at.get()),
            "resumeToLive": since(live_at.get()),
            "resumeToEnd": t_end - t_resume,
        },
    })
    .to_string())
}
