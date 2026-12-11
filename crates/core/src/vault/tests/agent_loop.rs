//! The agent loop (row P3-07, docs/design/agent-loop.md, "The kill test"): a run killed at
//! any step resumes, and no tool runs twice. Natively, on rig-durable's SQLite log in a
//! file, with the kill hook of `agent::kill`; the browser half is
//! `scripts/agent-browser/run.mjs`.
//!
//! Each scripted run is first run unbroken, as the reference. Then, for every append the
//! reference made and on both sides of its commit, a new device starts the run with the
//! log killed there: the run's future is dropped, the log's connection closed and the vault
//! killed, as a crash leaves them. The vault and the log are opened again and the run is
//! resumed (or started again, when the kill came before its first event: the host retries
//! its `start`). The resumed run must end with the reference's answer, which digests every
//! tool result the model saw; every tool call must have run once, except the one call the
//! kill cut off between its intent and its outcome, which runs again under the same key;
//! every call's proposal must be made once; and no note may change.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::future::{Either, select};
use rig_durable::{Event, RunId, Seq, SqliteStorage, Storage, kind};

use super::{Backend, Device, env};
use crate::agent::kill::{Appended, KillAt, KillSwitch, When};
use crate::agent::script::{self, FIXTURE, Script};
use crate::agent::{AgentLoop, AgentSettings, ToolProbe};
use crate::api::{ProposedEdit, VaultPath};

/// The tool calls that ran, as `(tool, key)`, in order.
#[derive(Clone, Default)]
struct Ran(Arc<Mutex<Vec<(String, String)>>>);

impl Ran {
    fn probe(&self) -> ToolProbe {
        let ran = self.clone();
        Arc::new(move |tool: &str, key: &str| {
            ran.0
                .lock()
                .unwrap()
                .push((tool.to_owned(), key.to_owned()));
        })
    }

    fn take(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

/// The appends that committed, in order.
#[derive(Clone, Default)]
struct Appends(Arc<Mutex<Vec<Appended>>>);

impl Appends {
    fn hook(&self) -> crate::agent::kill::Hook<Appended> {
        let all = self.clone();
        Arc::new(move |a: &Appended| all.0.lock().unwrap().push(a.clone()))
    }

    fn all(&self) -> Vec<Appended> {
        self.0.lock().unwrap().clone()
    }
}

/// `(turn, index)` of a key `{run}/{start}/{turn}/{index}`.
fn call_of(key: &str) -> (u32, u32) {
    let mut parts = key.rsplit('/');
    let index = parts.next().unwrap().parse().unwrap();
    let turn = parts.next().unwrap().parse().unwrap();
    (turn, index)
}

/// A new directory for a log file.
fn log_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "robsidian-agent-loop-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A device whose vault holds the fixture notes.
fn seeded(seed: u64) -> Device {
    let d = Device::new(&env(seed), Backend::Colocated);
    for (path, text) in FIXTURE {
        d.create(path, text);
    }
    d.settle();
    d
}

fn open_log(dir: &std::path::Path) -> SqliteStorage {
    crate::agent::log::open_file(dir).expect("open the log")
}

fn run_id() -> RunId {
    RunId::new("chat-1").unwrap()
}

/// What a proposal says, without its id and time.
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

fn shapes(d: &Device) -> Vec<String> {
    let mut all: Vec<String> = d
        .run(d.vault.proposals(None))
        .unwrap()
        .iter()
        .map(shape)
        .collect();
    all.sort();
    all
}

/// The fixture notes are as they were: every change stayed a proposal.
fn notes_untouched(d: &Device) {
    for (path, text) in FIXTURE {
        let id = d
            .run(d.vault.id_for_path(&VaultPath::new(path).unwrap()))
            .unwrap()
            .unwrap_or_else(|| panic!("{path} is gone"));
        assert_eq!(d.text(id), text, "{path} changed");
    }
}

/// The events of the run.
fn events(log: &SqliteStorage) -> Vec<Event> {
    futures_executor::block_on(log.load(&run_id(), Seq::ZERO))
        .unwrap()
        .iter()
        .map(|e| e.decode().expect("an event this build reads"))
        .collect()
}

struct Reference {
    output: String,
    appends: Vec<Appended>,
    proposals: Vec<String>,
}

fn reference(script: &Arc<Script>) -> Reference {
    let d = seeded(0x7307);
    let dir = log_dir();
    let ran = Ran::default();
    let appends = Appends::default();
    let log = KillSwitch::new(open_log(&dir), None).on_append(appends.hook());
    let agent = AgentLoop::with_probe(
        &d.vault,
        script.model(),
        log,
        AgentSettings::default(),
        ran.probe(),
    )
    .unwrap();
    let response = d
        .run(agent.start(run_id(), script.prompt, Vec::new()))
        .unwrap_or_else(|e| panic!("{}: {e}", script.name));
    d.settle();
    let ran = ran.take();
    let calls = script.calls();
    assert_eq!(ran.len(), calls.len(), "{}: {ran:?}", script.name);
    for ((tool, key), (turn, index, scripted)) in ran.iter().zip(&calls) {
        assert_eq!((tool.as_str(), call_of(key)), (*scripted, (*turn, *index)));
    }
    // Every tool call succeeded: the script fits the fixture.
    for event in events(agent.durable().storage().inner()) {
        if let Event::ToolCallFinished(f) = event {
            match f.outcome {
                rig_durable::ToolOutcome::Returned(result) => assert!(
                    result.is_success(),
                    "{}: call {}/{} failed: {result:?}",
                    script.name,
                    f.turn,
                    f.index
                ),
                other => panic!("{other:?}"),
            }
        }
    }
    let proposals = shapes(&d);
    let keyed = calls
        .iter()
        .filter(|(_, _, tool)| {
            crate::agent::TOOLS
                .iter()
                .any(|t| t.name == *tool && t.replay == crate::agent::ReplayClass::Keyed)
        })
        .count();
    assert_eq!(
        proposals.len(),
        keyed,
        "{}: one proposal per call",
        script.name
    );
    notes_untouched(&d);
    let _ = std::fs::remove_dir_all(dir);
    Reference {
        output: response.output(),
        appends: appends.all(),
        proposals,
    }
}

/// Kills the run of `script` at `at`, restarts, resumes, and checks the run against the
/// reference.
fn killed_at(script: &Arc<Script>, reference: &Reference, at: KillAt, seed: u64) {
    let what = format!(
        "{} killed at append {} {:?}",
        script.name, at.append, at.when
    );
    let mut d = seeded(seed);
    let dir = log_dir();
    let ran = Ran::default();

    // The first process: killed at `at`.
    {
        let (tx, rx) = async_channel::bounded::<()>(1);
        let log = KillSwitch::new(open_log(&dir), Some(at)).on_kill(Arc::new(move |_| {
            let _ = tx.try_send(());
        }));
        let agent = AgentLoop::with_probe(
            &d.vault,
            script.model(),
            log,
            AgentSettings::default(),
            ran.probe(),
        )
        .unwrap();
        let start = Box::pin(agent.start(run_id(), script.prompt, Vec::new()));
        let killed = Box::pin(rx.recv());
        match d.run(select(start, killed)) {
            Either::Right(_) => {}
            Either::Left((result, _)) => panic!("{what}: the run ended first: {result:?}"),
        }
    }
    let before = ran.take();
    // The device dies with it, and starts again on the same files, state and log.
    d.restart();

    // The second process.
    let log = KillSwitch::new(open_log(&dir), None);
    let agent = AgentLoop::with_probe(
        &d.vault,
        script.model(),
        log,
        AgentSettings::default(),
        ran.probe(),
    )
    .unwrap();
    let committed = match at.when {
        When::BeforeCommit => at.append - 1,
        When::AfterCommit => at.append,
    };
    let open = d.run(agent.open_runs()).unwrap();
    let finished = committed == reference.appends.len();
    assert_eq!(
        open.contains(&run_id()),
        committed > 0 && !finished,
        "{what}: open runs {open:?}"
    );
    let response = if open.contains(&run_id()) {
        d.run(agent.resume(run_id()))
    } else {
        // Cut off before its first event, or after its last: the host retries its start,
        // which starts it, or finds it finished.
        d.run(agent.start(run_id(), script.prompt, Vec::new()))
    }
    .unwrap_or_else(|e| panic!("{what}: {e}"));
    d.settle();
    let after = ran.take();

    assert_eq!(response.output(), reference.output, "{what}: the answer");

    calls_ran_once(&what, script, reference, committed, &before, &after);

    // Every proposal once, and no note changed.
    assert_eq!(shapes(&d), reference.proposals, "{what}: the proposals");
    notes_untouched(&d);
    // The model was never told that a call might not have taken effect.
    for event in events(agent.durable().storage().inner()) {
        if let Event::ToolCallInterrupted(i) = event {
            assert!(i.answer.is_none(), "{what}: interrupted with an answer");
        }
    }
    drop(agent);
    let _ = std::fs::remove_dir_all(dir);
}

/// Every tool call ran once, except the one call the kill cut off between its intent and
/// its outcome, which ran once more under the same key; and no call whose outcome was in
/// the log ran after the kill. `before` and `after` are the calls that ran in each process.
fn calls_ran_once(
    what: &str,
    script: &Script,
    reference: &Reference,
    committed: usize,
    before: &[(String, String)],
    after: &[(String, String)],
) {
    // The call the kill cut off between its intent and its outcome, if any.
    let started_before = reference.appends[..committed]
        .iter()
        .filter(|a| a.kinds == [kind::TOOL_CALL_STARTED])
        .count();
    let finished_before = reference.appends[..committed]
        .iter()
        .filter(|a| a.kinds == [kind::TOOL_CALL_FINISHED])
        .count();
    let calls = script.calls();
    let cut = (started_before > finished_before).then(|| {
        let (turn, index, _) = calls[started_before - 1];
        (turn, index)
    });
    let mut runs: BTreeMap<(u32, u32), Vec<&str>> = BTreeMap::new();
    for (_, key) in before.iter().chain(after) {
        runs.entry(call_of(key)).or_default().push(key);
    }
    for (turn, index, tool) in &calls {
        let keys = runs.get(&(*turn, *index)).cloned().unwrap_or_default();
        let ran_before = before
            .iter()
            .filter(|(_, k)| call_of(k) == (*turn, *index))
            .count();
        if cut == Some((*turn, *index)) {
            // Cut off: it ran before the kill (its outcome lost) or not, and runs again
            // after it under the same key.
            assert!(
                keys.len() == ran_before + 1 && keys.iter().all(|k| *k == keys[0]),
                "{what}: the cut-off {tool} ran {keys:?}"
            );
        } else {
            assert_eq!(
                keys.len(),
                1,
                "{what}: {tool} ({turn}/{index}) ran {keys:?}"
            );
        }
    }
    // No call whose outcome was in the log ran after the kill.
    for (_, key) in after {
        let call = call_of(key);
        let position = calls.iter().position(|(t, i, _)| (*t, *i) == call).unwrap();
        assert!(
            position >= finished_before,
            "{what}: {key} ran again after its outcome was logged"
        );
    }
}

fn every_step(script: Script) {
    let script = Arc::new(script);
    let reference = reference(&script);
    let mut seed = 0x7307_0000;
    for append in 1..=reference.appends.len() {
        for when in [When::BeforeCommit, When::AfterCommit] {
            seed += 1;
            killed_at(&script, &reference, KillAt { append, when }, seed);
        }
    }
}

#[test]
fn a_short_run_killed_at_any_step_resumes_and_no_tool_runs_twice() {
    every_step(script::short());
}

#[test]
fn an_edit_run_killed_at_any_step_resumes_and_no_tool_runs_twice() {
    every_step(script::edit());
}

#[test]
fn the_longest_run_killed_at_any_step_resumes_and_no_tool_runs_twice() {
    every_step(script::longest());
}
