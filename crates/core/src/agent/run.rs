//! The agent loop (docs/design/agent-loop.md): the twelve tools of [`TOOLS`] as Rig tools,
//! a Rig agent on the model the host gives, and rig-durable driving its runs over a log, so
//! that a run stopped by a crash or a reload goes on from its log and no tool call with a
//! committed result runs again.
//!
//! The model is any Rig completion model ([`DynModel`]): the on-device backends of P3-02 and
//! P3-03 plug in through P3-01's adapter, and tests use the scripted model of
//! [`script`](super::script) (feature `test-util`). Nothing here opens a connection.

use core::time::Duration;
use std::sync::Arc;

use rig_agent::AgentBuilder;
use rig_agent::run::PromptResponse;
use rig_core::DynModel;
use rig_core::completion::{Message, ToolAnnotations};
use rig_core::message::ToolName;
use rig_core::operation::Completion;
use rig_core::tool::{DynamicTool, ToolContext, ToolErrorKind, ToolExecutionError};
use rig_core::wasm_compat::WasmBoxedFuture;
use rig_durable::{
    BuildError, Clock, DurableAgent, DurableOptions, IdempotencyKey, RunError, RunId, RunInput,
    Storage,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::scope::{ToolCallKey, ToolError, ToolOutput, ToolScope};
use super::{
    BoardMoveCard, BoardRead, ProposeEdit, ReplayClass, TOOLS, TaskSetStatus, TasksList, ToolSpec,
    VaultCreateNote, VaultLink, VaultMoveNote, VaultQuery, VaultRead, VaultSearch, VaultTag,
};
use crate::api::ErrorCode;
use crate::env::Env;
use crate::vault::Vault;

/// The model calls a run may make when the settings name no other number. A tool call
/// takes one model call, and the answer one more.
pub const DEFAULT_MAX_TURNS: usize = 16;

/// The lease owner of every run. One process holds a vault, and on the web one worker
/// holds the log's OPFS pool, so a stable owner that takes its own lease back at once after
/// a crash is safe (rig-durable's design, section 11).
pub const LEASE_OWNER: &str = "robsidian-agent";

/// The system prompt when the settings give none.
pub const DEFAULT_PREAMBLE: &str = "You are the assistant inside a Markdown notes app. You \
    reach the user's notes only through the tools. Read before you change anything. A change \
    is a proposal the user reviews: say what you proposed, and do not claim a note was \
    changed. Answer briefly.";

/// How a [`AgentLoop`] builds its agent. Built from [`Default`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AgentSettings {
    /// The system prompt. Recorded in each new run, so a run keeps the one it started with.
    pub preamble: String,
    /// The most model calls in one run, Rig's `default_max_turns`. Recorded in each new run.
    pub max_turns: usize,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            preamble: DEFAULT_PREAMBLE.to_owned(),
            max_turns: DEFAULT_MAX_TURNS,
        }
    }
}

impl AgentSettings {
    /// The same settings with `preamble` as the system prompt.
    #[must_use]
    pub fn with_preamble(mut self, preamble: impl Into<String>) -> Self {
        self.preamble = preamble.into();
        self
    }

    /// The same settings with at most `turns` model calls in a run.
    #[must_use]
    pub fn with_max_turns(mut self, turns: usize) -> Self {
        self.max_turns = turns;
        self
    }
}

/// Told when a tool call starts to run, with the tool's name and the call's key. Tests
/// count the runs of each call with it ([`AgentLoop::with_probe`], feature `test-util`).
#[cfg(not(target_family = "wasm"))]
pub type ToolProbe = Arc<dyn Fn(&str, &str) + Send + Sync>;
/// Told when a tool call starts to run, with the tool's name and the call's key. Tests
/// count the runs of each call with it ([`AgentLoop::with_probe`], feature `test-util`).
#[cfg(target_family = "wasm")]
pub type ToolProbe = Arc<dyn Fn(&str, &str)>;

/// The agent loop of one vault: its tools, the model and the run log.
///
/// Every run is a rig-durable run: each model call and tool call is appended to the log
/// before it takes effect, and each outcome before it is used. After a crash or a reload,
/// [`open_runs`](Self::open_runs) lists the runs that were cut off and
/// [`resume`](Self::resume) goes on with each. The steps in the log are not run again. A
/// call cut off while it ran is run again with the same idempotency key: every tool is a
/// read or a keyed proposal, so that makes no second effect (agent-tools.md, decision 9).
///
/// [`durable`](Self::durable) gives the rest of rig-durable's API: streaming, `suspend`,
/// `abandon`, `fork` and `delete`.
pub struct AgentLoop<S> {
    durable: DurableAgent<S>,
}

impl<S: Storage> AgentLoop<S> {
    /// The loop for `vault`, its runs driven by `model` and kept in `log`.
    ///
    /// Open the log only while this process holds the vault (natively its lock, on the web
    /// its Web Lock as the leader): the lease owner is the same in every process, and takes
    /// its own lease back at once after a crash.
    ///
    /// Once P3-04 is merged, AI must be on for the vault (agent-tools.md).
    ///
    /// # Errors
    ///
    /// rig-durable's [`BuildError`]; the agent built here has no hooks and no dynamic
    /// context, so it is not expected.
    pub fn new(
        vault: &Vault,
        model: impl Into<DynModel<Completion>>,
        log: S,
        settings: AgentSettings,
    ) -> Result<Self, BuildError> {
        Self::build(vault, model.into(), log, settings, None)
    }

    /// [`new`](Self::new), with `probe` told of every tool call as it starts to run.
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new).
    #[cfg(feature = "test-util")]
    pub fn with_probe(
        vault: &Vault,
        model: impl Into<DynModel<Completion>>,
        log: S,
        settings: AgentSettings,
        probe: ToolProbe,
    ) -> Result<Self, BuildError> {
        Self::build(vault, model.into(), log, settings, Some(probe))
    }

    #[cfg_attr(
        target_family = "wasm",
        allow(clippy::arc_with_non_send_sync, reason = "single-threaded Wasm")
    )]
    fn build(
        vault: &Vault,
        model: DynModel<Completion>,
        log: S,
        settings: AgentSettings,
        probe: Option<ToolProbe>,
    ) -> Result<Self, BuildError> {
        let scope = Arc::new(ToolScope::new(vault.clone()));
        let agent = AgentBuilder::new(model)
            .preamble(settings.preamble)
            .dynamic_tools(rig_tools(&scope, probe))
            .default_max_turns(settings.max_turns)
            .build();
        let options = DurableOptions::default()
            .with_owner(LEASE_OWNER)
            .with_reclaim_own_leases(true)
            .with_clock(Arc::new(EnvClock(vault.env_handle())));
        Ok(Self {
            durable: DurableAgent::new(agent, log, options)?,
        })
    }

    /// Starts run `run` with `prompt` after `history`, the chat so far. A retried start with
    /// the same id and input finds the run: it resumes it, or returns its answer if it
    /// finished.
    ///
    /// # Errors
    ///
    /// rig-durable's [`RunError`]: a failed run, a storage error, an id reused with another
    /// input.
    pub async fn start(
        &self,
        run: RunId,
        prompt: impl Into<Message>,
        history: Vec<Message>,
    ) -> Result<PromptResponse, RunError> {
        let input = RunInput::new(prompt).with_history(history);
        // Boxed: rig-durable's run future is tens of kilobytes.
        Box::pin(self.durable.start(run, input, ToolContext::new())).await
    }

    /// Goes on with run `run` from its log, to its end.
    ///
    /// # Errors
    ///
    /// rig-durable's [`RunError`]: as [`start`](Self::start), and a log this build cannot
    /// replay, or a run of another model.
    pub async fn resume(&self, run: RunId) -> Result<PromptResponse, RunError> {
        Box::pin(self.durable.resume(run, ToolContext::new())).await
    }

    /// The runs a crash or a reload cut off, for the host to resume at start-up.
    ///
    /// # Errors
    ///
    /// A storage error.
    pub async fn open_runs(&self) -> Result<Vec<RunId>, RunError> {
        self.durable.open_runs().await
    }

    /// rig-durable's agent, for the rest of its API.
    pub fn durable(&self) -> &DurableAgent<S> {
        &self.durable
    }
}

/// rig-durable's clock on the vault's `Env`: the browser's clock and timers on the web, the
/// host's natively, and a test's `ManualEnv` in tests. It decides only when a lease may be
/// taken over, how long a failed model call waits, and the time stamped on each event.
struct EnvClock(Arc<dyn Env>);

impl Clock for EnvClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.0.now().as_millis()).unwrap_or(0)
    }

    fn sleep(&self, ms: u64) -> WasmBoxedFuture<'static, ()> {
        self.0.sleep(Duration::from_millis(ms))
    }
}

/// What Rig is told a tool does. A read is read-only; a keyed proposal is idempotent: a
/// second call with its key returns the first call's proposal. rig-durable runs either again
/// after a crash cut it off, with the same key (its design, section 7). Neither destroys
/// anything nor reaches outside the device.
fn annotations(spec: &ToolSpec) -> ToolAnnotations {
    let base = ToolAnnotations::default()
        .with_destructive(false)
        .with_open_world(false);
    match spec.replay {
        ReplayClass::Read => base.with_read_only(true),
        ReplayClass::Keyed => base.with_read_only(false).with_idempotent(true),
    }
}

/// The tools of [`TOOLS`] as Rig tools, each calling [`dispatch`] with the call's
/// idempotency key.
fn rig_tools(scope: &Arc<ToolScope>, probe: Option<ToolProbe>) -> Vec<DynamicTool> {
    TOOLS
        .iter()
        .map(move |spec| {
            let name = ToolName::new(spec.name).expect("the tools' names are not empty");
            let parameters: Value =
                serde_json::from_str(spec.schema).expect("the tools' schemas are JSON");
            let tool = spec.name;
            let scope = Arc::clone(scope);
            let probe = probe.clone();
            DynamicTool::new_with_context(
                name,
                spec.description,
                parameters,
                move |context: &mut ToolContext, args: Value| {
                    let key = call_key(context);
                    let scope = Arc::clone(&scope);
                    if let (Some(probe), Ok(key)) = (&probe, &key) {
                        probe(tool, key.as_str());
                    }
                    Box::pin(async move {
                        let key = key?;
                        dispatch(&scope, tool, &key, args)
                            .await
                            .map(|out| rig_core::tool::ToolOutput::text(out.text()))
                            .map_err(|e| rig_error(&e))
                    })
                },
            )
            .with_annotations(annotations(spec))
        })
        .collect()
}

/// The call's idempotency key, which rig-durable puts in the context of every attempt.
fn call_key(context: &ToolContext) -> Result<ToolCallKey, ToolExecutionError> {
    let key = context
        .get::<IdempotencyKey>()
        .ok()
        .flatten()
        .ok_or_else(|| {
            ToolExecutionError::other("the tool call has no idempotency key").with_retryable(false)
        })?;
    ToolCallKey::new(key.to_string()).map_err(|e| rig_error(&e))
}

/// A tool's failure as Rig records it. The model sees the tool's plain words, which hold no
/// id and no note text; the core's code goes along for the host.
fn rig_error(error: &ToolError) -> ToolExecutionError {
    let kind = match error.code() {
        None => ToolErrorKind::InvalidArgs,
        Some(ErrorCode::File | ErrorCode::Folder) => ToolErrorKind::NotFound,
        Some(ErrorCode::OutOfReach | ErrorCode::ReadOnlyVault | ErrorCode::TooManyProposals) => {
            ToolErrorKind::PermissionDenied
        }
        Some(_) => ToolErrorKind::Other,
    };
    let rig = ToolExecutionError::new(kind, error.message()).with_retryable(false);
    match error.code() {
        Some(code) => rig.with_code(code.as_str()),
        None => rig,
    }
}

/// Reads a tool's arguments: unknown fields are refused, as the schemas say.
fn args<T: DeserializeOwned>(args: Value) -> Result<T, ToolError> {
    serde_json::from_value(args)
        .map_err(|e| ToolError::plain(&format!("the arguments do not fit the tool: {e}")))
}

/// Runs the tool named `tool` (a name of [`TOOLS`]) with the model's JSON arguments and the
/// call's key.
///
/// # Errors
///
/// A [`ToolError`] the model can act on: arguments that do not fit the tool, or the tool's
/// own refusal.
pub async fn dispatch(
    scope: &ToolScope,
    tool: &str,
    key: &ToolCallKey,
    json: Value,
) -> Result<ToolOutput, ToolError> {
    match tool {
        VaultSearch::NAME => VaultSearch.call(scope, key, args(json)?).await,
        VaultRead::NAME => VaultRead.call(scope, key, args(json)?).await,
        ProposeEdit::NAME => ProposeEdit.call(scope, key, args(json)?).await,
        VaultTag::NAME => VaultTag.call(scope, key, args(json)?).await,
        VaultLink::NAME => VaultLink.call(scope, key, args(json)?).await,
        VaultCreateNote::NAME => VaultCreateNote.call(scope, key, args(json)?).await,
        VaultMoveNote::NAME => VaultMoveNote.call(scope, key, args(json)?).await,
        TasksList::NAME => TasksList.call(scope, key, args(json)?).await,
        BoardRead::NAME => BoardRead.call(scope, key, args(json)?).await,
        VaultQuery::NAME => VaultQuery.call(scope, key, args(json)?).await,
        TaskSetStatus::NAME => TaskSetStatus.call(scope, key, args(json)?).await,
        BoardMoveCard::NAME => BoardMoveCard.call(scope, key, args(json)?).await,
        _ => Err(ToolError::plain("there is no tool of that name")),
    }
}
