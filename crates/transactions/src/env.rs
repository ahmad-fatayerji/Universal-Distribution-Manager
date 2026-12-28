//! What the engine takes from its surroundings, so that tests can replace it.

use std::path::Path;

use udm_core::Result;

#[derive(Clone)]
pub(crate) struct Env {
    pub free_space: fn(&Path) -> Result<u64>,
    /// Overrides the number of threads chosen from the drive type.
    pub workers: Option<usize>,
    /// Overrides what the file system is known to promise.
    pub ordered: Option<bool>,
    #[cfg(test)]
    pub fault: Option<std::sync::Arc<Fault>>,
}

impl Env {
    pub fn real() -> Self {
        Self {
            free_space: udm_platform::free_space,
            workers: None,
            ordered: None,
            #[cfg(test)]
            fault: None,
        }
    }

    /// Marks a point at which the process could die or a write could fail.
    /// Does nothing outside tests.
    #[inline]
    pub fn step(&self) -> Result<()> {
        #[cfg(test)]
        if let Some(fault) = &self.fault {
            return fault.step();
        }
        Ok(())
    }

    /// True once a simulated crash has happened: from then on nothing may be
    /// tidied up, exactly as if the process were gone. Always false outside
    /// tests.
    #[inline]
    pub fn dead(&self) -> bool {
        #[cfg(test)]
        if let Some(fault) = &self.fault {
            return fault.is_dead();
        }
        false
    }

    pub fn drive(&self, root: &Path) -> Drive {
        let threads = self.workers.unwrap_or_else(|| match udm_platform::seek_penalty(root) {
            Some(true) => 1,
            Some(false) => std::thread::available_parallelism().map_or(4, |n| n.get()).min(MAX_THREADS),
            None => 2,
        });
        Drive { threads, ordered: self.ordered.unwrap_or_else(|| udm_platform::keeps_order(root)) }
    }
}

/// Each thread holds up to 16 MiB of buffers, and beyond this many the file
/// system is what limits small files.
const MAX_THREADS: usize = 16;

/// How the drive that holds the folder wants to be used.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Drive {
    /// Reading many files at once helps a solid-state drive and hurts a hard
    /// disk.
    pub threads: usize,
    /// Whether flushing one file makes every earlier change durable. If not,
    /// each file and each rename is flushed by itself.
    pub ordered: bool,
}

#[cfg(test)]
pub(crate) use fault::Fault;

#[cfg(test)]
mod fault {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use udm_core::{Error, ErrorKind, Result};

    /// Makes chosen steps fail. Steps are numbered from 0.
    pub(crate) struct Fault {
        count: AtomicU64,
        /// One write fails; the program carries on and handles it.
        error_at: u64,
        /// The process dies: every step from here on fails and no clean-up
        /// runs.
        crash_at: u64,
        dead: AtomicBool,
    }

    impl Fault {
        pub fn new(error_at: Option<u64>, crash_at: Option<u64>) -> Self {
            Self {
                count: AtomicU64::new(0),
                error_at: error_at.unwrap_or(u64::MAX),
                crash_at: crash_at.unwrap_or(u64::MAX),
                dead: AtomicBool::new(false),
            }
        }

        pub fn steps(&self) -> u64 {
            self.count.load(Ordering::SeqCst)
        }

        pub fn is_dead(&self) -> bool {
            self.dead.load(Ordering::SeqCst)
        }

        pub(super) fn step(&self) -> Result<()> {
            let number = self.count.fetch_add(1, Ordering::SeqCst);
            if number >= self.crash_at || self.is_dead() {
                self.dead.store(true, Ordering::SeqCst);
                return Err(Error::new(ErrorKind::Internal, "simulated crash"));
            }
            if number == self.error_at {
                return Err(Error::new(ErrorKind::Io, "simulated write failure"));
            }
            Ok(())
        }
    }
}
