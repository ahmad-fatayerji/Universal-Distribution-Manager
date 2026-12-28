//! What a transfer is called and what it says, in every state.

use udm_api::{JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase, format};

use crate::ui::{finished_news, job_title, phase_amounts, phase_label};

/// What it does, did, or could not do: "Receiving Orbital Sandbox", "Received
/// Orbital Sandbox", "Could not receive Orbital Sandbox".
pub fn title(job: &JobInfo) -> String {
    let what = &job.subject;
    let action = match job.kind {
        JobKind::Download => format!("receive {what}"),
        JobKind::Upload => format!("send {what}"),
        JobKind::InstallPatch => format!("install the patch for {what}"),
        JobKind::CreatePatch => format!("create the patch for {what}"),
        JobKind::Share => format!("share {what}"),
        // No transfers, so not on this page.
        _ => return job_title(job),
    };
    match &job.state {
        JobState::Failed(_) => format!("Could not {action}"),
        JobState::Cancelled => format!("Did not {action}"),
        JobState::Completed(_) => finished_news(job).map_or_else(|| job_title(job), |(news, _)| news),
        _ => job_title(job),
    }
}

/// The step an active transfer is at, with how many others, and how much of that
/// step is done: "Downloading from 2 devices · 2.1 GB of 6.0 GB". The amounts are
/// of the step and not of the whole, so they stand here and not at the bar.
pub fn step(job: &JobInfo) -> String {
    let (live, paused) = match &job.state {
        JobState::Running(live) => (live, false),
        JobState::Paused(live) => (live, true),
        _ => return "Waiting to start".into(),
    };
    let sends = matches!(job.kind, JobKind::Upload | JobKind::Share);
    let devices = (live.peers > 0).then(|| format::plural(live.peers.into(), "device", "devices"));
    let step = match (live.progress.phase, sends, devices) {
        _ if paused => "Paused".into(),
        (Phase::Downloading, true, Some(devices)) => format!("Sending to {devices}"),
        (Phase::Downloading, true, None) => "Sending".into(),
        (Phase::Downloading, false, Some(devices)) => format!("Downloading from {devices}"),
        (phase, ..) => phase_label(phase).into(),
    };
    [Some(step), phase_amounts(&live.progress)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// "68 MB/s · 4 min left"
pub fn pace(live: &LiveProgress) -> String {
    let speed = live.bytes_per_second.map(format::speed);
    let left = live.seconds_left.map(|seconds| format!("{} left", format::duration(seconds)));
    speed.into_iter().chain(left).collect::<Vec<_>>().join(" · ")
}

/// How a transfer ended, in one line below its title.
pub fn ending(job: &JobInfo) -> String {
    match &job.state {
        JobState::Completed(JobOutcome::Installed(summary)) => {
            let downloaded = format::bytes(summary.downloaded_bytes);
            match format::saved_percent(summary.downloaded_bytes, summary.full_size) {
                _ if summary.downloaded_bytes == 0 => "Nothing had to be downloaded".into(),
                Some(_) => format!("Downloaded {downloaded} instead of {}", format::bytes(summary.full_size)),
                None => format!("Downloaded {downloaded}"),
            }
        }
        JobState::Completed(JobOutcome::PatchCreated(patch)) => {
            format!("The patch is {} instead of {}", format::bytes(patch.patch_bytes), format::bytes(patch.full_size))
        }
        JobState::Completed(_) => "Finished".into(),
        JobState::Failed(failure) => format!("{}. {}", failure.title, failure.advice),
        JobState::Cancelled if job.kind == JobKind::Upload => "Cancelled".into(),
        JobState::Cancelled => "Cancelled. Nothing was changed".into(),
        _ => step(job),
    }
}

/// What was needed and what all of it would have been, where that says something.
pub fn saving(job: &JobInfo) -> Option<(u64, u64)> {
    let (needed, full) = match &job.state {
        JobState::Completed(JobOutcome::Installed(summary)) => (summary.downloaded_bytes, summary.full_size),
        JobState::Completed(JobOutcome::PatchCreated(patch)) => (patch.patch_bytes, patch.full_size),
        _ => return None,
    };
    format::saved_percent(needed, full).map(|_| (needed, full))
}

#[cfg(test)]
mod tests {
    use udm_api::{
        ErrorKind, Failure, InstallSummary, JobId, JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase,
        Progress,
    };

    use super::{ending, pace, saving, step, title};

    fn job(kind: JobKind, state: JobState) -> JobInfo {
        JobInfo {
            id: JobId::new(),
            kind,
            subject: "Hollow Reach".into(),
            collection: None,
            state,
            started: 0,
            finished: None,
            can_pause: true,
            can_cancel: true,
            can_retry: false,
            update: None,
        }
    }

    fn live(peers: u32) -> LiveProgress {
        let mut progress = Progress::new(Phase::Downloading);
        progress.done_bytes = 512 << 20;
        progress.total_bytes = Some(2 << 30);
        LiveProgress { progress, overall: Some(0.25), bytes_per_second: Some(10 << 20), seconds_left: Some(154), peers }
    }

    #[test]
    fn a_title_says_whether_it_happens_happened_or_failed() {
        let failure = Failure {
            kind: ErrorKind::Network,
            title: String::new(),
            advice: String::new(),
            detail: String::new(),
            can_retry: true,
        };
        let states = [
            JobState::Running(live(1)),
            JobState::Completed(JobOutcome::Done),
            JobState::Failed(failure),
            JobState::Cancelled,
        ];
        assert_eq!(
            states.map(|state| title(&job(JobKind::Download, state))),
            [
                "Receiving Hollow Reach",
                "Received Hollow Reach",
                "Could not receive Hollow Reach",
                "Did not receive Hollow Reach"
            ]
        );
    }

    #[test]
    fn sending_is_never_called_downloading() {
        let step = |kind, state| step(&job(kind, state));
        let sent = "512 MB of 2.0 GB";
        assert_eq!(step(JobKind::Upload, JobState::Running(live(1))), format!("Sending to 1 device · {sent}"));
        assert_eq!(step(JobKind::Upload, JobState::Running(live(0))), format!("Sending · {sent}"));
        assert_eq!(step(JobKind::Download, JobState::Running(live(2))), format!("Downloading from 2 devices · {sent}"));
        assert_eq!(step(JobKind::Download, JobState::Paused(live(2))), format!("Paused · {sent}"));
        // What is only put in place has no amounts worth telling.
        let mut installing = live(0);
        installing.progress.phase = Phase::Installing;
        assert_eq!(step(JobKind::Download, JobState::Running(installing)), "Putting files in place");
    }

    #[test]
    fn a_pace_is_told_only_where_it_is_known() {
        assert_eq!(pace(&live(1)), "10 MB/s · 3 min left");
        let unknown = LiveProgress {
            progress: Progress::new(Phase::Planning),
            overall: None,
            bytes_per_second: None,
            seconds_left: None,
            peers: 0,
        };
        assert_eq!(pace(&unknown), "");
    }

    #[test]
    fn a_saving_is_shown_only_where_there_is_one() {
        let installed = |downloaded_bytes, full_size| {
            let summary = InstallSummary { downloaded_bytes, full_size, ..Default::default() };
            job(JobKind::Download, JobState::Completed(JobOutcome::Installed(summary)))
        };
        assert_eq!(saving(&installed(1 << 30, 10 << 30)), Some((1 << 30, 10 << 30)));
        assert_eq!(ending(&installed(1 << 30, 10 << 30)), "Downloaded 1.0 GB instead of 10 GB");
        assert_eq!(saving(&installed(10 << 30, 10 << 30)), None);
        assert_eq!(ending(&installed(10 << 30, 10 << 30)), "Downloaded 10 GB");
        assert_eq!(ending(&installed(0, 10 << 30)), "Nothing had to be downloaded");
    }
}
