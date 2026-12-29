//! What a job is called and what it says, in every state.

use udm_api::{JobInfo, JobKind, JobOutcome, JobState, LiveProgress, Phase, format};

use crate::ui::{done_line, finished_news, job_title, moves_kept_versions, percent, time_left, who_gets};

/// What it does, did, or could not do: "Getting Orbital Sandbox", "Got Orbital
/// Sandbox", "Could not get Orbital Sandbox".
pub fn title(job: &JobInfo) -> String {
    let what = &job.subject;
    let action = || match job.kind {
        JobKind::Scan => format!("read the files of {what}"),
        JobKind::Check => format!("check the files of {what}"),
        JobKind::Preview => format!("compare versions of {what}"),
        JobKind::Download | JobKind::Upload => format!("get {what}"),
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
    // What somebody else gets is not what this PC did or did not do.
    let failed = |could_not: &str| match job.kind {
        JobKind::Upload => format!("{} {} {}", who_gets(job), could_not.to_lowercase(), action()),
        _ => format!("{could_not} {}", action()),
    };
    match &job.state {
        JobState::Failed(_) => failed("Could not"),
        JobState::Cancelled => failed("Did not"),
        // How big it is stands beside it.
        JobState::Completed(JobOutcome::PatchCreated(_)) => format!("Patch created for {what}"),
        JobState::Completed(_) => finished_news(job).map_or_else(|| job_title(job), |(news, _)| news),
        _ => job_title(job),
    }
}

/// The step an active job is at, and how much of that step is done: "2.6 of
/// 6.0 GB, from 2 PCs". The amounts are of the step and not of the whole, so they
/// stand here and not at the percentage.
pub fn step(job: &JobInfo) -> String {
    let from = match &job.state {
        JobState::Running(live) if job.kind == JobKind::Download && live.progress.phase == Phase::Downloading => {
            (live.peers > 1).then(|| format!("from {} PCs", live.peers))
        }
        _ => None,
    };
    [Some(done_line(job)), from].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// How far it is: "35%, 68 MB/s, 4 minutes left".
pub fn line(job: &JobInfo) -> String {
    let (live, paused) = match &job.state {
        JobState::Running(live) => (live, false),
        JobState::Paused(live) => (live, true),
        _ => return String::new(),
    };
    let pace = if paused { vec!["paused".to_string()] } else { pace(live) };
    live.overall.map(percent).into_iter().chain(pace).collect::<Vec<_>>().join(", ")
}

/// "68 MB/s" and "4 minutes left"
fn pace(live: &LiveProgress) -> Vec<String> {
    live.bytes_per_second.map(format::speed).into_iter().chain(live.seconds_left.map(time_left)).collect()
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
        DeviceId, ErrorKind, Failure, InstallSummary, JobId, JobInfo, JobKind, JobOutcome, JobState, LiveProgress,
        PeerRef, Phase, Presence, Progress,
    };

    use super::{ending, line, step, title};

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
            states.clone().map(|state| title(&job(JobKind::Download, state))),
            ["Getting Hollow Reach", "Got Hollow Reach", "Could not get Hollow Reach", "Did not get Hollow Reach"]
        );
        // What somebody else gets is told of them, by name as long as it is known.
        let theirs = |name: &str, state| {
            let person = Some(PeerRef { id: DeviceId([7; 32]), name: name.into(), presence: Presence::Direct });
            title(&JobInfo { person, ..job(JobKind::Upload, state) })
        };
        assert_eq!(
            states.map(|state| theirs("Robin", state)),
            [
                "Robin is getting Hollow Reach",
                "Robin got Hollow Reach",
                "Robin could not get Hollow Reach",
                "Robin did not get Hollow Reach"
            ]
        );
        assert_eq!(theirs("", JobState::Queued), "Someone is getting Hollow Reach");
        assert_eq!(title(&job(JobKind::Upload, JobState::Queued)), "Someone is getting Hollow Reach");
    }

    #[test]
    fn moving_what_is_kept_is_not_called_freeing_up_space() {
        let cleaning = job(JobKind::CleanUp, JobState::Cancelled);
        assert_eq!(title(&cleaning), "Did not free up space");
        let moving = JobInfo { subject: "Moving kept versions".into(), ..cleaning };
        assert_eq!(title(&moving), "Did not move the kept versions");
    }

    #[test]
    fn the_step_has_its_amounts_and_from_how_many_it_comes() {
        let step = |kind, state| step(&job(kind, state));
        assert_eq!(step(JobKind::Upload, JobState::Running(live(1))), "512 MB of 2.0 GB");
        assert_eq!(step(JobKind::Download, JobState::Running(live(1))), "512 MB of 2.0 GB");
        assert_eq!(step(JobKind::Download, JobState::Running(live(2))), "512 MB of 2.0 GB, from 2 PCs");
        // Nothing comes from anybody while it stands still.
        assert_eq!(step(JobKind::Download, JobState::Paused(live(2))), "512 MB of 2.0 GB");
        // What is only put in place has no amounts worth telling.
        let mut installing = live(0);
        installing.progress.phase = Phase::Installing;
        assert_eq!(step(JobKind::Download, JobState::Running(installing)), "Putting files in place");
    }

    #[test]
    fn a_pace_is_told_only_where_it_is_known() {
        assert_eq!(line(&job(JobKind::Download, JobState::Running(live(1)))), "25%, 10 MB/s, 3 minutes left");
        assert_eq!(line(&job(JobKind::Download, JobState::Paused(live(1)))), "25%, paused");
        assert_eq!(line(&job(JobKind::Download, JobState::Queued)), "");
        let unknown = LiveProgress {
            progress: Progress::new(Phase::Planning),
            overall: None,
            bytes_per_second: None,
            seconds_left: None,
            peers: 0,
        };
        assert_eq!(line(&job(JobKind::Scan, JobState::Running(unknown))), "");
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
