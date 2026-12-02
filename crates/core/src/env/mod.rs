//! The async model: what the core asks of its host, and the `Send` markers that are
//! `Send` natively and nothing on Wasm.
//!
//! The core never names an executor and never creates a thread. A host gives it an
//! [`Env`], which spawns tasks, runs blocking work, tells the time, sleeps, yields and
//! gives random bytes for ids.

use core::future::Future;
use core::pin::Pin;
use core::time::Duration;

use crate::api::Timestamp;
use crate::error::{Error, Result};

#[cfg(any(test, feature = "test-util"))]
mod manual;
#[cfg(any(test, feature = "test-util"))]
pub use manual::ManualEnv;

#[cfg(all(target_family = "wasm", target_feature = "atomics"))]
compile_error!("robsidian-core assumes single-threaded wasm; +atomics is not supported");

/// `Send` natively, nothing on Wasm. The `cfg` matches Rig's `WasmCompatSend`, so a
/// value that is `MaybeSend` here is also `WasmCompatSend` for Rig.
#[cfg(not(target_family = "wasm"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_family = "wasm"))]
impl<T: Send + ?Sized> MaybeSend for T {}
/// `Send` natively, nothing on Wasm. The `cfg` matches Rig's `WasmCompatSend`, so a
/// value that is `MaybeSend` here is also `WasmCompatSend` for Rig.
#[cfg(target_family = "wasm")]
pub trait MaybeSend {}
#[cfg(target_family = "wasm")]
impl<T: ?Sized> MaybeSend for T {}

/// `Sync` natively, nothing on Wasm.
#[cfg(not(target_family = "wasm"))]
pub trait MaybeSync: Sync {}
#[cfg(not(target_family = "wasm"))]
impl<T: Sync + ?Sized> MaybeSync for T {}
/// `Sync` natively, nothing on Wasm.
#[cfg(target_family = "wasm")]
pub trait MaybeSync {}
#[cfg(target_family = "wasm")]
impl<T: ?Sized> MaybeSync for T {}

/// A boxed future that is `Send` natively and need not be on Wasm.
#[cfg(not(target_family = "wasm"))]
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
/// A boxed future that is `Send` natively and need not be on Wasm.
#[cfg(target_family = "wasm")]
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// A boxed stream that is `Send` natively and need not be on Wasm.
#[cfg(not(target_family = "wasm"))]
pub type BoxStream<'a, T> = Pin<Box<dyn futures_core::Stream<Item = T> + Send + 'a>>;
/// A boxed stream that is `Send` natively and need not be on Wasm.
#[cfg(target_family = "wasm")]
pub type BoxStream<'a, T> = Pin<Box<dyn futures_core::Stream<Item = T> + 'a>>;

/// Blocking work handed to [`Env::spawn_blocking`].
#[cfg(not(target_family = "wasm"))]
pub type BlockingTask = Box<dyn FnOnce() + Send + 'static>;
/// Blocking work handed to [`Env::spawn_blocking`].
#[cfg(target_family = "wasm")]
pub type BlockingTask = Box<dyn FnOnce() + 'static>;

/// What the core asks of the host. Object-safe: the core holds it as `Arc<dyn Env>`.
///
/// | Implementation | Where |
/// |---|---|
/// | `TokioEnv` | core, feature `rt-tokio` (added by A-02) |
/// | `GpuiEnv` | `robsidian-desktop` |
/// | `WebEnv` | `robsidian-core-wasm` (P0-05b) |
/// | [`ManualEnv`] | core, feature `test-util` |
pub trait Env: MaybeSend + MaybeSync + 'static {
    /// Runs a background task to completion. Natively it may run on any thread.
    fn spawn(&self, task: BoxFuture<'static, ()>);

    /// Runs blocking work (SQLite calls, parsing a large batch of files) off the async
    /// threads. On Wasm it runs inline and then yields. The returned future resolves when
    /// the work is done, or when the host gives up on it.
    fn spawn_blocking(&self, work: BlockingTask) -> BoxFuture<'static, ()>;

    /// Wall-clock time in milliseconds since the Unix epoch.
    fn now(&self) -> Timestamp;

    /// Resolves after `duration`.
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()>;

    /// Gives way to the host's event loop, so that queued requests are handled. On the web
    /// this is a macrotask, not a microtask.
    fn yield_now(&self) -> BoxFuture<'static, ()>;

    /// Random bytes for ids and epochs. Never used for keys: crypto code takes its
    /// randomness from the OS through rencfs and `getrandom` (P4-04).
    fn fill_random(&self, buf: &mut [u8]);
}

/// Runs `work` through [`Env::spawn_blocking`] and returns its value.
///
/// # Errors
///
/// [`Error::Cancelled`] when the host dropped the work without running it to the end
/// (its runtime shut down, or the work panicked natively).
///
/// # Example
///
/// ```
/// # use std::time::Duration;
/// # use robsidian_core::api::Timestamp;
/// # use robsidian_core::env::{blocking, BlockingTask, BoxFuture, Env};
/// /// An `Env` that runs blocking work inline, as the web's does.
/// struct Inline;
/// impl Env for Inline {
///     fn spawn(&self, _task: BoxFuture<'static, ()>) {}
///     fn spawn_blocking(&self, work: BlockingTask) -> BoxFuture<'static, ()> {
///         work();
///         Box::pin(async {})
///     }
///     fn now(&self) -> Timestamp { Timestamp::from_millis(0) }
///     fn sleep(&self, _: Duration) -> BoxFuture<'static, ()> { Box::pin(async {}) }
///     fn yield_now(&self) -> BoxFuture<'static, ()> { Box::pin(async {}) }
///     fn fill_random(&self, buf: &mut [u8]) { buf.fill(7) }
/// }
///
/// let fut = blocking(&Inline, || 6 * 7);
/// # let mut fut = std::pin::pin!(fut);
/// # let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
/// # let std::task::Poll::Ready(answer) = fut.as_mut().poll(&mut cx) else { panic!() };
/// # assert_eq!(answer.unwrap(), 42);
/// ```
pub async fn blocking<T: MaybeSend + 'static>(
    env: &dyn Env,
    work: impl FnOnce() -> T + MaybeSend + 'static,
) -> Result<T> {
    let (tx, rx) = async_channel::bounded(1);
    env.spawn_blocking(Box::new(move || {
        // The receiver is alive until this future is dropped; if it is gone nobody wants
        // the value.
        let _ = tx.try_send(work());
    }))
    .await;
    rx.recv().await.map_err(|_| Error::Cancelled)
}
