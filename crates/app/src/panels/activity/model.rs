//! What the panel lists and in which order. Plain data in, plain data out, so
//! that it can be tested without a window.

use udm_api::{JobInfo, JobKind, JobState};

/// More of the history than this is not listed; *Clear finished* removes all.
pub const HISTORY_SHOWN: usize = 40;

#[derive(Debug, Default)]
pub struct Model<'a> {
    pub running: Vec<&'a JobInfo>,
    pub failed: Vec<&'a JobInfo>,
    /// The newest first.
    pub done: Vec<&'a JobInfo>,
}

/// Comparing and looking for app updates are answered where they were asked for.
fn is_news(job: &JobInfo) -> bool {
    !matches!(job.kind, JobKind::Preview | JobKind::AppUpdate)
}

pub fn build(jobs: &[JobInfo]) -> Model<'_> {
    let mut model = Model::default();
    for job in jobs {
        match job.state {
            JobState::Failed(_) => model.failed.push(job),
            JobState::Completed(_) | JobState::Cancelled if is_news(job) => model.done.push(job),
            JobState::Completed(_) | JobState::Cancelled => {}
            _ => model.running.push(job),
        }
    }
    model.done.sort_by_key(|job| std::cmp::Reverse(job.finished.unwrap_or(job.started)));
    model
}

#[cfg(test)]
mod tests {
    use udm_api::{JobId, JobInfo, JobKind, JobOutcome, JobState};

    use super::build;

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
            person: None,
        }
    }

    #[test]
    fn history_is_newest_first() {
        let jobs = [
            job(JobKind::InstallPatch, JobState::Completed(JobOutcome::Done), 10),
            job(JobKind::Download, JobState::Completed(JobOutcome::Done), 20),
            job(JobKind::Upload, JobState::Cancelled, 5),
            // Answered where it was asked for.
            job(JobKind::Preview, JobState::Completed(JobOutcome::Done), 30),
        ];
        let model = build(&jobs);
        let ended: Vec<_> = model.done.iter().map(|job| job.finished).collect();
        assert_eq!(ended, [Some(20), Some(10), Some(5)]);
    }
}
