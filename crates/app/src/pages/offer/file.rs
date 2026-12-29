//! *A file instead*: a patch from the version a friend has to the one on the page,
//! made here, for somebody who is not online.

use std::path::Path;

use gpui_kit::{App, Context, Task, Window};
use udm_api::{
    BuildId, CollectionId, CreatePatch, Failure, FriendVersion, JobId, JobInfo, JobOutcome, JobState, PatchBase,
    PatchSummary, PatchTarget, PeerRef,
};

use super::OfferPage;
use crate::flows::request::JobRequest;
use crate::pages::new_patch::{file_name, free_path};
use crate::store::{JobWatch, run_in};

pub(super) struct FileFor {
    pub who: PeerRef,
    /// "V1.3.9 to V1.4.1"
    pub between: String,
    work: Option<JobWatch>,
    request: Option<JobRequest>,
    refused: Option<Failure>,
    _task: Task<()>,
}

pub(super) enum Stage {
    /// The engine has not named the job yet.
    Starting,
    Working(Box<JobInfo>),
    Done(PatchSummary),
    Failed(Failure),
}

impl FileFor {
    pub fn new(
        item: CollectionId,
        folder_name: String,
        theirs: FriendVersion,
        (build, title): (BuildId, Option<String>),
        window: &mut Window,
        cx: &mut Context<OfferPage>,
    ) -> Self {
        let named = |title: &Option<String>| title.clone().unwrap_or_else(|| "an unknown version".into());
        let between = format!("{} to {}", named(&theirs.version.title), named(&title));
        let folder = crate::app::store(cx).read(cx).settings().ready().and_then(|now| now.patch_folder.clone());
        let folder = folder.or_else(|| crate::app::documents(cx)).unwrap_or_default();
        let preset = crate::app::store(cx).read(cx).settings().ready().map(|now| now.preset).unwrap_or_default();
        let name = file_name(&format!("{folder_name} {}", title.clone().unwrap_or_default()), Some(&for_whom(&theirs)));
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        let base = theirs.version.build;
        let _task = run_in(
            window,
            cx,
            move |backend| {
                // A drive that was unplugged since is not made up for in silence.
                let output = free_path(Path::new(&folder), &name);
                let job = backend.create_patch(CreatePatch {
                    new: PatchTarget::KnownVersion { item, build },
                    base: PatchBase::KnownVersion { item, build: base },
                    output,
                    preset,
                    label: title,
                    notes: String::new(),
                })?;
                Ok(ticket.started(backend, job))
            },
            |page: &mut OfferPage, started, window, cx| {
                let Some(file) = &mut page.file else { return };
                let request = file.request.take();
                match started {
                    Ok(job) => {
                        if let Some(request) = request {
                            request.settle();
                        }
                        file.work = Some(JobWatch::new(job, window, cx, |page: &mut OfferPage, job, window, cx| {
                            match &job.state {
                                JobState::Failed(failure) => {
                                    if let Some(file) = &mut page.file {
                                        file.refused = Some(failure.clone());
                                    }
                                }
                                JobState::Completed(JobOutcome::PatchCreated(_)) => {}
                                JobState::Cancelled | JobState::Completed(_) => page.file = None,
                                _ => return cx.notify(),
                            }
                            page.resting.focus(window, cx);
                            cx.notify();
                        }));
                    }
                    Err(failure) => file.refused = Some(failure),
                }
                cx.notify();
            },
        );
        Self { who: theirs.who, between, work: None, request: Some(request), refused: None, _task }
    }

    pub fn job(&self) -> Option<JobId> {
        self.work.as_ref().map(JobWatch::id)
    }

    pub fn stage(&self, cx: &App) -> Stage {
        if let Some(failure) = &self.refused {
            return Stage::Failed(failure.clone());
        }
        match self.job().and_then(|job| crate::app::store(cx).read(cx).job(job)) {
            Some(JobInfo { state: JobState::Completed(JobOutcome::PatchCreated(patch)), .. }) => {
                Stage::Done(patch.clone())
            }
            Some(job) if job.state.is_active() => Stage::Working(Box::new(job.clone())),
            _ => Stage::Starting,
        }
    }

    pub fn is_working(&self, cx: &App) -> bool {
        matches!(self.stage(cx), Stage::Starting | Stage::Working(_))
    }
}

/// "for Sam"
fn for_whom(theirs: &FriendVersion) -> String {
    format!("for {}", theirs.who.name)
}
