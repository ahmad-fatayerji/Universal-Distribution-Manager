//! Structured progress and cooperative cancellation for long operations.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{Error, RelPath, Result};

/// What a long operation is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    /// Listing files.
    Discovering,
    /// Reading and hashing content.
    Scanning,
    Planning,
    Compressing,
    Downloading,
    /// Rebuilding changed files in the staging area.
    Rebuilding,
    Verifying,
    /// Swapping finished files into place. Cancelling rolls back.
    Installing,
    /// Saving data needed to return to the old version.
    KeepingHistory,
    CleaningUp,
}

/// A snapshot, not a delta. `total` is `None` while still unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub done_bytes: u64,
    pub total_bytes: Option<u64>,
    pub done_items: u64,
    pub total_items: Option<u64>,
    pub current: Option<RelPath>,
}

impl Progress {
    pub fn new(phase: Phase) -> Self {
        Self { phase, done_bytes: 0, total_bytes: None, done_items: 0, total_items: None, current: None }
    }

    /// Completion in `0.0..=1.0`, by bytes when known and otherwise by items.
    pub fn fraction(&self) -> Option<f32> {
        let ratio = |done: u64, total: u64| (done as f64 / total as f64).min(1.0) as f32;
        match (self.total_bytes, self.total_items) {
            (Some(total), _) if total > 0 => Some(ratio(self.done_bytes, total)),
            (_, Some(total)) if total > 0 => Some(ratio(self.done_items, total)),
            _ => None,
        }
    }
}

/// Receives progress. Called often and from worker threads: be cheap, do not
/// block, and throttle downstream if needed.
pub trait ProgressSink: Send + Sync {
    fn report(&self, progress: Progress);
}

impl<F: Fn(Progress) + Send + Sync> ProgressSink for F {
    fn report(&self, progress: Progress) {
        self(progress)
    }
}

/// Shared cancel and pause flag.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Passed to every long operation.
#[derive(Clone)]
pub struct OpContext {
    sink: Arc<dyn ProgressSink>,
    pub cancel: CancelToken,
}

impl OpContext {
    pub fn new(sink: Arc<dyn ProgressSink>, cancel: CancelToken) -> Self {
        Self { sink, cancel }
    }

    /// Discards progress and is never cancelled.
    pub fn detached() -> Self {
        Self::new(Arc::new(|_: Progress| {}), CancelToken::new())
    }

    pub fn report(&self, progress: Progress) {
        self.sink.report(progress);
    }

    /// Call at every safe stopping point, at least once per chunk or file.
    pub fn check(&self) -> Result<()> {
        if self.cancel.is_cancelled() { Err(Error::Cancelled) } else { Ok(()) }
    }
}

impl Default for OpContext {
    fn default() -> Self {
        Self::detached()
    }
}
