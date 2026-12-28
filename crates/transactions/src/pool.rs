//! Running independent pieces of work on a few threads within a fixed amount of
//! memory.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

use udm_core::{Error, Result};

/// Calls `work` for every index below `count`, in order of index on one thread
/// and otherwise spread over `threads`. Each thread keeps a `state` of its own
/// for buffers. Stops at the first failure and returns it.
pub(crate) fn for_each<S: Default>(
    threads: usize,
    count: usize,
    work: impl Fn(usize, &mut S) -> Result<()> + Sync,
) -> Result<()> {
    let next = AtomicUsize::new(0);
    let failure: Mutex<Option<Error>> = Mutex::new(None);
    let run = || {
        let mut state = S::default();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= count {
                break;
            }
            if let Err(error) = work(index, &mut state) {
                failure.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(error);
                next.store(count, Ordering::Relaxed);
                break;
            }
        }
    };
    if threads.min(count) <= 1 {
        run();
    } else {
        std::thread::scope(|scope| {
            for _ in 0..threads.min(count) {
                scope.spawn(run);
            }
        });
    }
    match failure.into_inner().unwrap_or_else(|e| e.into_inner()) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Limits how much memory threads take together for data whose size is only
/// known at run time. Take from it once at a time, or threads could wait for
/// each other forever.
pub(crate) struct Budget {
    total: u64,
    free: Mutex<u64>,
    returned: Condvar,
}

/// Memory taken from a [`Budget`], returned when dropped.
pub(crate) struct Share<'a> {
    budget: &'a Budget,
    bytes: u64,
}

impl Budget {
    pub fn new(total: u64) -> Self {
        Self { total, free: Mutex::new(total), returned: Condvar::new() }
    }

    /// Waits until `bytes` are free. More than the total counts as all of it, so
    /// that something oversized runs alone rather than never.
    pub fn take(&self, bytes: u64) -> Share<'_> {
        let bytes = bytes.min(self.total);
        let free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        let mut free = self.returned.wait_while(free, |free| *free < bytes).unwrap_or_else(|e| e.into_inner());
        *free -= bytes;
        Share { budget: self, bytes }
    }
}

impl Drop for Share<'_> {
    fn drop(&mut self) {
        *self.budget.free.lock().unwrap_or_else(|e| e.into_inner()) += self.bytes;
        self.budget.returned.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_budget_is_never_exceeded_and_admits_oversized_work() {
        let budget = Budget::new(100);
        let (held, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        for_each(8, 400, |index, _: &mut ()| {
            let wanted = [10, 60, 1000][index % 3];
            let _share = budget.take(wanted);
            let mine = wanted.min(100) as usize;
            most.fetch_max(held.fetch_add(mine, Ordering::SeqCst) + mine, Ordering::SeqCst);
            std::thread::yield_now();
            held.fetch_sub(mine, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
        assert_eq!(most.into_inner(), 100);
        assert_eq!(*budget.free.lock().unwrap(), 100);
    }
}
