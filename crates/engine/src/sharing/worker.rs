//! The threads that talk to other devices: fetching news from them, telling
//! them there is some, and keeping in contact with those who are away.
//!
//! The queue's lock is a leaf. One device is dealt with by one thread at a time.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use udm_api::Event;
use udm_core::{CollectionId, DeviceId, Error, Result};

use super::node::{self, Running};
use super::{book, exchange, facts, friends, issued, offers, partings, releases, serve, social};
use crate::{Inner, items, now_unix};

const WORKERS: usize = 8;
/// Threads that may be trying to reach somebody who is away, which takes long
/// and mostly fails. The others stay free for those who are there.
const CALLERS: usize = 4;
const FIRST_RETRY: Duration = Duration::from_secs(2);
const LAST_RETRY: Duration = Duration::from_secs(300);
/// Changes come in bursts; others hear of them once.
const SETTLE: Duration = Duration::from_millis(300);
/// How often it is looked who is away.
const TICK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Task {
    /// Fetch what is new from a device.
    Refresh(DeviceId),
    /// The same from one that is away, if it can be reached.
    Call(DeviceId),
    /// Tell a device that there is something to fetch.
    News(DeviceId),
    /// Tell a connected device about offers and installed versions.
    Social(DeviceId),
    Connected(DeviceId),
    Disconnected(DeviceId),
}

impl Task {
    fn device(self) -> DeviceId {
        match self {
            Task::Refresh(device) | Task::Call(device) | Task::News(device) | Task::Social(device) => device,
            Task::Connected(device) | Task::Disconnected(device) => device,
        }
    }
}

#[derive(Default)]
pub(super) struct Queue {
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Default)]
struct State {
    /// Which node the queue is for: 0 for none yet. The threads of an earlier
    /// one end, even if they did not notice that it was stopped.
    node: u64,
    open: bool,
    tasks: VecDeque<Task>,
    /// Devices a worker is busy with.
    busy: HashSet<DeviceId>,
    /// Calls that are being made.
    calls: usize,
    /// Devices whose news have been fetched since they connected.
    fresh: HashSet<DeviceId>,
    /// When to try a device again, and how long to wait after that.
    retry: HashMap<DeviceId, (Instant, Duration)>,
    /// Items whose offers may have changed, and since when.
    changed: BTreeSet<CollectionId>,
    changed_at: Option<Instant>,
    /// The stored releases have not been looked through yet.
    unsettled: bool,
    /// When to look who is away. `None` where the app does not stay open.
    contact_at: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
enum Work {
    Task(Task),
    Announce(BTreeSet<CollectionId>),
    Settle,
    Contact,
}

impl Queue {
    /// Starts taking tasks for a new node and returns its number.
    fn open(&self, stays_open: bool) -> u64 {
        let mut state = self.state.lock();
        let node = state.node + 1;
        let contact_at = stays_open.then(Instant::now);
        *state = State { node, open: true, unsettled: true, contact_at, ..State::default() };
        node
    }

    pub(super) fn close(&self) {
        let mut state = self.state.lock();
        state.open = false;
        state.tasks.clear();
        self.wake.notify_all();
    }

    pub(super) fn push(&self, task: Task) {
        let mut state = self.state.lock();
        if state.open && !state.tasks.contains(&task) {
            state.tasks.push_back(task);
            self.wake.notify_one();
        }
    }

    /// An item's offers may be different now.
    pub(super) fn changed(&self, collection: CollectionId) {
        let mut state = self.state.lock();
        if !state.open {
            // Everybody asks for everything once there is a node.
            return;
        }
        state.changed.insert(collection);
        if state.changed_at.is_none() {
            state.changed_at = Some(Instant::now());
            self.wake.notify_one();
        }
    }

    /// Whether news have been fetched from this device since it connected.
    pub(super) fn is_fresh(&self, device: DeviceId) -> bool {
        self.state.lock().fresh.contains(&device)
    }

    /// `None` once the node is stopped.
    fn next(&self, node: u64) -> Option<Work> {
        let mut state = self.state.lock();
        loop {
            if !state.open || state.node != node {
                return None;
            }
            if std::mem::take(&mut state.unsettled) {
                return Some(Work::Settle);
            }
            let may_call = state.calls < CALLERS;
            let possible =
                |task: &Task| !state.busy.contains(&task.device()) && (may_call || !matches!(task, Task::Call(_)));
            let next = state.tasks.iter().position(possible);
            if let Some(task) = next.and_then(|at| state.tasks.remove(at)) {
                state.busy.insert(task.device());
                state.calls += usize::from(matches!(task, Task::Call(_)));
                return Some(Work::Task(task));
            }
            let now = Instant::now();
            let announce_at = state.changed_at.map(|since| since + SETTLE);
            if announce_at.is_some_and(|at| at <= now) {
                state.changed_at = None;
                return Some(Work::Announce(std::mem::take(&mut state.changed)));
            }
            if state.contact_at.is_some_and(|at| at <= now) {
                state.contact_at = Some(now + TICK);
                return Some(Work::Contact);
            }
            match announce_at.into_iter().chain(state.contact_at).min() {
                Some(at) => _ = self.wake.wait_until(&mut state, at),
                None => self.wake.wait(&mut state),
            }
        }
    }

    fn done(&self, node: u64, task: Task) {
        let mut state = self.state.lock();
        if state.node == node {
            state.busy.remove(&task.device());
            state.calls -= usize::from(matches!(task, Task::Call(_)));
            self.wake.notify_one();
        }
    }

    fn reached(&self, device: DeviceId) {
        let mut state = self.state.lock();
        state.fresh.insert(device);
        state.retry.remove(&device);
    }

    fn lost(&self, device: DeviceId) {
        self.state.lock().fresh.remove(&device);
    }

    /// There is a new reason to reach this device: do not wait any longer.
    pub(super) fn soon(&self, device: DeviceId) {
        self.state.lock().retry.remove(&device);
    }

    /// Whether it is time to try this device, and if so when to try after that.
    fn due(&self, device: DeviceId) -> bool {
        let mut state = self.state.lock();
        if state.busy.contains(&device) {
            return false;
        }
        let now = Instant::now();
        let (at, wait) = state.retry.get(&device).copied().unwrap_or((now, FIRST_RETRY));
        if at > now {
            return false;
        }
        state.retry.insert(device, (now + wait, (wait * 2).min(LAST_RETRY)));
        true
    }
}

/// Starts the threads that work for a node.
pub(super) fn spawn(engine: &Arc<Inner>, running: &Arc<Running>) -> Result<Vec<JoinHandle<()>>> {
    let node = engine.sharing.queue.open(engine.config.background);
    let threads: Result<Vec<_>> = (0..WORKERS)
        .map(|_| {
            let (engine, running) = (engine.clone(), running.clone());
            thread::Builder::new()
                .name("udm-sharing".into())
                .spawn(move || work(&engine, &running, node))
                .map_err(Error::io("could not start a thread", ""))
        })
        .collect();
    if threads.is_err() {
        engine.sharing.queue.close();
    }
    threads
}

fn work(engine: &Arc<Inner>, running: &Running, node: u64) {
    let queue = &engine.sharing.queue;
    while let Some(work) = queue.next(node) {
        // A panic here must not take the thread, or a device, out of service.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match &work {
            Work::Task(task) => perform(engine, running, *task),
            Work::Announce(changed) => announce(engine, changed),
            Work::Settle => settle(engine),
            Work::Contact => contact(engine, running),
        }));
        if let Work::Task(task) = work {
            if !matches!(result, Ok(Ok(()))) && matches!(task, Task::Refresh(_) | Task::Call(_) | Task::Social(_)) {
                // There may be news that did not arrive, so it is tried again,
                // also if the connection holds and nothing else happens.
                queue.lost(task.device());
            }
            queue.done(node, task);
        }
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::debug!(%error, "could not talk to another device"),
            Err(_) => tracing::error!("talking to another device panicked"),
        }
    }
}

fn perform(engine: &Arc<Inner>, running: &Running, task: Task) -> Result<()> {
    let device = task.device();
    let queue = &engine.sharing.queue;
    match task {
        Task::Refresh(_) | Task::Call(_) => {
            partings::tell(engine, running, device)?;
            if facts(engine)?.is_known(device) {
                exchange::refresh(engine, running, device)?;
                queue.reached(device);
                // After the items, so that the offers can be shown.
                social::send(engine, running, device)?;
            }
        }
        Task::News(_) if facts(engine)?.is_known(device) => {
            // Somebody who is away asks for everything on coming back.
            if node::is_connected(running, device) || !engine.config.background {
                exchange::tell(running, device)?;
            }
        }
        Task::News(_) => {}
        Task::Social(_) => {
            if node::is_connected(running, device) {
                social::send(engine, running, device)?;
            }
        }
        Task::Connected(_) => {
            // Strangers can connect to present an invitation; they leave no
            // trace here.
            if facts(engine)?.is_known(device) {
                seen(engine, device)?;
                if !queue.is_fresh(device) {
                    queue.push(Task::Refresh(device));
                }
            } else if partings::waiting(engine)?.contains(&device) {
                partings::tell(engine, running, device)?;
            }
        }
        Task::Disconnected(_) => {
            queue.lost(device);
            engine.sharing.social.gone(device);
            if facts(engine)?.is_known(device) {
                seen(engine, device)?;
            }
        }
    }
    Ok(())
}

/// A device came or went.
fn seen(engine: &Inner, device: DeviceId) -> Result<()> {
    friends::change_device(engine, device, |known| known.last_seen = Some(now_unix()))?;
    // Whether its versions can be downloaded changed with it.
    let offered = book(engine).read(|records| records.offered.get(&device).cloned().unwrap_or_default())?;
    for collection in offered {
        engine.emit(Event::ItemChanged(collection));
    }
    engine.emit(Event::SharingChanged);
    Ok(())
}

/// Tells those who may see a changed item, if there is news about it.
fn announce(engine: &Arc<Inner>, changed: &BTreeSet<CollectionId>) -> Result<()> {
    let current = facts(engine)?;
    let contacts = current.contacts();
    let mut told = BTreeSet::new();
    for &collection in changed {
        let interested: Vec<DeviceId> =
            contacts.iter().copied().filter(|device| current.may_download(*device, collection)).collect();
        if !interested.is_empty() && serve::is_news(engine, collection)? {
            told.extend(interested);
        }
    }
    for device in told {
        engine.sharing.queue.push(Task::News(device));
    }
    Ok(())
}

/// Makes up for whatever an earlier run did not get to.
fn settle(engine: &Arc<Inner>) -> Result<()> {
    offers::sweep(engine)?;
    for collection in items::collections(engine)? {
        if releases::settle(engine, collection.id)? {
            items::description_changed(engine, collection.id);
        }
    }
    Ok(())
}

/// Tries those who are away or could not be talked to, ever less often.
fn contact(engine: &Inner, running: &Running) -> Result<()> {
    running.watch_reach(engine);
    if let Err(error) = issued::expire(engine) {
        tracing::warn!(%error, "invitations made here could not be looked at");
    }
    if let Err(error) = social::tick(engine, running) {
        // Offers are not needed for keeping in contact.
        tracing::warn!(%error, "others could not be told about offers");
    }
    let queue = &engine.sharing.queue;
    let mut wanted = facts(engine)?.contacts();
    wanted.extend(partings::waiting(engine)?);
    for device in wanted {
        if node::is_connected(running, device) {
            if !queue.is_fresh(device) && queue.due(device) {
                queue.push(Task::Refresh(device));
            }
        } else if queue.due(device) {
            queue.push(Task::Call(device));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn device(n: u8) -> DeviceId {
        DeviceId([n; 32])
    }

    #[test]
    fn calls_to_absent_people_leave_threads_for_those_who_are_there() {
        let queue = Queue::default();
        queue.push(Task::News(device(1)));
        let node = queue.open(false);
        assert_eq!(queue.next(node), Some(Work::Settle));
        for n in 1..=CALLERS as u8 + 2 {
            queue.push(Task::Call(device(n)));
        }
        for n in 1..=CALLERS as u8 {
            assert_eq!(queue.next(node), Some(Work::Task(Task::Call(device(n)))), "what came before opening is gone");
        }
        queue.push(Task::News(device(1)));
        queue.push(Task::News(device(20)));
        queue.push(Task::News(device(20)));
        assert_eq!(queue.next(node), Some(Work::Task(Task::News(device(20)))), "device 1 is busy");
        queue.done(node, Task::Call(device(1)));
        assert_eq!(queue.next(node), Some(Work::Task(Task::Call(device(CALLERS as u8 + 1)))));
        assert_eq!(queue.next(node), Some(Work::Task(Task::News(device(1)))));

        // The threads of a node that was replaced end.
        let next = queue.open(false);
        assert_eq!((queue.next(node), queue.next(next)), (None, Some(Work::Settle)));
        queue.close();
        assert_eq!(queue.next(next), None);
    }

    #[test]
    fn a_burst_of_changes_is_announced_once_and_absent_people_are_tried_less_often() {
        let queue = Queue::default();
        let node = queue.open(false);
        queue.next(node);
        let ids = [CollectionId::new(), CollectionId::new()];
        ids.iter().for_each(|id| queue.changed(*id));
        let started = Instant::now();
        assert_eq!(queue.next(node), Some(Work::Announce(ids.into())));
        assert!(started.elapsed() < SETTLE * 4);

        assert!(queue.due(device(1)) && !queue.due(device(1)));
        let wait = |queue: &Queue| queue.state.lock().retry[&device(1)].1;
        assert_eq!(wait(&queue), FIRST_RETRY * 2);
        queue.soon(device(1));
        assert!(queue.due(device(1)));
        for _ in 0..20 {
            queue.state.lock().retry.get_mut(&device(1)).unwrap().0 = Instant::now();
            assert!(queue.due(device(1)));
        }
        assert_eq!(wait(&queue), LAST_RETRY);
        queue.reached(device(1));
        assert!(queue.due(device(1)));
    }
}
