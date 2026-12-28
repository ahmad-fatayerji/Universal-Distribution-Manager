//! Independent work on many threads, with the results taken in order.
//!
//! Making deltas, packing blocks and verifying a container all have this shape:
//! load something, compute on it, and then write or count the results one after
//! the other so that the outcome does not depend on timing.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use udm_core::{Error, Result};

/// How [`Ordered::run`] may spread its work.
#[derive(Debug, Clone, Copy)]
pub struct Ordered {
    /// Upper bound. One thread, or one item, runs on the calling thread.
    pub threads: usize,
    /// Total weight that may be held at a time. An item that is heavier than what
    /// is left waits, at most until nothing else is under way.
    pub budget: u64,
    /// Let the threads load one after the other, in item order, for drives that
    /// are slow to seek.
    pub one_reader: bool,
}

impl Ordered {
    /// Calls `load` and then `work` for every item below `items`, side by side,
    /// and `take` on the calling thread with each result in item order.
    ///
    /// Each thread keeps one `state`, for buffers and open files. The first
    /// error, by item order, is returned; items already started are finished
    /// first, so `load` and `work` should check for cancellation themselves.
    ///
    /// An item holds its `weight` from the start. `take` returns how much of the
    /// budget is free again: the weight of the item, unless some of it stands
    /// for something that later items still use.
    pub fn run<S, L, T: Send>(
        &self,
        items: usize,
        weight: impl Fn(usize) -> u64 + Sync,
        state: impl Fn() -> S + Sync,
        load: impl Fn(&mut S, usize) -> Result<L> + Sync,
        work: impl Fn(&mut S, usize, L) -> Result<T> + Sync,
        mut take: impl FnMut(usize, T) -> Result<u64>,
    ) -> Result<()> {
        let threads = self.threads.min(items);
        if threads <= 1 {
            let mut state = state();
            return (0..items).try_for_each(|item| {
                let loaded = load(&mut state, item)?;
                let result = work(&mut state, item, loaded)?;
                take(item, result).map(drop)
            });
        }
        let queue = Queue { state: Mutex::new(State::default()), room: Condvar::new(), finished: Condvar::new() };
        let turn = Mutex::new(());
        std::thread::scope(|scope| {
            // Also when `take` fails or panics, or the workers would wait forever.
            let _stop = Stop(&queue);
            for _ in 0..threads {
                scope.spawn(|| {
                    let _stop = StopOnPanic(&queue);
                    let mut state = state();
                    loop {
                        // Claiming under the lock is what keeps loads in order.
                        let turn = self.one_reader.then(|| lock(&turn));
                        let Some(item) = queue.claim(items, self.budget, &weight) else { break };
                        let loaded = load(&mut state, item);
                        drop(turn);
                        queue.finish(item, loaded.and_then(|loaded| work(&mut state, item, loaded)));
                    }
                });
            }
            (0..items).try_for_each(|item| {
                let freed = take(item, queue.next()?)?;
                queue.release(freed);
                Ok(())
            })
        })
    }
}

struct State<T> {
    /// The next item to start.
    next: usize,
    /// Every item that was started and not yet taken, the oldest first. `None`
    /// while it is being worked on, and while it is being taken.
    started: VecDeque<Option<Result<T>>>,
    held: u64,
    stopped: bool,
}

impl<T> Default for State<T> {
    fn default() -> Self {
        Self { next: 0, started: VecDeque::new(), held: 0, stopped: false }
    }
}

struct Queue<T> {
    state: Mutex<State<T>>,
    /// Weight was released, or the run was stopped.
    room: Condvar,
    /// The oldest item is finished, or the run was stopped.
    finished: Condvar,
}

/// A panic elsewhere is reported by the thread scope; the state stays usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<T> Queue<T> {
    fn claim(&self, items: usize, budget: u64, weight: impl Fn(usize) -> u64) -> Option<usize> {
        let mut state = lock(&self.state);
        loop {
            if state.stopped || state.next == items {
                return None;
            }
            let weight = weight(state.next);
            if state.started.is_empty() || state.held.saturating_add(weight) <= budget {
                state.held = state.held.saturating_add(weight);
                state.started.push_back(None);
                state.next += 1;
                return Some(state.next - 1);
            }
            state = self.room.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn finish(&self, item: usize, result: Result<T>) {
        let mut state = lock(&self.state);
        let at = item - (state.next - state.started.len());
        state.started[at] = Some(result);
        if at == 0 {
            self.finished.notify_one();
        }
    }

    /// Waits for the oldest item.
    fn next(&self) -> Result<T> {
        let mut state = lock(&self.state);
        loop {
            if let Some(result) = state.started.front_mut().and_then(Option::take) {
                return result;
            }
            if state.stopped {
                return Err(Error::internal("a worker stopped unexpectedly"));
            }
            state = self.finished.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The oldest item has been taken.
    fn release(&self, weight: u64) {
        let mut state = lock(&self.state);
        state.started.pop_front();
        state.held = state.held.saturating_sub(weight);
        drop(state);
        self.room.notify_all();
    }

    fn stop(&self) {
        lock(&self.state).stopped = true;
        self.room.notify_all();
        self.finished.notify_all();
    }
}

struct Stop<'a, T>(&'a Queue<T>);

impl<T> Drop for Stop<'_, T> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

struct StopOnPanic<'a, T>(&'a Queue<T>);

impl<T> Drop for StopOnPanic<'_, T> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::time::Duration;

    use udm_core::ErrorKind;

    use super::*;

    fn run(ordered: Ordered, items: usize, fail_at: Option<usize>) -> (Result<()>, Vec<usize>, u64) {
        let (held, peak) = (AtomicU64::new(0), AtomicU64::new(0));
        let mut taken = Vec::new();
        let result = ordered.run(
            items,
            |item| item as u64 % 7 + 1,
            || (),
            |(), item| {
                let now = held.fetch_add(item as u64 % 7 + 1, Ordering::SeqCst) + item as u64 % 7 + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                Ok(item)
            },
            |(), item, loaded| {
                assert_eq!(item, loaded);
                // Later items overtake earlier ones.
                if item % 5 == 0 {
                    std::thread::sleep(Duration::from_micros(300));
                }
                if fail_at.is_some_and(|at| item >= at) {
                    Err(Error::malformed(format!("{item}")))
                } else {
                    Ok(item * 2)
                }
            },
            |item, result| {
                assert_eq!(result, item * 2);
                held.fetch_sub(item as u64 % 7 + 1, Ordering::SeqCst);
                taken.push(item);
                Ok(item as u64 % 7 + 1)
            },
        );
        (result, taken, peak.into_inner())
    }

    #[test]
    fn results_arrive_in_order_within_the_budget() {
        for threads in [1, 2, 16] {
            for one_reader in [false, true] {
                let (result, taken, peak) = run(Ordered { threads, budget: 20, one_reader }, 500, None);
                result.unwrap();
                assert!(taken.iter().copied().eq(0..500));
                assert!(peak <= 20, "{peak}");
            }
        }
        run(Ordered { threads: 4, budget: 1, one_reader: false }, 50, None).0.unwrap();
        run(Ordered { threads: 4, budget: 1, one_reader: false }, 0, None).0.unwrap();
    }

    /// Groups of five items share something that weighs 10, from the start of
    /// the first to the end of the last.
    #[test]
    fn an_item_can_leave_weight_to_a_later_one() {
        let groups = AtomicUsize::new(0);
        for budget in [3, 14, 30] {
            let mut most = 0;
            let weight = |item| if item % 5 == 0 { 11 } else { 1 };
            let load = |(): &mut (), item| {
                if item % 5 == 0 {
                    groups.fetch_add(1, Ordering::SeqCst);
                }
                Ok(())
            };
            let work = |(): &mut (), _, ()| Ok(groups.load(Ordering::SeqCst));
            Ordered { threads: 8, budget, one_reader: false }
                .run(
                    200,
                    weight,
                    || (),
                    load,
                    work,
                    |item, seen| {
                        most = most.max(seen);
                        let last = item % 5 == 4;
                        if last {
                            groups.fetch_sub(1, Ordering::SeqCst);
                        }
                        Ok(if last { 11 } else { 1 })
                    },
                )
                .unwrap();
            assert!(most <= 1 + budget as usize / 14, "{most} groups at once with {budget}");
        }
    }

    #[test]
    fn the_first_error_in_order_wins() {
        for threads in [1, 8] {
            let (result, taken, _) = run(Ordered { threads, budget: 1000, one_reader: false }, 500, Some(100));
            assert_eq!(result.unwrap_err().to_string(), "100");
            assert!(taken.iter().copied().eq(0..100));
        }
    }

    #[test]
    fn a_failing_consumer_ends_the_run() {
        let ordered = Ordered { threads: 8, budget: 4, one_reader: true };
        let started = AtomicUsize::new(0);
        let count = |(): &mut (), _| Ok(started.fetch_add(1, Ordering::SeqCst));
        let result = ordered.run(
            10_000,
            |_| 1,
            || (),
            count,
            |(), _, _| Ok(()),
            |item, ()| {
                if item == 10 { Err(Error::Cancelled) } else { Ok(1) }
            },
        );
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
        assert!(started.into_inner() < 100);
    }

    #[test]
    fn loads_take_turns_in_order_with_one_reader() {
        let ordered = Ordered { threads: 8, budget: 1000, one_reader: true };
        let next = AtomicUsize::new(0);
        let load = |(): &mut (), item| {
            assert_eq!(next.load(Ordering::SeqCst), item);
            std::thread::yield_now();
            next.store(item + 1, Ordering::SeqCst);
            Ok(())
        };
        ordered.run(300, |_| 1, || (), load, |(), _, ()| Ok(()), |_, ()| Ok(1)).unwrap();
    }

    #[test]
    fn a_panic_is_passed_on_instead_of_waited_for() {
        let ordered = Ordered { threads: 4, budget: 2, one_reader: true };
        let work = |(): &mut (), item, ()| if item == 20 { panic!("on purpose") } else { Ok(()) };
        let result = std::panic::catch_unwind(|| ordered.run(100, |_| 1, || (), |(), _| Ok(()), work, |_, ()| Ok(1)));
        assert!(result.is_err());
    }
}
