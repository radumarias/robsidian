//! The kill hook of the agent loop's tests (feature `test-util`, docs/design/agent-loop.md,
//! "The kill test"): a run log that stops the process at a chosen append.
//!
//! [`KillSwitch`] wraps a rig-durable [`Storage`] and counts the appends through it. At the
//! chosen one it "kills the process": before the append commits, or right after it
//! committed, it tells the test and never returns, and from then on no call through it
//! returns. The test then drops the run's future (natively) or reloads the page or
//! terminates the worker (in the browser), and resumes on a new storage over the same
//! file. Every append of a run is a commit point, so killing at each one, before and after
//! its commit, cuts the run at every step: during a model call or a tool call, after its
//! intent and before its effect, after its effect and before its outcome, and between
//! steps.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rig_core::wasm_compat::WasmBoxedFuture as BoxFuture;
use rig_durable::{
    Acquired, Fence, Lease, NewEvent, RunId, Seq, Storage, StorageError, StoredEvent,
};

/// When, around its append, a kill stops the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Before the append commits: its events are not in the log.
    BeforeCommit,
    /// Right after the append committed, before anyone hears of it.
    AfterCommit,
}

/// Where a [`KillSwitch`] stops the process: at its `append`-th append (from 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KillAt {
    /// Which append, counted from 1 through this switch.
    pub append: usize,
    /// Before or after it commits.
    pub when: When,
}

/// One committed append, as [`KillSwitch::on_append`] hears of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appended {
    /// Which append, counted from 1 through this switch.
    pub n: usize,
    /// The kinds of its events, in order.
    pub kinds: Vec<&'static str>,
    /// The bytes of its events: each body and kind.
    pub bytes: usize,
}

/// A hook a switch calls.
#[cfg(not(target_family = "wasm"))]
pub type Hook<T> = Arc<dyn Fn(&T) + Send + Sync>;
/// A hook a switch calls.
#[cfg(target_family = "wasm")]
pub type Hook<T> = Arc<dyn Fn(&T)>;

struct State {
    at: Option<KillAt>,
    appends: AtomicUsize,
    dead: AtomicBool,
    on_append: Option<Hook<Appended>>,
    on_kill: Option<Hook<KillAt>>,
}

/// A run log that kills the process at a chosen append. See the module's docs.
pub struct KillSwitch<S> {
    inner: S,
    state: State,
}

impl<S: Storage> KillSwitch<S> {
    /// `inner`, killed at `at`, or never with `None`.
    pub fn new(inner: S, at: Option<KillAt>) -> Self {
        Self {
            inner,
            state: State {
                at,
                appends: AtomicUsize::new(0),
                dead: AtomicBool::new(false),
                on_append: None,
                on_kill: None,
            },
        }
    }

    /// The same switch, calling `hook` after each append that committed and returns.
    #[must_use]
    pub fn on_append(mut self, hook: Hook<Appended>) -> Self {
        self.state.on_append = Some(hook);
        self
    }

    /// The same switch, calling `hook` when it kills.
    #[must_use]
    pub fn on_kill(mut self, hook: Hook<KillAt>) -> Self {
        self.state.on_kill = Some(hook);
        self
    }

    /// Whether it has killed.
    pub fn killed(&self) -> bool {
        self.state.dead.load(Ordering::SeqCst)
    }

    /// The appends so far, the one it killed at included.
    pub fn appends(&self) -> usize {
        self.state.appends.load(Ordering::SeqCst)
    }

    /// The storage it wraps.
    pub fn inner(&self) -> &S {
        &self.inner
    }

    fn kill(&self, at: KillAt) {
        self.state.dead.store(true, Ordering::SeqCst);
        if let Some(hook) = &self.state.on_kill {
            hook(&at);
        }
    }
}

/// What a dead process does: nothing, ever.
fn dead<'a, T: 'a>() -> BoxFuture<'a, T> {
    Box::pin(std::future::pending())
}

impl<S: Storage> Storage for KillSwitch<S> {
    fn append<'a>(
        &'a self,
        run: &'a RunId,
        fence: &'a Fence,
        after: Seq,
        events: &'a [NewEvent],
    ) -> BoxFuture<'a, Result<Seq, StorageError>> {
        if self.killed() {
            return dead();
        }
        let n = self.state.appends.fetch_add(1, Ordering::SeqCst) + 1;
        let here = |when| self.state.at == Some(KillAt { append: n, when });
        if here(When::BeforeCommit) {
            self.kill(KillAt {
                append: n,
                when: When::BeforeCommit,
            });
            return dead();
        }
        let after_commit = here(When::AfterCommit);
        Box::pin(async move {
            let result = self.inner.append(run, fence, after, events).await;
            if after_commit {
                self.kill(KillAt {
                    append: n,
                    when: When::AfterCommit,
                });
                return std::future::pending().await;
            }
            if result.is_ok()
                && let Some(hook) = &self.state.on_append
            {
                hook(&Appended {
                    n,
                    kinds: events.iter().map(|e| e.kind).collect(),
                    bytes: events.iter().map(|e| e.body.len() + e.kind.len()).sum(),
                });
            }
            result
        })
    }

    fn load<'a>(
        &'a self,
        run: &'a RunId,
        after: Seq,
    ) -> BoxFuture<'a, Result<Vec<StoredEvent>, StorageError>> {
        if self.killed() {
            return dead();
        }
        self.inner.load(run, after)
    }

    fn acquire<'a>(
        &'a self,
        run: &'a RunId,
        owner: &'a str,
        ttl_ms: u64,
        now_ms: u64,
        reclaim: bool,
    ) -> BoxFuture<'a, Result<Acquired, StorageError>> {
        if self.killed() {
            return dead();
        }
        self.inner.acquire(run, owner, ttl_ms, now_ms, reclaim)
    }

    fn renew<'a>(
        &'a self,
        lease: &'a Lease,
        ttl_ms: u64,
        now_ms: u64,
    ) -> BoxFuture<'a, Result<Option<Lease>, StorageError>> {
        if self.killed() {
            return dead();
        }
        self.inner.renew(lease, ttl_ms, now_ms)
    }

    fn release<'a>(&'a self, lease: &'a Lease) -> BoxFuture<'a, Result<(), StorageError>> {
        if self.killed() {
            return dead();
        }
        self.inner.release(lease)
    }

    fn delete<'a>(&'a self, run: &'a RunId) -> BoxFuture<'a, Result<(), StorageError>> {
        if self.killed() {
            return dead();
        }
        self.inner.delete(run)
    }

    fn open_runs(&self) -> BoxFuture<'_, Result<Vec<RunId>, StorageError>> {
        if self.killed() {
            return dead();
        }
        self.inner.open_runs()
    }
}
