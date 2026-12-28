//! Work that a dialog has asked for but does not follow yet.

use std::mem::replace;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gpui_kit::{App, BackgroundExecutor};
use udm_api::{Backend, JobId};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// The engine has not named the job yet.
    Waiting,
    Started(JobId),
    /// The dialog has the job.
    Settled,
    /// Nobody waits for it any more.
    Dropped,
}

type Shared = Arc<Mutex<Asked>>;

fn lock(asked: &Shared) -> MutexGuard<'_, Asked> {
    asked.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keep it in the dialog while the answer is out. Dropping it, as closing the
/// dialog does, cancels the job, even one that the engine is only just starting:
/// nothing may go on after somebody pressed *Cancel*.
pub struct JobRequest {
    asked: Shared,
    backend: Arc<dyn Backend>,
    executor: BackgroundExecutor,
}

impl JobRequest {
    pub fn new(cx: &App) -> Self {
        Self {
            asked: Arc::new(Mutex::new(Asked::Waiting)),
            backend: crate::app::backend(cx),
            executor: cx.background_executor().clone(),
        }
    }

    pub fn ticket(&self) -> Ticket {
        Ticket(self.asked.clone())
    }

    /// From now on closing the dialog leaves the job alone.
    pub fn settle(self) {
        *lock(&self.asked) = Asked::Settled;
    }
}

impl Drop for JobRequest {
    fn drop(&mut self) {
        let mut asked = lock(&self.asked);
        if *asked == Asked::Settled {
            return;
        }
        if let Asked::Started(job) = replace(&mut *asked, Asked::Dropped) {
            let backend = self.backend.clone();
            self.executor.spawn(async move { _ = backend.cancel_job(job) }).detach();
        }
    }
}

/// The half of a [`JobRequest`] that goes to the background.
pub struct Ticket(Shared);

impl Ticket {
    /// Names the job that was started, or cancels it when nobody waits for it.
    pub fn started(self, backend: &dyn Backend, job: JobId) -> JobId {
        let mut asked = lock(&self.0);
        if *asked == Asked::Waiting {
            *asked = Asked::Started(job);
            return job;
        }
        drop(asked);
        let _ = backend.cancel_job(job);
        job
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::TestAppContext;
    use udm_api::{Backend, JobId, JobState};

    use super::JobRequest;
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    fn start(cx: &mut TestAppContext) -> (Arc<DemoBackend>, JobRequest, JobId) {
        let backend = Arc::new(DemoBackend::manual(DemoState::Full));
        cx.update(|cx| crate::app::init(backend.clone(), None, cx));
        let item = backend.library().expect("sample library")[2].id;
        let request = cx.update(|cx| JobRequest::new(cx));
        let job = backend.check_files(item).expect("started");
        (backend, request, job)
    }

    fn is_cancelled(backend: &DemoBackend, id: JobId) -> bool {
        let jobs = backend.jobs().expect("jobs");
        jobs.iter().any(|job| job.id == id && matches!(job.state, JobState::Cancelled))
    }

    #[gpui_kit::test]
    fn a_job_nobody_waits_for_is_cancelled(cx: &mut TestAppContext) {
        let (backend, request, job) = start(cx);
        request.ticket().started(backend.as_ref(), job);
        assert!(!is_cancelled(&backend, job));
        drop(request);
        cx.run_until_parked();
        assert!(is_cancelled(&backend, job));
    }

    #[gpui_kit::test]
    fn also_when_the_engine_answers_too_late(cx: &mut TestAppContext) {
        let (backend, request, job) = start(cx);
        let ticket = request.ticket();
        drop(request);
        ticket.started(backend.as_ref(), job);
        assert!(is_cancelled(&backend, job));
    }

    #[gpui_kit::test]
    fn a_job_the_dialog_follows_goes_on(cx: &mut TestAppContext) {
        let (backend, request, job) = start(cx);
        request.ticket().started(backend.as_ref(), job);
        request.settle();
        cx.run_until_parked();
        assert!(!is_cancelled(&backend, job));
    }
}
