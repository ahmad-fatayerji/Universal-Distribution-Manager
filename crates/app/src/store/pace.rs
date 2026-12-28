//! When to read something again that keeps changing.

use std::time::Duration;

use gpui_kit::BackgroundExecutor;

/// How much longer than a load the pause after it is. While hundreds of folders
/// change, a large library is otherwise read again without end.
const REST: u32 = 4;
/// Nobody waits longer than this for news.
const LONGEST: Duration = Duration::from_secs(1);

/// One load at a time. What changes during a load, or in the pause after it, asks
/// for one more, which sees all of it.
#[derive(Default)]
pub(super) struct Pace {
    busy: bool,
    stale: bool,
}

impl Pace {
    /// Whether to load now. If not, [`Self::end`] says that it has to be done.
    pub fn start(&mut self) -> bool {
        self.stale = self.busy;
        !std::mem::replace(&mut self.busy, true)
    }

    /// After [`rest`]: whether something has changed since the load began.
    pub fn end(&mut self) -> bool {
        self.busy = false;
        std::mem::take(&mut self.stale)
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }
}

/// Runs `load` and says how long it took.
pub(super) fn timed<T>(executor: &BackgroundExecutor, load: impl FnOnce() -> T) -> (T, Duration) {
    let start = executor.now();
    let loaded = load();
    (loaded, executor.now().saturating_duration_since(start))
}

/// The pause after a load that took so long. A quick one needs none worth noticing.
pub(super) async fn rest(executor: &BackgroundExecutor, took: Duration) {
    let pause = (took * REST).min(LONGEST);
    if !pause.is_zero() {
        executor.timer(pause).await;
    }
}
