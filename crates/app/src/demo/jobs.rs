//! Sample background work: progress that really advances and ends in a proper
//! outcome, with the change to the sample world that goes with it.

use std::path::PathBuf;

use udm_api::*;

use super::seed::{self, GB, NOW, Trouble, id, path};
use super::state::State;
use super::state::is_removable;

/// What finishing a job does.
pub enum Effect {
    Preview(Box<UpdateSource>),
    Install { preview: PreviewId, keep_previous: bool },
    Scan(CollectionId),
    Check(CollectionId),
    Relocate(CollectionId, PathBuf),
    Recover(TransactionId),
    Patch(CreatePatch),
    Import(ImportPackage),
    Export(PathBuf),
    Share(CollectionId, Vec<Audience>),
    CleanUp(Option<CollectionId>),
    Invitation(InvitationInfo),
    AppCheck,
    AppInstall,
    Summary(InstallSummary),
    Nothing,
}

pub struct Job {
    pub info: JobInfo,
    pub effect: Effect,
    pub total_bytes: u64,
    /// Seconds of work, and seconds done.
    pub duration: f32,
    pub elapsed: f32,
}

fn phase(kind: JobKind, fraction: f32) -> Phase {
    match kind {
        JobKind::Scan | JobKind::Check => Phase::Scanning,
        JobKind::Preview => Phase::Planning,
        JobKind::CreatePatch => Phase::Compressing,
        JobKind::CleanUp => Phase::CleaningUp,
        JobKind::Download | JobKind::Upload | JobKind::AppUpdate if fraction < 0.8 => Phase::Downloading,
        _ if fraction < 0.5 => Phase::Rebuilding,
        _ if fraction < 0.8 => Phase::Verifying,
        _ => Phase::Installing,
    }
}

impl Job {
    pub fn cancel(&mut self, events: &mut Vec<Event>) {
        if self.info.state.is_active() {
            self.info.state = JobState::Cancelled;
            self.info.finished = Some(NOW);
            events.push(Event::JobChanged(Box::new(self.info.clone())));
            events.extend(self.info.collection.map(Event::ItemChanged));
        }
    }

    pub fn progress(&self) -> LiveProgress {
        let fraction = (self.elapsed / self.duration).clamp(0.0, 1.0);
        let mut progress = Progress::new(phase(self.info.kind, fraction));
        progress.total_bytes = Some(self.total_bytes);
        progress.done_bytes = (self.total_bytes as f64 * f64::from(fraction)) as u64;
        let speed = (self.total_bytes as f32 / self.duration) as u64;
        LiveProgress {
            progress,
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
                can_pause: matches!(kind, JobKind::Download | JobKind::Upload | JobKind::Scan | JobKind::Check),
                can_cancel: kind != JobKind::AppUpdate,
            },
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
        let mut finished = Vec::new();
        for (index, job) in self.jobs.iter_mut().enumerate() {
            if !matches!(job.info.state, JobState::Running(_)) {
                continue;
            }
            job.elapsed += seconds;
            if job.elapsed >= job.duration {
                finished.push(index);
            } else {
                job.info.state = JobState::Running(job.progress());
                events.push(Event::JobChanged(Box::new(job.info.clone())));
            }
        }
        for index in finished {
            let effect = std::mem::replace(&mut self.jobs[index].effect, Effect::Nothing);
            let collection = self.jobs[index].info.collection;
            // Marked finished first, so that the effect sees the item as idle.
            self.jobs[index].info.state = JobState::Completed(JobOutcome::Done);
            self.jobs[index].info.finished = Some(NOW + self.clock);
            let state = match self.apply(effect, events) {
                Ok(outcome) => JobState::Completed(outcome),
                Err(error) => JobState::Failed(udm_api::explain::failure(&error)),
            };
            self.jobs[index].info.state = state;
            events.push(Event::JobChanged(Box::new(self.jobs[index].info.clone())));
            if let Some(id) = collection {
                events.push(Event::ItemChanged(id));
            }
        }
    }

    fn apply(&mut self, effect: Effect, events: &mut Vec<Event>) -> Result<JobOutcome> {
        Ok(match effect {
            Effect::Preview(source) => {
                let preview = self.preview(*source)?;
                self.previews.insert(preview.id.0, preview.clone());
                JobOutcome::Preview(Box::new(preview))
            }
            Effect::Install { preview, keep_previous } => {
                JobOutcome::Installed(self.install(preview, keep_previous, events)?)
            }
            Effect::Scan(id) => {
                let item = self.item_mut(id)?;
                let changed = item.trouble == Trouble::Changed || item.trouble == Trouble::Preparing;
                if changed {
                    for version in &mut item.versions {
                        version.is_current = false;
                        version.availability = Availability::Offline;
                    }
                    let index = item.versions.len() as u8;
                    let mut recorded = seed::version(100, index, None, item.info.size);
                    recorded.is_current = true;
                    recorded.relationship = Relationship::Same;
                    recorded.availability = Availability::Installed;
                    recorded.dates.first_seen = NOW;
                    recorded.dates.scanned = Some(NOW);
                    item.info.version = Some(recorded.label());
                    item.versions.insert(0, recorded);
                }
                item.trouble = Trouble::None;
                item.last_checked = Some(NOW);
                let build = item.current().map_or(seed::build(0, 0), |v| v.build);
                JobOutcome::Scanned { changed, build }
            }
            Effect::Check(id) => {
                let item = self.item_mut(id)?;
                item.last_checked = Some(NOW);
                let modified = match item.trouble {
                    Trouble::Changed => vec![path("data/settings.ini"), path("data/levels/harbour.map")],
                    _ => Vec::new(),
                };
                JobOutcome::Checked(CheckReport {
                    checked_files: item.info.file_count,
                    checked_bytes: item.info.size,
                    modified,
                    missing: Vec::new(),
                    extra: Vec::new(),
                })
            }
            Effect::Relocate(id, new_path) => {
                let item = self.item_mut(id)?;
                item.info.path = new_path;
                item.trouble = Trouble::None;
                JobOutcome::Done
            }
            Effect::Recover(transaction) => {
                let at = self
                    .interrupted
                    .iter()
                    .position(|u| u.id == transaction)
                    .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such interrupted update"))?;
                if let Some(id) = self.interrupted.remove(at).item {
                    self.item_mut(id)?.trouble = Trouble::None;
                }
                events.push(Event::LibraryChanged);
                JobOutcome::Done
            }
            Effect::Patch(request) => JobOutcome::PatchCreated(PatchSummary {
                path: request.output,
                patch_bytes: GB * 14 / 10,
                full_size: 48 * GB,
                changed_files: 37,
            }),
            Effect::Import(request) => {
                let item = self.item_mut(request.item)?;
                let package = PackageInfo {
                    id: PackageId::new(),
                    name: request.name,
                    version: None,
                    notes: String::new(),
                    added: 3,
                    replaced: 8,
                    removed: 0,
                    stored_bytes: seed::MB * 64,
                    fit: PackageFit::Fits,
                    used_by: Vec::new(),
                };
                let id = package.id;
                item.packages.push(package);
                item.refresh_addons();
                events.push(Event::StorageChanged);
                JobOutcome::PackageImported(id)
            }
            Effect::Export(output) => JobOutcome::Exported(output),
            Effect::Share(id, audiences) => {
                let item = self.item_mut(id)?;
                for audience in audiences {
                    if !item.audiences.contains(&audience) {
                        item.audiences.push(audience);
                    }
                }
                events.push(Event::SharingChanged);
                events.push(Event::LibraryChanged);
                JobOutcome::Done
            }
            Effect::CleanUp(only) => {
                let freed_bytes = self.cleanup(only).freed_bytes;
                for item in self.items.iter_mut().filter(|item| only.is_none_or(|id| id == item.info.id)) {
                    for version in item.versions.iter_mut().filter(|v| is_removable(v)) {
                        version.kept_bytes = 0;
                        // Whoever offers it still does; otherwise it is only a memory.
                        let offered = version.peers.iter().any(|peer| peer.presence != Presence::Offline);
                        version.availability =
                            if offered { Availability::NeedsDownload } else { Availability::Unavailable };
                    }
                    item.info.history_bytes = item.versions.iter().map(|v| v.kept_bytes).sum();
                }
                if only.is_none() {
                    self.temporary_bytes = 0;
                }
                events.push(Event::StorageChanged);
                events.push(Event::LibraryChanged);
                JobOutcome::CleanedUp { freed_bytes }
            }
            Effect::Invitation(invitation) => {
                self.accept(invitation)?;
                events.push(Event::SharingChanged);
                JobOutcome::Done
            }
            Effect::AppCheck => {
                self.app_update.last_checked = Some(NOW);
                self.app_update.state = AppUpdateState::Available {
                    version: "0.2.0".into(),
                    notes: "Faster comparing of large folders.".into(),
                    bytes: 18 * seed::MB,
                };
                events.push(Event::AppUpdateChanged);
                JobOutcome::Done
            }
            Effect::AppInstall => {
                self.app_update.state = AppUpdateState::ReadyToInstall {
                    version: "0.2.0".into(),
                    notes: "Faster comparing of large folders.".into(),
                };
                events.push(Event::AppUpdateChanged);
                JobOutcome::Done
            }
            Effect::Summary(summary) => JobOutcome::Installed(summary),
            Effect::Nothing => JobOutcome::Done,
        })
    }
}
