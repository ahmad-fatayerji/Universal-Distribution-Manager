//! How many jobs keep the disk busy at the same time.

use std::collections::VecDeque;
use std::time::Duration;

use parking_lot::{Condvar, Mutex};
use udm_core::{JobId, OpContext, Result};

/// More only makes all of them slower.
pub(super) const PERMITS: usize = 2;

/// First come, first served.
#[derive(Default)]
pub(crate) struct DiskQueue {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    used: usize,
    waiting: VecDeque<JobId>,
}

impl State {
    fn is_turn_of(&self, job: JobId) -> bool {
        self.used < PERMITS && self.waiting.front() == Some(&job)
    }
}

/// Dropping it lets the next job in.
pub(crate) struct DiskPermit<'a>(&'a DiskQueue);

impl Drop for DiskPermit<'_> {
    fn drop(&mut self) {
        self.0.state.lock().used -= 1;
        self.0.changed.notify_all();
    }
}

impl DiskQueue {
    #[cfg(test)]
    pub(super) fn is_waiting(&self, job: JobId) -> bool {
        self.state.lock().waiting.contains(&job)
    }

    /// Waits for a permit, or until the job is cancelled. `waiting` is told
    /// when that takes a moment and when it is over.
    pub(super) fn take(&self, job: JobId, ctx: &OpContext, waiting: impl Fn(bool)) -> Result<DiskPermit<'_>> {
        ctx.check()?;
        let mut state = self.state.lock();
        state.waiting.push_back(job);
        let at_once = state.is_turn_of(job);
        if !at_once {
            drop(state);
            waiting(true);
            state = self.state.lock();
        }
        let mut result = Ok(());
        while !state.is_turn_of(job) {
            result = ctx.check();
            if result.is_err() {
                break;
            }
            // Cancelling does not wake this up, so look from time to time.
            self.changed.wait_for(&mut state, Duration::from_millis(50));
        }
        state.waiting.retain(|other| *other != job);
        state.used += usize::from(result.is_ok());
        drop(state);
        // The next in line may be able to go as well.
        self.changed.notify_all();
        if !at_once {
            waiting(false);
        }
        result.map(|()| DiskPermit(self))
    }
}
