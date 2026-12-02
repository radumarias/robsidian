//! A deterministic [`Env`] for tests: time moves only when the test says, spawned tasks run
//! only when the test drives them, and random bytes come from a seed.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use core::time::Duration;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{BlockingTask, BoxFuture, Env};
use crate::api::Timestamp;

/// A deterministic [`Env`] for tests (feature `test-util`).
///
/// - `spawn` queues the task; [`ManualEnv::run_pending`] polls each queued task once.
/// - `spawn_blocking` runs the work inline.
/// - `now` is a clock the test sets with [`ManualEnv::advance`].
/// - `sleep` resolves once the clock has reached its deadline.
/// - `yield_now` is `Pending` once.
/// - `fill_random` is a `SplitMix64` generator seeded by [`ManualEnv::new`].
pub struct ManualEnv {
    now_ms: Arc<AtomicI64>,
    rng: Mutex<u64>,
    tasks: Mutex<Vec<BoxFuture<'static, ()>>>,
}

impl ManualEnv {
    /// A new environment with the clock at `0` and random bytes from `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            now_ms: Arc::new(AtomicI64::new(0)),
            rng: Mutex::new(seed),
            tasks: Mutex::new(Vec::new()),
        }
    }

    /// Moves the clock forward.
    pub fn advance(&self, by: Duration) {
        let ms = i64::try_from(by.as_millis()).unwrap_or(i64::MAX);
        self.now_ms.fetch_add(ms, Ordering::SeqCst);
    }

    /// Polls every queued task once and returns how many are still pending. Tasks spawned
    /// while polling are queued for the next call.
    pub fn run_pending(&self) -> usize {
        let queued = core::mem::take(&mut *lock(&self.tasks));
        let mut cx = Context::from_waker(Waker::noop());
        let mut still_pending: Vec<_> = queued
            .into_iter()
            .filter_map(|mut task| task.as_mut().poll(&mut cx).is_pending().then_some(task))
            .collect();
        let mut tasks = lock(&self.tasks);
        still_pending.append(&mut tasks);
        *tasks = still_pending;
        tasks.len()
    }

    /// Polls `future` to completion, running queued tasks between polls. Returns `None`
    /// when it is still pending after `max_rounds` rounds, for example because it sleeps
    /// and the clock was not advanced.
    pub fn run_until<F: Future>(&self, future: F, max_rounds: usize) -> Option<F::Output> {
        let mut future = core::pin::pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..max_rounds {
            if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                return Some(value);
            }
            self.run_pending();
        }
        None
    }

    fn next_u64(&self) -> u64 {
        let mut state = lock(&self.rng);
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Env for ManualEnv {
    fn spawn(&self, task: BoxFuture<'static, ()>) {
        lock(&self.tasks).push(task);
    }

    fn spawn_blocking(&self, work: BlockingTask) -> BoxFuture<'static, ()> {
        work();
        Box::pin(async {})
    }

    fn now(&self) -> Timestamp {
        Timestamp::from_millis(self.now_ms.load(Ordering::SeqCst))
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        let deadline = self
            .now()
            .as_millis()
            .saturating_add(i64::try_from(duration.as_millis()).unwrap_or(i64::MAX));
        Box::pin(Sleep {
            deadline,
            clock: Arc::clone(&self.now_ms),
        })
    }

    fn yield_now(&self) -> BoxFuture<'static, ()> {
        Box::pin(YieldNow { yielded: false })
    }

    fn fill_random(&self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            let bytes = self.next_u64().to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }
}

struct YieldNow {
    yielded: bool,
}

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.yielded {
            Poll::Ready(())
        } else {
            self.yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

struct Sleep {
    deadline: i64,
    clock: Arc<AtomicI64>,
}

impl Future for Sleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        // No waker is registered: the test drives polling with `run_pending`/`run_until`
        // after it moves the clock.
        if self.clock.load(Ordering::SeqCst) >= self.deadline {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::blocking;

    #[test]
    fn random_bytes_follow_the_seed() {
        let (mut first, mut same_seed, mut other_seed) = ([0u8; 13], [0u8; 13], [0u8; 13]);
        ManualEnv::new(1).fill_random(&mut first);
        ManualEnv::new(1).fill_random(&mut same_seed);
        ManualEnv::new(2).fill_random(&mut other_seed);
        assert_eq!(first, same_seed);
        assert_ne!(first, other_seed);
    }

    #[test]
    fn sleep_waits_for_the_clock() {
        let env = ManualEnv::new(0);
        let sleep = env.sleep(Duration::from_millis(10));
        let mut sleep = core::pin::pin!(sleep);
        let mut cx = Context::from_waker(Waker::noop());
        assert!(sleep.as_mut().poll(&mut cx).is_pending());
        env.advance(Duration::from_millis(10));
        assert_eq!(env.now(), Timestamp::from_millis(10));
        assert!(sleep.as_mut().poll(&mut cx).is_ready());
    }

    #[test]
    fn spawned_tasks_run_when_driven() {
        let env = ManualEnv::new(0);
        let (tx, rx) = async_channel::bounded(1);
        let yielded = env.yield_now();
        env.spawn(Box::pin(async move {
            yielded.await;
            let _ = tx.send(5u8).await;
        }));
        assert_eq!(env.run_pending(), 1, "yield_now is pending once");
        assert_eq!(env.run_pending(), 0);
        assert_eq!(rx.try_recv(), Ok(5));
    }

    #[test]
    fn blocking_returns_the_value() {
        let env = ManualEnv::new(0);
        assert_eq!(
            env.run_until(blocking(&env, || "done"), 4).map(Result::ok),
            Some(Some("done"))
        );
    }
}
