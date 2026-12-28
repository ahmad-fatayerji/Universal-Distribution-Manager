//! What a job is called and what it says, in every state.

use udm_api::{JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase, format};

use crate::ui::{finished_news, job_title, moves_kept_versions, percent, phase_amounts, phase_label};

/// What it does, did, or could not do: "Downloading Orbital Sandbox",
/// "Downloaded Orbital Sandbox", "Could not download Orbital Sandbox".
pub fn title(job: &JobInfo) -> String {
    let what = &job.subject;
    let action = || match job.kind {
        JobKind::Scan => format!("read the files of {what}"),
        JobKind::Check => format!("check the files of {what}"),
        JobKind::Preview => format!("compare versions of {what}"),
        JobKind::Download => format!("download {what}"),
        JobKind::Upload => format!("send {what}"),
        JobKind::InstallPatch => format!("install the patch for {what}"),
        JobKind::SwitchVersion => format!("change the version of {what}"),
        JobKind::SwitchProfile => format!("change the add-ons of {what}"),
        JobKind::CreatePatch => format!("create the patch for {what}"),
        JobKind::ImportPackage => format!("add the add-on {what}"),
        JobKind::Share => format!("share {what}"),
        JobKind::CleanUp if moves_kept_versions(job) => "move the kept versions".into(),
        JobKind::CleanUp => "free up space".into(),
        JobKind::KeepCopy => format!("keep a copy of {what}"),
        JobKind::Recovery => format!("recover {what}"),
        JobKind::Invitation => format!("accept the invitation {what}"),
        JobKind::Export => format!("save {what}"),
        JobKind::AppUpdate => "update this app".into(),
    };
    match &job.state {
        JobState::Failed(_) => format!("Could not {}", action()),
        JobState::Cancelled => format!("Did not {}", action()),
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

/// The one line below the bar: "35% · 68 MB/s · 4 min left", and where no speed is
/// known what is being done: "4% · Reading files".
pub fn line(job: &JobInfo) -> String {
    let (live, paused) = match &job.state {
        JobState::Running(live) => (live, false),
        JobState::Paused(live) => (live, true),
        _ => return step(job),
    };
    let doing = match pace(live) {
        _ if paused => "Paused".to_string(),
        pace if pace.is_empty() => phase_label(live.progress.phase).to_string(),
        pace => pace,
    };
    live.overall.map(percent).into_iter().chain([doing]).collect::<Vec<_>>().join(" · ")
}

/// "68 MB/s · 4 min left"
fn pace(live: &LiveProgress) -> String {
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
                _ if summary.downloaded_bytes == 0 => "Nothing to download".into(),
                Some(_) => format!("{downloaded} instead of {}", format::bytes(summary.full_size)),
                None => downloaded,
            }
        }
        JobState::Completed(JobOutcome::PatchCreated(patch)) => {
            format!("{} instead of {}", format::bytes(patch.patch_bytes), format::bytes(patch.full_size))
        }
        JobState::Completed(_) => "Finished".into(),
        JobState::Failed(failure) => format!("{}. {}", failure.title, crate::ui::advice(failure)),
        JobState::Cancelled => match job.kind {
            JobKind::Upload | JobKind::Share => "Cancelled".into(),
            JobKind::Recovery => "Cancelled. The update is still unfinished".into(),
            _ => "Cancelled. Nothing was changed".into(),
        },
        _ => step(job),
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{
        ErrorKind, Failure, InstallSummary, JobId, JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase,
        Progress,
    };

    use crate::ui::phase_label;

    use super::{ending, line, pace, step, title};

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
            person: None,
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
                "Downloading Hollow Reach",
                "Downloaded Hollow Reach",
                "Could not download Hollow Reach",
                "Did not download Hollow Reach"
            ]
        );
    }

    #[test]
    fn moving_what_is_kept_is_not_called_freeing_up_space() {
        let cleaning = job(JobKind::CleanUp, JobState::Cancelled);
        assert_eq!(title(&cleaning), "Did not free up space");
        let moving = JobInfo { subject: "Moving kept versions".into(), ..cleaning };
        assert_eq!(title(&moving), "Did not move the kept versions");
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
        // Then the line says what is being done instead.
        assert_eq!(line(&job(JobKind::Scan, JobState::Running(unknown))), phase_label(Phase::Planning));
        assert_eq!(line(&job(JobKind::Download, JobState::Running(live(1)))), "25% · 10 MB/s · 3 min left");
        assert_eq!(line(&job(JobKind::Download, JobState::Paused(live(1)))), "25% · Paused");
    }

    #[test]
    fn a_cancelled_recovery_does_not_say_that_all_is_well() {
        let cancelled = |kind| ending(&job(kind, JobState::Cancelled));
        assert_eq!(cancelled(JobKind::Download), "Cancelled. Nothing was changed");
        assert_eq!(cancelled(JobKind::Recovery), "Cancelled. The update is still unfinished");
        assert_eq!(cancelled(JobKind::Upload), "Cancelled");
    }

    #[test]
    fn a_saving_is_shown_only_where_there_is_one() {
        let installed = |downloaded_bytes, full_size| {
            let summary = InstallSummary { downloaded_bytes, full_size, ..Default::default() };
            job(JobKind::Download, JobState::Completed(JobOutcome::Installed(summary)))
        };
        assert_eq!(ending(&installed(1 << 30, 10 << 30)), "1.0 GB instead of 10 GB");
        assert_eq!(ending(&installed(10 << 30, 10 << 30)), "10 GB");
        assert_eq!(ending(&installed(0, 10 << 30)), "Nothing to download");
    }
}
