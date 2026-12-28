//! What one running job reports: the latest progress, a smoothed speed and the
//! remaining time, and the pause flag.

use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use udm_api::LiveProgress;
use udm_core::{OpContext, Phase, Progress, Result};
use udm_network::PauseToken;

/// Speed is measured over at least this long, so that it does not jump.
const SAMPLE: Duration = Duration::from_millis(500);
/// How much the newest sample counts.
const WEIGHT: f64 = 0.3;

/// Asks a download or upload how many devices take part right now.
pub(crate) type PeerCount = Arc<dyn Fn() -> u32 + Send + Sync>;

pub(super) struct Live {
    pub progress: Progress,
    /// The work has reported progress.
    pub reported: bool,
    /// The work waits for its turn to use the disk.
    pub waiting: bool,
    pub peers: Option<PeerCount>,
    pub pausable: bool,
    pub cancellable: bool,
    /// Changed since the last event.
    pub dirty: bool,
    since: Instant,
    counted: u64,
    speed: Option<f64>,
}

impl Live {
    pub(super) fn new() -> Self {
        Self {
            progress: Progress::new(Phase::Discovering),
            reported: false,
            waiting: false,
            peers: None,
            pausable: false,
            cancellable: true,
            dirty: false,
            since: Instant::now(),
            counted: 0,
            speed: None,
        }
    }

    pub(super) fn update(&mut self, progress: Progress, now: Instant) {
        let restarted = progress.phase != self.progress.phase || progress.done_bytes < self.counted;
        if restarted {
            (self.since, self.counted, self.speed) = (now, progress.done_bytes, None);
        } else if now.duration_since(self.since) >= SAMPLE {
            let current = (progress.done_bytes - self.counted) as f64 / now.duration_since(self.since).as_secs_f64();
            self.speed = Some(self.speed.map_or(current, |old| old + WEIGHT * (current - old)));
            (self.since, self.counted) = (now, progress.done_bytes);
        }
        self.progress = progress;
        self.dirty = true;
    }

    /// Time spent standing still is not part of the speed.
    pub(super) fn forget_speed(&mut self) {
        (self.since, self.counted, self.speed) = (Instant::now(), self.progress.done_bytes, None);
    }

    /// Without the number of peers.
    pub(super) fn snapshot(&self) -> LiveProgress {
        let bytes_per_second = self.speed.map(|speed| speed as u64);
        let seconds_left = match (bytes_per_second, self.progress.total_bytes) {
            (Some(speed), Some(total)) if speed > 0 => Some(total.saturating_sub(self.progress.done_bytes) / speed),
            _ => None,
        };
        LiveProgress { progress: self.progress.clone(), bytes_per_second, seconds_left, peers: 0 }
    }
}

/// Honoured by downloads, through the tokens bound to it, and by long loops,
/// through [`Pause::wait`].
#[derive(Clone, Default)]
pub(crate) struct Pause(Arc<PauseState>);

#[derive(Default)]
struct PauseState {
    paused: Mutex<(bool, Vec<PauseToken>)>,
    changed: Condvar,
}

impl Pause {
    pub(crate) fn is_paused(&self) -> bool {
        self.0.paused.lock().0
    }

    /// Makes a download follow this pause.
    pub(crate) fn bind(&self, download: PauseToken) {
        let mut state = self.0.paused.lock();
        if state.0 {
            download.pause();
        }
        state.1.push(download);
    }

    pub(super) fn set(&self, paused: bool) {
        let mut state = self.0.paused.lock();
        state.0 = paused;
        for download in &state.1 {
            if paused { download.pause() } else { download.resume() }
        }
        self.0.changed.notify_all();
    }

    /// Blocks while paused. Cancelling also lets a paused job go on, to stop.
    pub(crate) fn wait(&self, ctx: &OpContext) -> Result<()> {
        let mut state = self.0.paused.lock();
        while state.0 && !ctx.cancel.is_cancelled() {
            self.0.changed.wait(&mut state);
        }
        ctx.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_is_smoothed_and_restarts_with_each_phase() {
        let start = Instant::now();
        let mut live = Live::new();
        let at = |phase, done| Progress { done_bytes: done, total_bytes: Some(10_000), ..Progress::new(phase) };
        live.update(at(Phase::Downloading, 0), start);
        assert_eq!(live.snapshot().bytes_per_second, None, "nothing measured yet");
        live.update(at(Phase::Downloading, 1000), start + Duration::from_secs(1));
        assert_eq!(live.snapshot().bytes_per_second, Some(1000));
        assert_eq!(live.snapshot().seconds_left, Some(9));
        live.update(at(Phase::Downloading, 3000), start + Duration::from_secs(2));
        assert_eq!(live.snapshot().bytes_per_second, Some(1300), "one fast second only moves it part of the way");
        live.update(at(Phase::Rebuilding, 0), start + Duration::from_secs(3));
        assert_eq!(live.snapshot().bytes_per_second, None);
    }
}
