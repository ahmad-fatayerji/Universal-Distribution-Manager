//! The data shared by every page, loaded on the background executor and kept
//! current from the backend's events. Views subscribe to [`StoreEvent`] and
//! redraw only for what they show.

mod calls;
mod loaded;
mod pace;
mod people;
#[cfg(test)]
mod tests;
mod watch;

use crate::shell::session::Session;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt as _;
use gpui_kit::{AppContext as _, Context, EventEmitter, Task};
use udm_api::{
    Backend, CollectionId, Event, Failure, IncomingOffer, IncomingState, InterruptedUpdate, JobId, JobInfo, JobState,
    LibraryItem, OfferId, Settings, SharedItem, VersionLabel,
};

pub use calls::{perform, perform_then, run, run_in};
pub use loaded::Loaded;
use pace::Pace;
pub use people::{People, UsedInvitation};
pub use watch::JobWatch;

/// How many opened folders are remembered.
pub const RECENT_LIMIT: usize = 200;
/// How many offers are remembered as seen. Those that ended go after two weeks.
pub const SEEN_LIMIT: usize = 200;
/// How many offers that have just come are told one by one.
const ARRIVED_LIMIT: usize = 8;

/// Data that arrives later.
#[derive(Debug, Clone, Default)]
pub enum Loadable<T> {
    #[default]
    Loading,
    Ready(T),
    Failed(Failure),
}

impl<T> Loadable<T> {
    pub fn from_result(result: Result<T, Failure>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(failure) => Self::Failed(failure),
        }
    }

    pub fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }

    pub fn failure(&self) -> Option<&Failure> {
        match self {
            Self::Failed(failure) => Some(failure),
            _ => None,
        }
    }

    /// Before trying again: shows the loading state instead of the old failure,
    /// but keeps data that is already there.
    fn retry(&mut self) {
        if matches!(self, Self::Failed(_)) {
            *self = Self::Loading;
        }
    }
}

#[derive(Debug, Clone)]
pub enum StoreEvent {
    /// The library list, shared items or interrupted updates were reloaded.
    Library,
    /// One item changed; reload its details if you show them.
    Item(CollectionId),
    /// A job appeared, changed state or was removed.
    Jobs,
    /// One job made progress. Redraw only that job.
    Job(JobId),
    JobFinished(Box<JobInfo>),
    Sharing,
    /// [`AppStore::people`] was read again, because of a friend, a group, an offer or
    /// what a friend has. While somebody gets a version this comes twice a second.
    People,
    /// Somebody offered a version to this PC. [`AppStore::people`] holds it already.
    OfferReceived(Box<IncomingOffer>),
    /// Somebody has used an invitation that was made here.
    InvitationUsed(UsedInvitation),
    Storage,
    Settings,
    /// The last change could not be saved; the saved settings are being loaded again.
    SettingsNotSaved(Failure),
    AppUpdate,
    VersionOffered {
        collection: CollectionId,
        name: String,
        version: VersionLabel,
        from: String,
    },
}

#[derive(Debug, Clone, Copy)]
enum Part {
    Library,
    Shared,
    Interrupted,
    Jobs,
    Settings,
    People,
}

enum Fetched {
    Library(Loadable<Arc<Vec<LibraryItem>>>),
    Shared(Loadable<Arc<Vec<SharedItem>>>),
    Interrupted(Loadable<Arc<Vec<InterruptedUpdate>>>),
    Jobs(Loadable<Vec<JobInfo>>),
    Settings(Loadable<Settings>),
    People(Loadable<Arc<People>>),
}

fn fetch(part: Part, backend: &dyn Backend) -> Fetched {
    fn load<T>(result: udm_api::Result<T>) -> Loadable<T> {
        Loadable::from_result(result.map_err(|error| udm_api::explain::failure(&error)))
    }
    match part {
        Part::Library => Fetched::Library(load(backend.library().map(Arc::new))),
        Part::Shared => Fetched::Shared(load(backend.shared_items().map(Arc::new))),
        Part::Interrupted => Fetched::Interrupted(load(backend.interrupted_updates().map(Arc::new))),
        Part::Jobs => Fetched::Jobs(load(backend.jobs())),
        Part::Settings => Fetched::Settings(load(backend.settings())),
        Part::People => Fetched::People(load(People::read(backend).map(Arc::new))),
    }
}

/// The usual case for what is asked again after every change of a folder: no page
/// has to draw anything for it.
fn still_nothing<T>(before: &Loadable<Arc<Vec<T>>>, now: &Loadable<Arc<Vec<T>>>) -> bool {
    let is_empty = |list: &Loadable<Arc<Vec<T>>>| list.ready().is_some_and(|list| list.is_empty());
    is_empty(before) && is_empty(now)
}

pub struct AppStore {
    backend: Arc<dyn Backend>,
    library: Loadable<Arc<Vec<LibraryItem>>>,
    shared: Loadable<Arc<Vec<SharedItem>>>,
    interrupted: Loadable<Arc<Vec<InterruptedUpdate>>>,
    jobs: Loadable<Vec<JobInfo>>,
    /// Job news that arrived while the list was being loaded. The loaded list may
    /// be older than these, so they are applied on top of it.
    jobs_during_load: Vec<JobInfo>,
    settings: Loadable<Settings>,
    people: Loadable<Arc<People>>,
    saving_settings: bool,
    /// Folders that were opened, the latest first. Home lists them in this order.
    recent: Vec<CollectionId>,
    /// Offers whose end was seen on the page of their folder, so that Home does not
    /// tell it any more. The latest are last.
    seen: Vec<OfferId>,
    /// Quiet lines that were closed, each with what differed then; see
    /// [`AppStore::dismiss_line`].
    dismissed: Vec<(CollectionId, u64)>,
    /// Changes of add-ons under way that cannot put every file back, and then
    /// the folders where they have done so.
    losing: Vec<(JobId, CollectionId, u64)>,
    not_put_back: Vec<(CollectionId, u64)>,
    /// Offers that have just come and are not in [`AppStore::people`] yet.
    arrived: Vec<OfferId>,
    /// Changed again while the previous change was being saved.
    unsaved_settings: bool,
    /// Jobs whose result an open dialog shows itself; see [`JobWatch`].
    watched: Rc<RefCell<Vec<JobId>>>,
    /// For each part.
    pace: [Pace; 6],
    _events: Task<()>,
}

impl EventEmitter<StoreEvent> for AppStore {}

impl AppStore {
    /// `settings` when they are known already; otherwise they are loaded too.
    pub fn new(backend: Arc<dyn Backend>, settings: Option<Settings>, cx: &mut Context<Self>) -> Self {
        // Subscribe before the first load so that nothing falls in between.
        // Whatever is waiting is handled in one go, so a burst redraws once.
        let mut events = backend.subscribe().ready_chunks(64);
        let _events = cx.spawn(async move |store, cx| {
            while let Some(burst) = events.next().await {
                let handled = store.update(cx, |store, cx| {
                    for event in burst {
                        store.on_event(event, cx);
                    }
                });
                if handled.is_err() {
                    break;
                }
            }
        });
        let mut store = Self {
            backend,
            library: Loadable::Loading,
            shared: Loadable::Loading,
            interrupted: Loadable::Loading,
            jobs: Loadable::Loading,
            jobs_during_load: Vec::new(),
            settings: settings.map_or(Loadable::Loading, Loadable::Ready),
            people: Loadable::Loading,
            saving_settings: false,
            recent: Vec::new(),
            seen: Vec::new(),
            dismissed: Vec::new(),
            losing: Vec::new(),
            not_put_back: Vec::new(),
            arrived: Vec::new(),
            unsaved_settings: false,
            watched: Rc::default(),
            pace: Default::default(),
            _events,
        };
        store.reload(cx);
        store
    }

    /// Loads everything again, e.g. from a "Try again" button.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.library.retry();
        self.shared.retry();
        self.interrupted.retry();
        self.jobs.retry();
        self.settings.retry();
        self.people.retry();
        cx.emit(StoreEvent::Library);
        cx.emit(StoreEvent::Jobs);
        for part in [Part::Library, Part::Shared, Part::Interrupted, Part::Jobs, Part::Settings, Part::People] {
            self.refresh(part, cx);
        }
    }

    pub fn recent(&self) -> &[CollectionId] {
        &self.recent
    }

    pub fn seen(&self) -> &[OfferId] {
        &self.seen
    }

    /// The page of a folder is or was in view: how its offers ended is known now.
    pub fn mark_seen(&mut self, id: CollectionId, cx: &mut Context<Self>) {
        let people = self.people();
        let ended = people.offers.iter().filter(|offer| offer.item == id && offer.is_answered());
        let before = self.seen.len();
        for offer in ended {
            if !self.seen.contains(&offer.id) {
                self.seen.push(offer.id);
            }
        }
        if self.seen.len() != before {
            self.seen.drain(..self.seen.len().saturating_sub(SEEN_LIMIT));
            cx.emit(StoreEvent::Library);
        }
    }

    pub fn dismissed(&self) -> &[(CollectionId, u64)] {
        &self.dismissed
    }

    /// Closes the line about `what` differs in a folder, until something else does.
    pub fn dismiss_line(&mut self, id: CollectionId, what: u64, cx: &mut Context<Self>) {
        self.dismissed.retain(|(known, _)| *known != id);
        self.dismissed.push((id, what));
        self.dismissed.drain(..self.dismissed.len().saturating_sub(RECENT_LIMIT));
        cx.emit(StoreEvent::Library);
    }

    /// How many files the last change of add-ons could not put back.
    pub fn not_put_back(&self, id: CollectionId) -> Option<u64> {
        self.not_put_back.iter().find(|(known, _)| *known == id).map(|(_, count)| *count)
    }

    /// `job` changes the add-ons of `id` and cannot put `count` files back.
    pub fn expect_not_put_back(&mut self, job: JobId, id: CollectionId, count: u64) {
        self.forget_not_put_back(id);
        if count > 0 {
            self.losing.push((job, id, count));
        }
    }

    pub fn forget_not_put_back(&mut self, id: CollectionId) {
        self.not_put_back.retain(|(known, _)| *known != id);
        self.losing.retain(|(_, known, _)| *known != id);
    }

    pub fn mark_opened(&mut self, id: CollectionId, cx: &mut Context<Self>) {
        self.mark_seen(id, cx);
        if self.recent.first() == Some(&id) {
            return;
        }
        self.recent.retain(|known| *known != id);
        self.recent.insert(0, id);
        self.recent.truncate(RECENT_LIMIT);
        cx.emit(StoreEvent::Library);
    }

    /// The order from the last time; what was opened since stays in front.
    pub fn restore(&mut self, session: Session, cx: &mut Context<Self>) {
        let Session { recent: saved, seen, dismissed } = session;
        self.seen.splice(0..0, seen);
        let now = std::mem::take(&mut self.dismissed);
        let before = dismissed.into_iter().filter(|(id, _)| !now.iter().any(|(known, _)| known == id));
        self.dismissed = before.chain(now.iter().copied()).collect();
        for id in saved {
            if !self.recent.contains(&id) {
                self.recent.push(id);
            }
        }
        self.recent.truncate(RECENT_LIMIT);
        cx.emit(StoreEvent::Library);
    }

    pub fn library(&self) -> &Loadable<Arc<Vec<LibraryItem>>> {
        &self.library
    }

    pub fn item(&self, id: CollectionId) -> Option<&LibraryItem> {
        self.library.ready()?.iter().find(|item| item.id == id)
    }

    /// Folders that others offer and that have no place on this PC yet.
    pub fn shared_items(&self) -> Arc<Vec<SharedItem>> {
        self.shared.ready().cloned().unwrap_or_default()
    }

    pub fn interrupted(&self) -> Arc<Vec<InterruptedUpdate>> {
        self.interrupted.ready().cloned().unwrap_or_default()
    }

    /// Whether an empty [`Self::interrupted`] only means that nobody knows yet.
    pub fn interrupted_is_loading(&self) -> bool {
        matches!(self.interrupted, Loadable::Loading)
    }

    /// Active jobs first, then finished ones, newest first.
    pub fn jobs(&self) -> &Loadable<Vec<JobInfo>> {
        &self.jobs
    }

    pub fn job(&self, id: JobId) -> Option<&JobInfo> {
        self.jobs.ready()?.iter().find(|job| job.id == id)
    }

    /// Whether a dialog shows this job's result, so that nobody else needs to.
    pub fn is_watched(&self, id: JobId) -> bool {
        self.watched.borrow().contains(&id)
    }

    pub fn settings(&self) -> &Loadable<Settings> {
        &self.settings
    }

    /// Friends, groups and offers, for every page that names a person. Empty until
    /// they are read, and if they cannot be.
    pub fn people(&self) -> Arc<People> {
        self.people.ready().cloned().unwrap_or_default()
    }

    /// The same for a page that says so while they are being read, and why it
    /// could not be done.
    pub fn people_state(&self) -> &Loadable<Arc<People>> {
        &self.people
    }

    /// Sharing is on and there is somebody. Only then does a page say anything about
    /// friends; see "Who sees what" in `docs/design/MASTER.md`.
    pub fn is_social(&self) -> bool {
        let shares = self.settings.ready().is_some_and(|settings| settings.sharing_enabled);
        shares && self.people.ready().is_some_and(|people| people.is_anybody())
    }

    /// Changes settings at once on screen and saves them in the background.
    /// Changes are saved in the order they were made. If saving fails, the shell
    /// says so and the saved settings come back.
    pub fn change_settings(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let Loadable::Ready(settings) = &mut self.settings else { return };
        change(settings);
        cx.emit(StoreEvent::Settings);
        cx.notify();
        self.save_settings(cx);
    }

    fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = self.settings.ready().cloned() else { return };
        // One save at a time: the background executor does not keep an order.
        if self.saving_settings {
            self.unsaved_settings = true;
            return;
        }
        self.saving_settings = true;
        let backend = self.backend.clone();
        cx.spawn(async move |store, cx| {
            let saved = cx
                .background_spawn(
                    async move { calls::call(backend.as_ref(), |backend| backend.save_settings(settings)) },
                )
                .await;
            let _ = store.update(cx, |store, cx| {
                store.saving_settings = false;
                if std::mem::take(&mut store.unsaved_settings) {
                    return store.save_settings(cx);
                }
                if let Err(failure) = saved {
                    cx.emit(StoreEvent::SettingsNotSaved(failure));
                }
                store.refresh(Part::Settings, cx);
            });
        })
        .detach();
    }

    fn refresh(&mut self, part: Part, cx: &mut Context<Self>) {
        let index = part as usize;
        if !self.pace[index].start() {
            return;
        }
        if let Part::Jobs = part {
            // From before this load, which knows of them.
            self.jobs_during_load.clear();
        }
        let backend = self.backend.clone();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |store, cx| {
            let clock = executor.clone();
            let load = async move { pace::timed(&clock, || fetch(part, backend.as_ref())) };
            let (fetched, took) = cx.background_spawn(load).await;
            let _ = store.update(cx, |store, cx| store.apply(fetched, cx));
            pace::rest(&executor, took).await;
            let _ = store.update(cx, |store, cx| {
                if store.pace[index].end() {
                    store.refresh(part, cx);
                }
            });
        })
        .detach();
    }

    fn apply(&mut self, fetched: Fetched, cx: &mut Context<Self>) {
        let event = match fetched {
            Fetched::Library(value) => {
                self.library = value;
                StoreEvent::Library
            }
            Fetched::Shared(value) => {
                if still_nothing(&std::mem::replace(&mut self.shared, value), &self.shared) {
                    return;
                }
                StoreEvent::Library
            }
            Fetched::Interrupted(value) => {
                if still_nothing(&std::mem::replace(&mut self.interrupted, value), &self.interrupted) {
                    return;
                }
                StoreEvent::Library
            }
            Fetched::Jobs(mut value) => {
                let news = std::mem::take(&mut self.jobs_during_load);
                if let Loadable::Ready(jobs) = &mut value {
                    for job in news {
                        put_job(jobs, job);
                    }
                    sort_jobs(jobs);
                }
                self.jobs = value;
                StoreEvent::Jobs
            }
            Fetched::People(value) => {
                let before = std::mem::replace(&mut self.people, value);
                let nobody = |people: &Loadable<Arc<People>>| people.ready().is_some_and(|people| people.is_empty());
                if nobody(&before) && nobody(&self.people) {
                    return;
                }
                self.tell_arrived(cx);
                if let (Some(before), Some(now)) = (before.ready(), self.people.ready()) {
                    now.used_since(before).into_iter().for_each(|used| cx.emit(StoreEvent::InvitationUsed(used)));
                }
                StoreEvent::People
            }
            // What is on screen is newer; saving ends with another load.
            Fetched::Settings(_) if self.saving_settings => return,
            Fetched::Settings(value) => {
                self.settings = value;
                StoreEvent::Settings
            }
        };
        cx.emit(event);
        cx.notify();
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::LibraryChanged => {
                for part in [Part::Library, Part::Shared, Part::Interrupted] {
                    self.refresh(part, cx);
                }
            }
            Event::ItemChanged(id) => {
                self.refresh(Part::Library, cx);
                self.refresh(Part::Interrupted, cx);
                cx.emit(StoreEvent::Item(id));
            }
            Event::JobChanged(job) => self.on_job(*job, cx),
            Event::JobsRemoved(ids) => self.on_jobs_removed(&ids, cx),
            Event::SharingChanged => {
                self.refresh(Part::Shared, cx);
                self.refresh(Part::People, cx);
                cx.emit(StoreEvent::Sharing);
            }
            Event::OffersChanged => self.refresh(Part::People, cx),
            Event::OfferReceived { offer, .. } => {
                // Its version is told when it has been read. Of many at once, the latest.
                if self.arrived.len() == ARRIVED_LIMIT {
                    self.arrived.remove(0);
                }
                self.arrived.push(offer);
                self.refresh(Part::People, cx);
            }
            Event::VersionOffered { collection, name, version, from } => {
                cx.emit(StoreEvent::VersionOffered { collection, name, version, from })
            }
            Event::StorageChanged => cx.emit(StoreEvent::Storage),
            Event::SettingsChanged => self.refresh(Part::Settings, cx),
            Event::AppUpdateChanged => cx.emit(StoreEvent::AppUpdate),
        }
    }

    /// Tells of the offers that can be shown now. One that is not among them is still
    /// on its way, or was taken back.
    fn tell_arrived(&mut self, cx: &mut Context<Self>) {
        let people = self.people();
        self.arrived.retain(|id| match people.incoming.iter().find(|offer| offer.id == *id) {
            Some(offer) => {
                if offer.state == IncomingState::Open {
                    cx.emit(StoreEvent::OfferReceived(Box::new(offer.clone())));
                }
                false
            }
            None => true,
        });
    }

    fn on_jobs_removed(&mut self, ids: &[JobId], cx: &mut Context<Self>) {
        self.jobs_during_load.retain(|job| !ids.contains(&job.id));
        // A list that is on its way may still hold them.
        if self.pace[Part::Jobs as usize].is_busy() {
            self.refresh(Part::Jobs, cx);
        }
        let Loadable::Ready(jobs) = &mut self.jobs else { return };
        jobs.retain(|job| !ids.contains(&job.id));
        cx.emit(StoreEvent::Jobs);
        cx.notify();
    }

    fn on_job(&mut self, mut job: JobInfo, cx: &mut Context<Self>) {
        if self.pace[Part::Jobs as usize].is_busy() {
            self.jobs_during_load.push(job.clone());
        }
        let Loadable::Ready(jobs) = &mut self.jobs else { return };
        let id = job.id;
        let previous = jobs.iter().position(|known| known.id == id);
        // Trying again makes a new job, so a finished one that seems to run is
        // news that comes late.
        if previous.is_some_and(|at| !jobs[at].state.is_active()) && job.state.is_active() {
            return;
        }
        if let Some(at) = previous
            && std::mem::discriminant(&jobs[at].state) == std::mem::discriminant(&job.state)
        {
            keep_progress(&jobs[at].state, &mut job.state);
            jobs[at] = job;
            cx.emit(StoreEvent::Job(id));
            return;
        }
        let finished = (!job.state.is_active() && !matches!(job.state, JobState::Cancelled)).then(|| job.clone());
        put_job(jobs, job);
        sort_jobs(jobs);
        cx.emit(StoreEvent::Job(id));
        cx.emit(StoreEvent::Jobs);
        if let Some(job) = finished {
            if let Some(at) = self.losing.iter().position(|(known, ..)| *known == id) {
                let (_, item, count) = self.losing.remove(at);
                if matches!(job.state, JobState::Completed(_)) {
                    self.not_put_back.push((item, count));
                }
            }
            cx.emit(StoreEvent::JobFinished(Box::new(job)));
        }
        cx.notify();
    }
}

fn put_job(jobs: &mut Vec<JobInfo>, job: JobInfo) {
    match jobs.iter().position(|known| known.id == job.id) {
        Some(at) => jobs[at] = job,
        None => jobs.push(job),
    }
}

/// Active jobs first, then finished ones, newest first.
fn sort_jobs(jobs: &mut [JobInfo]) {
    jobs.sort_by_key(|job| (!job.state.is_active(), std::cmp::Reverse(job.started)));
}

/// Worker threads may report out of order. The whole job, and the amounts within
/// one phase, never go backwards on screen.
fn keep_progress(shown: &JobState, new: &mut JobState) {
    let (JobState::Running(shown), JobState::Running(new)) = (shown, new) else { return };
    if let (Some(before), Some(now)) = (shown.overall, &mut new.overall) {
        *now = now.max(before);
    }
    if shown.progress.phase == new.progress.phase && shown.progress.total_bytes == new.progress.total_bytes {
        new.progress.done_bytes = new.progress.done_bytes.max(shown.progress.done_bytes);
        new.progress.done_items = new.progress.done_items.max(shown.progress.done_items);
    }
}
