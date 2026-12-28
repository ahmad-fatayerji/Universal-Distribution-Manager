//! What the Transfers page lists, in which order, and what it adds up to.
//! Plain data in, plain data out, so that it can be tested without a window.

use std::collections::HashMap;

use gpui_kit::Global;
use udm_api::{CalendarDate, InterruptedUpdate, JobId, JobInfo, JobOutcome, JobState, TransactionId, UnixTime, format};

use crate::ui::day_at;

/// One line of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// The page's title and what can be done with all of it.
    Top,
    Heading(Group),
    Active(JobId),
    Interrupted(TransactionId),
    Failed(JobId),
    /// What all updates so far needed, together.
    Totals,
    Day(CalendarDate),
    /// A finished job; `first` and `last` say where its day's card begins and ends.
    Done {
        job: JobId,
        first: bool,
        last: bool,
    },
}

impl Row {
    /// The job it is about.
    pub fn job(self) -> Option<JobId> {
        match self {
            Self::Active(job) | Self::Failed(job) | Self::Done { job, .. } => Some(job),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Active,
    Attention,
    Finished,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Self::Active => "In progress",
            Self::Attention => "Needs attention",
            Self::Finished => "Finished",
        }
    }
}

/// What updates saved, added up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub downloaded: u64,
    /// Not downloaded because it was already on this PC.
    pub saved: u64,
}

impl Totals {
    pub fn full(self) -> u64 {
        self.downloaded.saturating_add(self.saved)
    }

    fn add(&mut self, other: Totals) {
        self.downloaded = self.downloaded.saturating_add(other.downloaded);
        self.saved = self.saved.saturating_add(other.saved);
    }

    /// What an update that is finished needed.
    fn of(job: &JobInfo) -> Option<Self> {
        match &job.state {
            JobState::Completed(JobOutcome::Installed(summary)) if job.kind.is_transfer() => Some(Self {
                downloaded: summary.downloaded_bytes,
                saved: summary.full_size.saturating_sub(summary.downloaded_bytes),
            }),
            _ => None,
        }
    }
}

/// What finished updates needed, by job: nothing counts twice, and what is taken
/// off the list still counts. Kept until the app closes.
#[derive(Debug, Default)]
pub struct Ledger(HashMap<JobId, Totals>);

impl Global for Ledger {}

impl Ledger {
    /// Notes what is new in `jobs` and adds everything up.
    pub fn count(&mut self, jobs: &[(JobId, Totals)]) -> Totals {
        self.0.extend(jobs.iter().copied());
        self.0.values().fold(Totals::default(), |mut sum, one| {
            sum.add(*one);
            sum
        })
    }

    pub fn entries(jobs: &[JobInfo]) -> Vec<(JobId, Totals)> {
        jobs.iter().filter_map(|job| Some((job.id, Totals::of(job)?))).collect()
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Model {
    /// Empty when there is nothing to list.
    pub rows: Vec<Row>,
    /// In the order they are listed.
    pub active: Vec<JobId>,
    pub paused: usize,
    pub attention: usize,
    /// Finished jobs, failed ones included: what "Clear finished" removes.
    pub finished: usize,
    pub totals: Totals,
}

impl Model {
    /// "1 running · 1 paused · 2 need attention"
    pub fn status(&self) -> String {
        let running = self.active.len() - self.paused;
        let needs = if self.attention == 1 { "needs attention" } else { "need attention" };
        let parts: Vec<_> = [(running, "running"), (self.paused, "paused"), (self.attention, needs)]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, what)| format!("{} {what}", format::count(count as u64)))
            .collect();
        if parts.is_empty() { "Nothing is running".into() } else { parts.join(" · ") }
    }
}

fn ended(job: &JobInfo) -> UnixTime {
    job.finished.unwrap_or(job.started)
}

/// `jobs` in the store's order; `totals` also has what was cleared earlier.
/// `offset` says how far the local clock is from UTC at a moment.
pub fn build(
    jobs: &[JobInfo],
    interrupted: &[InterruptedUpdate],
    totals: Totals,
    offset: impl Fn(UnixTime) -> i32,
) -> Model {
    let transfers = || jobs.iter().filter(|job| job.kind.is_transfer());
    let active: Vec<_> = transfers().filter(|job| job.state.is_active()).collect();
    let failed: Vec<_> = transfers().filter(|job| matches!(job.state, JobState::Failed(_))).collect();
    // Each with its day: Windows is asked once per job, not at every comparison.
    let mut done: Vec<_> = transfers()
        .filter(|job| matches!(job.state, JobState::Completed(_) | JobState::Cancelled))
        .map(|job| (job, day_at(ended(job), &offset)))
        .collect();
    done.sort_by_key(|(job, _)| std::cmp::Reverse(ended(job)));

    let mut rows = vec![Row::Top];
    if !active.is_empty() {
        rows.push(Row::Heading(Group::Active));
        rows.extend(active.iter().map(|job| Row::Active(job.id)));
    }
    let attention = failed.len() + interrupted.len();
    if attention > 0 {
        rows.push(Row::Heading(Group::Attention));
        rows.extend(interrupted.iter().map(|update| Row::Interrupted(update.id)));
        rows.extend(failed.iter().map(|job| Row::Failed(job.id)));
    }
    let saved = totals.full() > 0;
    if saved || !done.is_empty() {
        rows.push(Row::Heading(Group::Finished));
        rows.extend(saved.then_some(Row::Totals));
        for day in done.chunk_by(|(_, a), (_, b)| a == b) {
            rows.push(Row::Day(day[0].1));
            rows.extend(day.iter().enumerate().map(|(at, (job, _))| Row::Done {
                job: job.id,
                first: at == 0,
                last: at + 1 == day.len(),
            }));
        }
    }
    if rows.len() == 1 {
        rows.clear();
    }
    Model {
        rows,
        paused: active.iter().filter(|job| matches!(job.state, JobState::Paused(_))).count(),
        active: active.iter().map(|job| job.id).collect(),
        attention,
        finished: failed.len() + done.len(),
        totals,
    }
}

/// The smallest replacement that turns `old` into `new`, so that a list keeps
/// its scroll position: the range of `old` to replace and how many rows of `new`
/// go there.
pub fn changed_range(old: &[Row], new: &[Row]) -> Option<(std::ops::Range<usize>, usize)> {
    if old == new {
        return None;
    }
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    Some((start..old.len() - end, new.len() - end - start))
}

#[cfg(test)]
mod tests {
    use udm_api::{InstallSummary, JobId, JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase, Progress};

    use super::{Group, Ledger, Row, Totals, build, changed_range};

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_798_459_200;

    fn job(kind: JobKind, state: JobState, finished: i64) -> JobInfo {
        JobInfo {
            id: JobId::new(),
            kind,
            subject: "Hollow Reach".into(),
            collection: None,
            state,
            started: finished,
            finished: Some(finished),
            can_pause: false,
            can_cancel: false,
            can_retry: false,
            update: None,
        }
    }

    fn installed(downloaded: u64, full: u64) -> JobState {
        let summary = InstallSummary { downloaded_bytes: downloaded, full_size: full, ..Default::default() };
        JobState::Completed(JobOutcome::Installed(summary))
    }

    #[test]
    fn history_is_grouped_by_day_and_adds_up_the_saving() {
        let jobs = [
            job(JobKind::Download, installed(10, 100), NOW),
            job(JobKind::InstallPatch, installed(5, 50), NOW - DAY),
            job(JobKind::Upload, JobState::Cancelled, NOW - DAY - 5),
            // Not a transfer.
            job(JobKind::Check, JobState::Completed(JobOutcome::Done), NOW),
        ];
        let mut ledger = Ledger::default();
        let totals = ledger.count(&Ledger::entries(&jobs));
        assert_eq!(totals, Totals { downloaded: 15, saved: 135 });
        assert_eq!(ledger.count(&Ledger::entries(&jobs[1..])), totals, "nothing counts twice or is forgotten");
        let model = build(&jobs, &[], totals, |_| 0);
        assert_eq!((model.active.len(), model.attention, model.finished), (0, 0, 3));
        assert_eq!(model.status(), "Nothing is running");
        let days = model.rows.iter().filter(|row| matches!(row, Row::Day(_))).count();
        assert_eq!(days, 2);
        let edges: Vec<_> = model
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Done { first, last, .. } => Some((*first, *last)),
                _ => None,
            })
            .collect();
        assert_eq!(edges, [(true, true), (true, false), (false, true)]);
    }

    #[test]
    fn nothing_to_show_means_no_rows() {
        assert!(build(&[], &[], Totals::default(), |_| 0).rows.is_empty());
        // What was saved stays, also when the list is cleared.
        let cleared = build(&[], &[], Totals { downloaded: 1, saved: 9 }, |_| 0);
        assert_eq!(cleared.rows, [Row::Top, Row::Heading(Group::Finished), Row::Totals]);
    }

    #[test]
    fn a_paused_transfer_does_not_count_as_running() {
        let live = || LiveProgress {
            progress: Progress::new(Phase::Downloading),
            overall: None,
            bytes_per_second: None,
            seconds_left: None,
            peers: 0,
        };
        let jobs =
            [job(JobKind::Download, JobState::Running(live()), 0), job(JobKind::Upload, JobState::Paused(live()), 0)];
        assert_eq!(build(&jobs, &[], Totals::default(), |_| 0).status(), "1 running · 1 paused");
    }

    #[test]
    fn days_are_those_of_the_local_clock() {
        // Noon UTC and an hour before the following midnight.
        let jobs =
            [job(JobKind::Download, installed(1, 2), NOW + 11 * 3_600), job(JobKind::Download, installed(1, 2), NOW)];
        let days = |offset: i32| {
            let model = build(&jobs, &[], Totals::default(), |_| offset);
            model.rows.iter().filter(|row| matches!(row, Row::Day(_))).count()
        };
        assert_eq!((days(0), days(2 * 3_600)), (1, 2));
    }

    #[test]
    fn only_what_changed_is_replaced() {
        let a = Row::Active(JobId::new());
        let b = Row::Failed(JobId::new());
        let old = [Row::Top, a, Row::Totals];
        assert_eq!(changed_range(&old, &old), None);
        assert_eq!(changed_range(&old, &[Row::Top, b, a, Row::Totals]), Some((1..1, 1)));
        assert_eq!(changed_range(&old, &[Row::Top, Row::Totals]), Some((1..2, 0)));
        assert_eq!(changed_range(&[], &old), Some((0..0, 3)));
    }
}
