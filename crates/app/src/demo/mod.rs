//! The complete [`Backend`] over an invented world in memory. It is what
//! `--demo` runs and what UI tests drive. Actions change its state and emit
//! events like the real engine; nothing outside this process is touched.

mod addons;
mod backend;
mod copies;
mod effects;
mod history;
mod imports;
mod invitations;
mod jobs;
mod offers;
mod seed;
mod state;
mod updates;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_additions;
#[cfg(test)]
mod tests_invitations;
#[cfg(test)]
mod tests_offers;

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use udm_api::*;

use crate::cli::DemoState;
use state::State;

struct Shared {
    state: Mutex<State>,
    /// Wakes the ticker when there is work again.
    work: Condvar,
    events: EventHub,
}

pub struct DemoBackend(Arc<Shared>);

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn sample_failure() -> Error {
    Error::new(ErrorKind::Database, "sample failure asked for with --demo-state error")
}

/// Something in the sample world happens with time: a job, or somebody who is
/// about to use an invitation.
fn running(state: &State) -> bool {
    let busy = state.jobs.iter().any(|job| matches!(job.info.state, JobState::Running(_)));
    busy || state.awaits_somebody() || state.copies.update_in.is_some()
}

impl DemoBackend {
    /// Jobs advance in real time.
    pub fn live(mode: DemoState) -> Self {
        let backend = Self::manual(mode);
        let shared = Arc::downgrade(&backend.0);
        std::thread::spawn(move || {
            const TICK: Duration = Duration::from_millis(100);
            // Holds only a weak reference, so it ends with the backend.
            while let Some(shared) = shared.upgrade() {
                let state = lock(&shared.state);
                let (state, _) = shared
                    .work
                    .wait_timeout_while(state, Duration::from_secs(1), |state| !running(state))
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let busy = running(&state);
                drop(state);
                if busy {
                    std::thread::sleep(TICK);
                    DemoBackend(shared).advance(TICK.as_secs_f32());
                }
            }
        });
        backend
    }

    /// Time passes only through [`Self::advance`], for tests.
    pub fn manual(mode: DemoState) -> Self {
        Self(Arc::new(Shared { state: Mutex::new(State::new(mode)), work: Condvar::new(), events: EventHub::new() }))
    }

    /// Lets a test repair the backend, or break it.
    #[cfg(test)]
    pub fn set_mode(&self, mode: DemoState) {
        self.state().mode = mode;
    }

    /// The task that was started last goes wrong halfway.
    #[cfg(test)]
    pub fn break_latest(&self) {
        self.state().jobs[0].fails = Some((ErrorKind::Io, "the drive was unplugged"));
    }

    /// Whoever offered a version of the folder does not any more.
    #[cfg(test)]
    pub fn take_back(&self, item: CollectionId) {
        self.apply(|state, events| {
            state.incoming.retain(|offer| offer.item != item);
            events.push(Event::OffersChanged);
        });
    }

    /// Gives a folder another history, for lists that the sample world does not have.
    #[cfg(test)]
    pub fn edit_versions(&self, id: CollectionId, edit: impl FnOnce(&mut Vec<VersionInfo>)) {
        self.apply(|state, events| {
            edit(&mut state.item_mut(id).expect("in the sample library").versions);
            events.push(Event::ItemChanged(id));
        });
    }

    /// The changed files of a folder, without its launcher saying that it was
    /// the one.
    #[cfg(test)]
    pub fn launcher_says_nothing(&self, id: CollectionId) {
        self.apply(|state, events| {
            state.silent_launchers.insert(id);
            events.push(Event::ItemChanged(id));
        });
    }

    pub fn advance(&self, seconds: f32) {
        self.apply(|state, events| state.advance(seconds, events));
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.0.state)
    }

    /// Changes the world, then tells subscribers, outside the lock.
    fn apply<T>(&self, act: impl FnOnce(&mut State, &mut Vec<Event>) -> T) -> T {
        let mut events = Vec::new();
        let result = act(&mut self.state(), &mut events);
        for event in events {
            self.0.events.emit(event);
        }
        self.0.work.notify_all();
        result
    }

    /// What a button does. With `--demo-state error` every one of them fails.
    fn change<T>(&self, act: impl FnOnce(&mut State, &mut Vec<Event>) -> Result<T>) -> Result<T> {
        if self.state().mode == DemoState::Error {
            return Err(sample_failure());
        }
        self.apply(act)
    }

    /// Reads, or shows the loading or error state asked for on the command line.
    fn read<T>(&self, act: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mode = self.state().mode;
        match mode {
            DemoState::Loading => loop {
                std::thread::park();
            },
            DemoState::Error => Err(sample_failure()),
            _ => act(&mut self.state()),
        }
    }
}
