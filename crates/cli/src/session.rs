//! The engine as a command uses it: waiting for tasks, with progress and Ctrl+C.

use std::io::{IsTerminal, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use udm_api::{
    Backend, CopyBehind, CopyState, JobId, JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase, format,
};

use crate::report::{Failed, tell, write_line};

const POLL: Duration = Duration::from_millis(20);
const REDRAW: Duration = Duration::from_millis(200);

pub struct Session {
    pub backend: Arc<dyn Backend>,
    json: bool,
    /// Progress is drawn only where somebody watches.
    terminal: bool,
}

fn phase_words(phase: Phase) -> &'static str {
    match phase {
        Phase::Discovering => "Listing files",
        Phase::Scanning => "Reading files",
        Phase::Planning => "Comparing",
        Phase::Compressing => "Compressing",
        Phase::Downloading => "Downloading",
        Phase::Rebuilding => "Preparing files",
        Phase::Verifying => "Verifying",
        Phase::Installing => "Installing",
        Phase::KeepingHistory => "Keeping files",
        Phase::CleaningUp => "Cleaning up",
    }
}

fn progress_line(live: &LiveProgress) -> String {
    let progress = &live.progress;
    let mut line = phase_words(progress.phase).to_owned();
    if let Some(overall) = live.overall {
        line = format!("{:>3.0}%  {line}", (overall * 100.0).floor());
    }
    match progress.total_bytes {
        Some(total) if total > 0 => {
            let done = format::bytes(progress.done_bytes);
            line += &format!("  {done} of {}", format::bytes(total));
        }
        _ if progress.done_bytes > 0 => line += &format!("  {}", format::bytes(progress.done_bytes)),
        _ => {}
    }
    if let Some(speed) = live.bytes_per_second {
        line += &format!("  {}", format::speed(speed));
    }
    if let Some(seconds) = live.seconds_left {
        line += &format!("  {} left", format::duration(seconds));
    }
    line
}

/// Without a new line. Progress that cannot be shown is not worth a word.
fn draw(text: &str) {
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(text.as_bytes()).and_then(|()| stderr.flush());
}

impl Session {
    pub fn new(backend: Arc<dyn Backend>, json: bool) -> Self {
        Self { backend, json, terminal: std::io::stderr().is_terminal() }
    }

    /// If an earlier run ended between changing a folder and writing that down,
    /// the engine makes up for it when it opens. Only then is what it says about
    /// the folder true.
    pub fn wait_for_earlier_work(&self) -> Result<(), Failed> {
        // A safety copy changes nothing in a folder and can take hours.
        while self.backend.jobs()?.iter().any(|job| job.state.is_active() && job.kind != JobKind::KeepCopy) {
            if udm_platform::interrupted() {
                return Err(Failed::Cancelled);
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }

    /// Waits for the safety copies that are being made, because they end with
    /// this program. One that waits for a launcher is left for later. A copy
    /// that fails is told and does not fail the command: it says so again when
    /// asked for.
    pub fn finish_copies(&self) -> Result<(), Failed> {
        // What was just recorded is taken up a moment later.
        std::thread::sleep(POLL);
        let jobs = self.backend.jobs()?;
        for job in jobs.into_iter().filter(|job| job.kind == JobKind::KeepCopy && job.state.is_active()) {
            let waits = job.collection.is_some_and(|id| {
                self.backend.item(id).is_ok_and(|detail| {
                    matches!(detail.copy, CopyState::Behind { why: CopyBehind::LauncherUpdating, .. })
                })
            });
            if waits {
                tell(&format!("The safety copy of {} waits for its launcher.", job.subject));
                continue;
            }
            match self.wait(job.id) {
                Err(Failed::Job(failure)) => tell(&format!("warning: {}: {}", job.subject, failure.detail)),
                result => _ = result?,
            }
        }
        Ok(())
    }

    /// Something that has to be said before the result, such as the direction
    /// of an installation. It never mixes with JSON.
    pub fn say(&self, text: &str) {
        if self.json {
            tell(text);
        } else {
            // The result that follows meets the same problem and reports it.
            let _ = write_line(std::io::stdout().lock(), text);
        }
    }

    fn job(&self, id: JobId) -> Result<JobInfo, Failed> {
        let jobs = self.backend.jobs()?;
        let found = jobs.into_iter().find(|job| job.id == id);
        found.ok_or_else(|| Failed::from(udm_core::Error::internal("a task disappeared")))
    }

    /// Starts a task and waits for it, unless Ctrl+C came before: some tasks
    /// have done their work before they could be stopped.
    pub fn run(&self, start: impl FnOnce(&dyn Backend) -> udm_core::Result<JobId>) -> Result<JobOutcome, Failed> {
        if udm_platform::interrupted() {
            return Err(Failed::Cancelled);
        }
        self.wait(start(&*self.backend)?)
    }

    /// Waits for a task. Ctrl+C asks it to stop, and it is still waited for, so
    /// that it ends at a safe point.
    pub fn wait(&self, id: JobId) -> Result<JobOutcome, Failed> {
        let (mut told, mut asked_to_stop) = (false, false);
        let mut drawn: Option<(Instant, usize)> = None;
        let state = loop {
            let job = self.job(id)?;
            if !job.state.is_active() {
                break job.state;
            }
            if udm_platform::interrupted() && !asked_to_stop {
                if !told {
                    tell(if drawn.is_some() { "\nStopping at a safe point…" } else { "Stopping at a safe point…" });
                    told = true;
                }
                // Refused during a step that cannot be interrupted: ask again.
                asked_to_stop = job.can_cancel && self.backend.cancel_job(id).is_ok();
            }
            if self.terminal
                && let JobState::Running(live) = &job.state
                && drawn.is_none_or(|(at, _)| at.elapsed() >= REDRAW)
            {
                let line = progress_line(live);
                let width = drawn.map_or(0, |(_, width)| width);
                draw(&format!("\r{line:<width$}"));
                drawn = Some((Instant::now(), line.chars().count()));
            }
            std::thread::sleep(POLL);
        };
        if let Some((_, width)) = drawn {
            draw(&format!("\r{:<width$}\r", ""));
        }
        match state {
            JobState::Completed(outcome) => Ok(outcome),
            JobState::Failed(failure) => Err(Failed::Job(failure)),
            _ => Err(Failed::Cancelled),
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_core::Progress;

    use super::*;

    #[test]
    fn progress_says_what_happens_and_only_what_is_known() {
        let progress = Progress::new(Phase::Installing);
        let mut live = LiveProgress { progress, overall: None, bytes_per_second: None, seconds_left: None, peers: 0 };
        assert_eq!(progress_line(&live), "Installing");
        live.progress.total_bytes = Some(0);
        assert_eq!(progress_line(&live), "Installing", "nothing to do is not a division by zero");
        live.progress = Progress { done_bytes: 2_000_000, ..Progress::new(Phase::Discovering) };
        assert_eq!(progress_line(&live), format!("Listing files  {}", format::bytes(2_000_000)));
        live.progress =
            Progress { done_bytes: 2_000_000, total_bytes: Some(4_000_000), ..Progress::new(Phase::Downloading) };
        (live.bytes_per_second, live.seconds_left) = (Some(1_000_000), Some(2));
        let expected = [
            format!("Downloading  {} of {}", format::bytes(2_000_000), format::bytes(4_000_000)),
            format::speed(1_000_000),
            format!("{} left", format::duration(2)),
        ];
        assert_eq!(progress_line(&live), expected.join("  "));
        live.overall = Some(0.429);
        assert_eq!(progress_line(&live), format!(" 42%  {}", expected.join("  ")), "of the whole job");
    }
}
