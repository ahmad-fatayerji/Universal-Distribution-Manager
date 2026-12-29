//! Quiet work that is not a job the user sees: comparing a changed folder and
//! working out download sizes. One thread, each task queued at most once. While
//! it has nothing to do, it also notices when something is due again.

use std::collections::VecDeque;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use udm_core::{CancelToken, CollectionId, Error, OpContext, Progress, Result};

use crate::{Inner, app_update, items, keeping, sharing, versions};

/// How often it looks whether something is due. Not one long wait, which would
/// not notice the time that the computer slept.
const TICK: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Task {
    /// Does the folder still hold what was installed?
    Compare(CollectionId),
    /// What it takes to switch from what the folder holds to its versions.
    Measure(CollectionId),
    /// See [`keeping::free_space`].
    FreeSpace,
    /// Something was recorded about an item with a safety copy: see
    /// [`keeping::copy::start`].
    Copy(CollectionId),
    /// See [`app_update::look_if_due`] and [`sharing::look_again`].
    Daily,
}

#[derive(Default)]
pub(crate) struct Background {
    queue: Mutex<Queue>,
    wake: Condvar,
    cancel: CancelToken,
    thread: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Default)]
struct Queue {
    tasks: VecDeque<Task>,
    stopped: bool,
    due: Option<Instant>,
}

impl Background {
    pub(crate) fn submit(&self, task: Task) {
        let mut queue = self.queue.lock();
        if !queue.stopped && !queue.tasks.contains(&task) {
            queue.tasks.push_back(task);
            self.wake.notify_one();
        }
    }

    pub(super) fn start(&self, engine: &Arc<Inner>) -> Result<()> {
        let engine = engine.clone();
        let thread = thread::Builder::new()
            .name("udm-background".into())
            .spawn(move || run(&engine))
            .map_err(Error::io("could not start a thread", ""))?;
        *self.thread.lock() = Some(thread);
        Ok(())
    }

    pub(super) fn stop(&self) {
        self.cancel.cancel();
        {
            let mut queue = self.queue.lock();
            queue.stopped = true;
            queue.tasks.clear();
            self.wake.notify_one();
        }
        let thread = self.thread.lock().take();
        if let Some(thread) = thread {
            // A panic was already reported by the thread itself.
            let _ = thread.join();
        }
    }

    /// Long tasks end early once this is true.
    pub(crate) fn is_stopping(&self) -> bool {
        self.cancel.is_cancelled()
    }

    fn next(&self) -> Option<Task> {
        let mut queue = self.queue.lock();
        let due = *queue.due.get_or_insert_with(|| Instant::now() + TICK);
        loop {
            if queue.stopped {
                return None;
            }
            if let Some(task) = queue.tasks.pop_front() {
                return Some(task);
            }
            if self.wake.wait_until(&mut queue, due).timed_out() {
                queue.due = None;
                return Some(Task::Daily);
            }
        }
    }
}

fn run(engine: &Arc<Inner>) {
    while let Some(task) = engine.jobs.background.next() {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match task {
            Task::Compare(collection) => items::observe::compare(engine, collection).map(drop),
            Task::Measure(collection) => versions::measure::measure(engine, collection),
            Task::Copy(collection) => keeping::copy::start(engine, collection),
            Task::Daily => {
                sharing::look_again(engine);
                app_update::look_if_due(engine)
            }
            Task::FreeSpace => {
                let ctx = OpContext::new(Arc::new(|_: Progress| {}), engine.jobs.background.cancel.clone());
                keeping::free_space(engine, &ctx)
            }
        }));
        match done {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::debug!(?task, %error, "background work failed"),
            Err(_) => tracing::error!(?task, "background work panicked"),
        }
    }
}
