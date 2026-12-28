//! What one running job reports: the latest progress, a smoothed speed and the
//! remaining time, and the pause flag.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use udm_api::LiveProgress;
use udm_core::{OpContext, Phase, Progress, Result};
use udm_network::PauseToken;

/// Speed is measured over at least this long, so that it does not jump.
const SAMPLE: Duration = Duration::from_millis(500);
/// How much the newest sample counts.
const WEIGHT: f64 = 0.3;

/// A stretch of a job's work, for the progress of the whole job.
pub(crate) struct Step {
    /// How long it takes compared with the other steps, in any unit.
    weight: f64,
    /// The phases it goes through, in order, with their shares of the step.
    /// What a phase that is not listed reports does not count. A phase that is
    /// listed twice in a row is counted through once for each total it reports.
    phases: Vec<(Phase, f64)>,
}

impl Step {
    pub(crate) fn new(weight: f64, phases: &[(Phase, f64)]) -> Self {
        Self { weight: weight.max(0.0), phases: phases.to_vec() }
    }

    /// A step that is one phase.
    pub(crate) fn one(weight: f64, phase: Phase) -> Self {
        Self::new(weight, &[(phase, 1.0)])
    }

    /// Which of its phases reports, given where it was and the total it gave.
    fn entry(&self, progress: &Progress, before: Option<(usize, Option<u64>)>) -> Option<usize> {
        let from = before.map_or(0, |(entry, _)| entry);
        let is = |at: usize| self.phases.get(at).is_some_and(|(phase, _)| *phase == progress.phase);
        match before {
            Some((entry, total)) if is(entry) && is(entry + 1) && total != progress.total_bytes => Some(entry + 1),
            _ => (from..self.phases.len()).find(|at| is(*at)).or_else(|| (0..from).find(|at| is(*at))),
        }
    }

    /// How far the step is when its phase number `at` reports this.
    fn done(&self, at: usize, progress: &Progress) -> Option<f64> {
        let total: f64 = self.phases.iter().map(|(_, share)| share).sum();
        let before: f64 = self.phases[..at].iter().map(|(_, share)| share).sum();
        // A phase of unknown length has at least begun.
        let part = self.phases[at].1 * f64::from(progress.fraction().unwrap_or(0.0));
        (total > 0.0).then(|| (before + part) / total)
    }
}

/// Progress of the whole job, from the steps the work has announced.
#[derive(Default)]
struct Overall {
    steps: Vec<Step>,
    current: usize,
    /// The phase of the current step that reported last, and its total.
    entry: Option<(usize, Option<u64>)>,
    /// Never goes back.
    value: Option<f32>,
}

impl Overall {
    /// Moves on to where the current step is `done` (0 to 1).
    fn advance(&mut self, done: f64) {
        let total: f64 = self.steps.iter().map(|step| step.weight).sum();
        let Some(step) = self.steps.get(self.current).filter(|_| total > 0.0) else { return };
        let before: f64 = self.steps[..self.current].iter().map(|step| step.weight).sum();
        let now = ((before + step.weight * done.clamp(0.0, 1.0)) / total) as f32;
        self.value = Some(self.value.map_or(now, |value| value.max(now)));
    }
}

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
    overall: Overall,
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
            overall: Overall::default(),
            since: Instant::now(),
            counted: 0,
            speed: None,
        }
    }

    /// What the job is going to do. Until then nothing is said about the whole.
    pub(super) fn plan(&mut self, steps: Vec<Step>) {
        self.overall = Overall { steps, current: 0, entry: None, value: self.overall.value };
        self.dirty = true;
    }

    /// The work has come to the step with this number; what is before it is done.
    pub(super) fn step(&mut self, step: usize) {
        if step > self.overall.current {
            self.overall.current = step;
            self.overall.entry = None;
            self.overall.advance(0.0);
            self.dirty = true;
        }
    }

    pub(super) fn update(&mut self, progress: Progress, now: Instant) {
        if let Some(step) = self.overall.steps.get(self.overall.current)
            && let Some(at) = step.entry(&progress, self.overall.entry)
            && let Some(done) = step.done(at, &progress)
            // Nothing is known about the whole while the first amount is not.
            && (progress.fraction().is_some() || self.overall.current > 0 || done > 0.0)
        {
            self.overall.entry = Some((at, progress.total_bytes));
            self.overall.advance(done);
        }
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
        let overall = self.overall.value;
        LiveProgress { progress: self.progress.clone(), overall, bytes_per_second, seconds_left, peers: 0 }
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
    pauses: AtomicU64,
}

impl Pause {
    /// How often it was paused, to tell whether a stretch of time was free of it.
    pub(crate) fn count(&self) -> u64 {
        self.0.pauses.load(Ordering::Relaxed)
    }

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
        if paused && !state.0 {
            self.0.pauses.fetch_add(1, Ordering::Relaxed);
        }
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
    fn the_whole_job_only_moves_forward() {
        let now = Instant::now();
        let at = |phase, done, total: u64| Progress {
            done_bytes: done,
            total_bytes: (total > 0).then_some(total),
            ..Progress::new(phase)
        };
        let mut live = Live::new();
        live.update(at(Phase::Scanning, 5, 10), now);
        assert_eq!(live.snapshot().overall, None, "nobody said what the job consists of");
        let apply = [(Phase::Rebuilding, 3.0), (Phase::Installing, 1.0)];
        live.plan(vec![Step::one(1.0, Phase::Scanning), Step::new(3.0, &apply)]);
        let overall = |live: &mut Live, progress| {
            live.update(progress, now);
            live.snapshot().overall
        };
        assert_eq!(overall(&mut live, at(Phase::Discovering, 0, 0)), None, "nothing to measure yet");
        assert_eq!(overall(&mut live, at(Phase::Scanning, 5, 10)), Some(0.125));
        assert_eq!(overall(&mut live, at(Phase::Scanning, 1, 10)), Some(0.125), "a second list of files");
        live.step(1);
        assert_eq!(live.snapshot().overall, Some(0.25), "what is before is done");
        assert_eq!(overall(&mut live, at(Phase::Rebuilding, 2, 3)), Some(0.625));
        assert_eq!(overall(&mut live, at(Phase::KeepingHistory, 0, 0)), Some(0.625), "not part of the plan");
        assert_eq!(overall(&mut live, at(Phase::Installing, 0, 4)), Some(0.8125));
        assert_eq!(overall(&mut live, at(Phase::Rebuilding, 0, 3)), Some(0.8125));
        assert_eq!(overall(&mut live, at(Phase::Installing, 4, 4)), Some(1.0));

        // Two rounds of one phase, told apart by their totals.
        let mut live = Live::new();
        live.plan(vec![Step::new(1.0, &[(Phase::Compressing, 1.0), (Phase::Compressing, 1.0)])]);
        assert_eq!(overall(&mut live, at(Phase::Compressing, 10, 10)), Some(0.5));
        assert_eq!(overall(&mut live, at(Phase::Compressing, 10, 20)), Some(0.75));
    }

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
