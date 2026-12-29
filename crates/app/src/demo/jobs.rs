//! Sample background work: progress that really advances, job by job, and can
//! be tried again or removed from the list. What it changes is in `effects`.

use std::path::PathBuf;

use udm_api::*;

use super::seed::{NOW, id};
use super::state::{State, not_found};

/// What finishing a job does.
#[derive(Clone)]
pub enum Effect {
    Preview(Box<UpdateSource>),
    Install { preview: PreviewId, keep_previous: bool },
    Scan(CollectionId),
    LeaveOut(CollectionId, Vec<String>),
    Check(CollectionId),
    Relocate(CollectionId, PathBuf),
    Recover(TransactionId),
    Patch(CreatePatch),
    PreviewImport(CollectionId, PackageSource),
    Import(ImportPackage),
    Export(PathBuf),
    Share(CollectionId, Vec<Audience>),
    CleanUp(Option<CollectionId>),
    RemoveKept(CollectionId, BuildId),
    Invitation(InvitationInfo),
    AppCheck,
    AppInstall,
    Summary(InstallSummary),
    KeepCopy(CollectionId),
    Nothing,
}

/// How a failed or cancelled job is done again.
#[derive(Clone)]
pub enum Again {
    Same(Box<Effect>),
    /// Previewed again first, from what [`JobInfo::update`] says.
    Install {
        keep_previous: bool,
    },
}

pub struct Job {
    pub info: JobInfo,
    pub effect: Effect,
    pub total_bytes: u64,
    /// Seconds of work, and seconds done.
    pub duration: f32,
    pub elapsed: f32,
    pub again: Option<Again>,
    /// The error that ends it halfway, for the states that need one.
    pub fails: Option<(ErrorKind, &'static str)>,
}

/// The phase at this point of the whole job, and where it begins and ends.
fn phase(kind: JobKind, fraction: f32) -> (Phase, f32, f32) {
    let only = |phase| (phase, 0.0, 1.0);
    match kind {
        JobKind::Scan | JobKind::Check => only(Phase::Scanning),
        JobKind::Preview => only(Phase::Planning),
        JobKind::CreatePatch => only(Phase::Compressing),
        JobKind::CleanUp => only(Phase::CleaningUp),
        JobKind::KeepCopy => only(Phase::KeepingHistory),
        JobKind::Upload => only(Phase::Downloading),
        JobKind::Download | JobKind::AppUpdate if fraction < 0.8 => (Phase::Downloading, 0.0, 0.8),
        JobKind::Download | JobKind::AppUpdate => (Phase::Installing, 0.8, 1.0),
        _ if fraction < 0.5 => (Phase::Rebuilding, 0.0, 0.5),
        _ if fraction < 0.8 => (Phase::Verifying, 0.5, 0.8),
        _ => (Phase::Installing, 0.8, 1.0),
    }
}

impl Job {
    pub fn cancel(&mut self, events: &mut Vec<Event>) {
        if self.info.state.is_active() {
            self.finish(JobState::Cancelled, NOW, events);
            events.extend(self.info.collection.map(Event::ItemChanged));
        }
    }

    fn finish(&mut self, state: JobState, at: UnixTime, events: &mut Vec<Event>) {
        self.info.can_retry = self.again.is_some() && matches!(state, JobState::Failed(_) | JobState::Cancelled);
        self.info.state = state;
        self.info.finished = Some(at);
        events.push(Event::JobChanged(Box::new(self.info.clone())));
    }

    pub fn progress(&self) -> LiveProgress {
        let fraction = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let (phase, from, to) = match self.effect {
            Effect::AppCheck => (Phase::Discovering, 0.0, 1.0),
            _ => phase(self.info.kind, fraction),
        };
        let mut progress = Progress::new(phase);
        progress.total_bytes = Some(self.total_bytes);
        // Each phase starts again at zero; `overall` is what never goes back.
        let within = ((fraction - from) / (to - from)).clamp(0.0, 1.0);
        progress.done_bytes = (self.total_bytes as f64 * f64::from(within)) as u64;
        let speed = (self.total_bytes as f32 / self.duration) as u64;
        LiveProgress {
            progress,
            overall: (self.total_bytes > 0).then_some(fraction),
            bytes_per_second: (speed > 0).then_some(speed),
            seconds_left: (speed > 0).then(|| (self.duration - self.elapsed).max(0.0).ceil() as u64),
            peers: match self.info.kind {
                JobKind::Download => 2,
                JobKind::Upload => 1,
                _ => 0,
            },
        }
    }
}

impl State {
    /// Queues work and returns its id. `seconds` is how long it takes.
    #[allow(clippy::too_many_arguments, reason = "a flat description of one job")]
    pub fn start(
        &mut self,
        kind: JobKind,
        collection: Option<CollectionId>,
        subject: String,
        seconds: f32,
        total_bytes: u64,
        effect: Effect,
        events: &mut Vec<Event>,
    ) -> JobId {
        self.clock += 1;
        let id = id(1_000 + self.clock as u128);
        let mut job = Job {
            info: JobInfo {
                id,
                kind,
                subject,
                collection,
                state: JobState::Queued,
                started: NOW + self.clock,
                finished: None,
                can_pause: matches!(
                    kind,
                    JobKind::Download | JobKind::Upload | JobKind::Scan | JobKind::Check | JobKind::KeepCopy
                ),
                can_cancel: kind != JobKind::AppUpdate,
                can_retry: false,
                update: None,
                person: None,
            },
            again: match effect {
                Effect::Summary(_) | Effect::Nothing | Effect::Install { .. } => None,
                _ => Some(Again::Same(Box::new(effect.clone()))),
            },
            fails: None,
            effect,
            total_bytes,
            duration: seconds,
            elapsed: 0.0,
        };
        job.info.state = JobState::Running(job.progress());
        events.push(Event::JobChanged(Box::new(job.info.clone())));
        self.jobs.insert(0, job);
        if let Some(id) = collection {
            events.push(Event::ItemChanged(id));
        }
        id
    }

    /// Advances every running job.
    pub fn advance(&mut self, seconds: f32, events: &mut Vec<Event>) {
        if let Some(left) = &mut self.offer_in {
            *left -= seconds;
            if *left <= 0.0 {
                self.offer_in = None;
                self.offer_something(events);
            }
        }
        self.go_on_with_copies(seconds, events);
        self.use_invitations(seconds, events);
        self.tell_of_progress(seconds, events);
        let mut finished = Vec::new();
        for (index, job) in self.jobs.iter_mut().enumerate() {
            if !matches!(job.info.state, JobState::Running(_)) {
                continue;
            }
            job.elapsed += seconds;
            let halfway = job.fails.is_some() && job.elapsed >= job.duration / 2.0;
            if halfway || job.elapsed >= job.duration {
                finished.push(index);
            } else {
                job.info.state = JobState::Running(job.progress());
                events.push(Event::JobChanged(Box::new(job.info.clone())));
            }
        }
        for index in finished {
            let effect = std::mem::replace(&mut self.jobs[index].effect, Effect::Nothing);
            let collection = self.jobs[index].info.collection;
            let result = match self.jobs[index].fails.take() {
                Some((kind, detail)) => Err(Error::new(kind, detail)),
                None => {
                    // Marked finished first, so that the effect sees the item as idle.
                    self.jobs[index].info.state = JobState::Completed(JobOutcome::Done);
                    self.apply(effect, events)
                }
            };
            let state = match result {
                Ok(outcome) => JobState::Completed(outcome),
                Err(error) => JobState::Failed(udm_api::explain::failure(&error)),
            };
            let at = NOW + self.clock;
            self.jobs[index].finish(state, at, events);
            if let Some(id) = collection {
                events.push(Event::ItemChanged(id));
            }
        }
    }

    /// Installs what `preview` says, and remembers it for *Activity*.
    pub fn start_install(
        &mut self,
        preview: &UpdatePreview,
        keep_previous: bool,
        events: &mut Vec<Event>,
    ) -> Result<JobId> {
        let item = self.target(&preview.source);
        if let Some(id) = item {
            self.idle_item(id)?;
        }
        let kind = match preview.source {
            UpdateSource::Patch { .. } => JobKind::InstallPatch,
            UpdateSource::Profile { .. } => JobKind::SwitchProfile,
            _ if preview.download_bytes > 0 => JobKind::Download,
            _ => JobKind::SwitchVersion,
        };
        let bytes = preview.download_bytes.max(preview.modified.bytes);
        let effect = Effect::Install { preview: preview.id, keep_previous };
        let update = JobUpdate {
            source: preview.source.clone(),
            to: preview.to.clone(),
            download_bytes: preview.download_bytes,
            reused_bytes: preview.reused_bytes,
            full_size: preview.full_size,
        };
        let id = self.start(kind, item, preview.item_name.clone(), 8.0, bytes, effect, events);
        let job = &mut self.jobs[0];
        job.info.update = Some(Box::new(update));
        job.again = Some(Again::Install { keep_previous });
        events.push(Event::JobChanged(Box::new(job.info.clone())));
        Ok(id)
    }

    /// Does a failed or cancelled job again, as a new job in its place.
    pub fn retry(&mut self, id: JobId, events: &mut Vec<Event>) -> Result<JobId> {
        let at = self.jobs.iter().position(|job| job.info.id == id).ok_or_else(not_found)?;
        let old = &self.jobs[at];
        let again = old.again.clone().filter(|_| old.info.can_retry);
        let again = again.ok_or_else(|| Error::new(ErrorKind::Unsupported, "this task cannot be started again"))?;
        let (kind, collection, subject) = (old.info.kind, old.info.collection, old.info.subject.clone());
        let (seconds, bytes, before) = (old.duration, old.total_bytes, old.info.update.clone());
        let new = match again {
            Again::Same(effect) => {
                if let Some(item) = collection
                    && !matches!(kind, JobKind::Upload | JobKind::Preview | JobKind::Export)
                {
                    self.idle_item(item)?;
                }
                self.start(kind, collection, subject, seconds, bytes, *effect, events)
            }
            Again::Install { keep_previous } => {
                let before = before.ok_or_else(not_found)?;
                let preview = self.preview(before.source.clone())?;
                let same = preview.to.build == before.to.build && preview.download_bytes == before.download_bytes;
                if same {
                    self.previews.insert(preview.id.0, preview.clone());
                    self.start_install(&preview, keep_previous, events)?
                } else {
                    let new = self.start(kind, collection, subject, seconds, bytes, Effect::Nothing, events);
                    let error = Error::new(ErrorKind::SourceChanged, "the update is not the same any more");
                    let failed = JobState::Failed(udm_api::explain::failure(&error));
                    let at = NOW + self.clock;
                    self.jobs[0].finish(failed, at, events);
                    new
                }
            }
        };
        self.jobs.retain(|job| job.info.id != id);
        events.push(Event::JobsRemoved(vec![id]));
        Ok(new)
    }

    /// Removes finished jobs: one, or all of them.
    pub fn forget(&mut self, only: Option<JobId>, events: &mut Vec<Event>) -> Result<()> {
        if let Some(id) = only {
            let job = self.jobs.iter().find(|job| job.info.id == id).ok_or_else(not_found)?;
            if job.info.state.is_active() {
                return Err(Error::new(ErrorKind::Busy, "a running task cannot be removed"));
            }
        }
        let mut removed = Vec::new();
        self.jobs.retain(|job| {
            let goes = !job.info.state.is_active() && only.is_none_or(|id| id == job.info.id);
            if goes {
                removed.push(job.info.id);
            }
            !goes
        });
        if !removed.is_empty() {
            events.push(Event::JobsRemoved(removed));
        }
        Ok(())
    }
}
