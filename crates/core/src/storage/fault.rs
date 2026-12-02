//! One crash point shared by a vault's two stores (feature `test-util`).
//!
//! A process crash stops file calls and state transactions alike. A [`CrashPoint`] given
//! to both a [`MemoryStorage`](super::MemoryStorage) and a
//! [`StateStore`](super::StateStore) counts the changing calls of both: after `n` of them
//! the next one and every later call of either fails with `Io` and changes nothing, until
//! the test clears it and opens the vault again.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[derive(Default)]
struct State {
    left: Option<usize>,
    crashed: bool,
    calls: usize,
}

/// A crash after a number of changing calls, shared by handles.
#[derive(Clone, Default)]
pub struct CrashPoint(Arc<Mutex<State>>);

impl CrashPoint {
    /// A crash point that never fires until armed.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// After `n` more changing calls, the process "dies".
    pub fn crash_after(&self, n: usize) {
        let mut state = self.lock();
        state.left = Some(n);
        state.crashed = false;
    }

    /// Disarms it and forgets a crash: the restart.
    pub fn clear(&self) {
        let mut state = self.lock();
        state.left = None;
        state.crashed = false;
    }

    /// Whether the process has died.
    #[must_use]
    pub fn crashed(&self) -> bool {
        self.lock().crashed
    }

    /// Changing calls counted so far, crashed or not. A sweep runs once without a crash to
    /// learn how many there are.
    #[must_use]
    pub fn calls(&self) -> usize {
        self.lock().calls
    }

    /// Counts one changing call. `true` when it must fail: the crash is now, or was before.
    pub(crate) fn tick(&self) -> bool {
        let mut state = self.lock();
        if state.crashed {
            return true;
        }
        state.calls += 1;
        match state.left.as_mut() {
            Some(0) => {
                state.crashed = true;
                true
            }
            Some(left) => {
                *left -= 1;
                false
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fires_after_n_and_stays_down() {
        let cp = CrashPoint::new();
        cp.crash_after(2);
        assert!(!cp.tick());
        assert!(!cp.tick());
        assert!(cp.tick());
        assert!(cp.crashed());
        assert!(cp.tick());
        cp.clear();
        assert!(!cp.tick());
        assert_eq!(cp.calls(), 4);
    }
}
