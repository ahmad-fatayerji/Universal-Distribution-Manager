//! What a change would do, then doing it. Getting a version, going back,
//! switching add-ons, restoring and applying a patch are the same thing with a
//! different [`UpdateSource`]: a dialog shows it, and so does the *Apply a patch*
//! page.

mod dialog;
pub mod model;
mod view;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{
    CollectionId, Conflict, ConflictChoice, Error, ErrorKind, Failure, InstallRequest, JobId, JobOutcome, JobState,
    UpdatePreview, UpdateSource,
};

use self::model::{Choices, Issue, Switch, action_label, blocker, can_choose_history, loses_edits, nothing_to_do};
use super::file_list::FileList;
use super::parts::show_folder;
use super::request::JobRequest;
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::close_button;
use crate::nav::{self, ItemTab, Place};
use crate::store::{JobWatch, StoreEvent, run_in};
use crate::theme::tokens;
use crate::ui::{ButtonExt as _, ErrorNotice};

pub use dialog::ChangeDialog;

/// Where the change is shown, which decides how it is left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    Dialog,
    Page,
}

enum Stage {
    /// How far the comparison is, once that is known.
    Comparing(Option<f32>),
    Failed(Failure),
    Ready(Box<UpdatePreview>),
    Running(Box<UpdatePreview>, Entity<JobRun>),
}

/// Who made a patch matters more than what it switches off, and less than what
/// has to be decided or cleared first.
fn leaves_room_for_caution(issue: Option<Issue>) -> bool {
    matches!(issue, None | Some(Issue::DroppedAddons))
}

enum WayOn {
    Folder(CollectionId),
    Back,
}

pub struct Change {
    source: UpdateSource,
    host: Host,
    /// What the folder is called, until the comparison says more.
    name: SharedString,
    stage: Stage,
    /// The two profiles, for a change of profile.
    switch: Option<Switch>,
    /// The user's own choice, which a new comparison leaves alone.
    keep_previous: Option<bool>,
    conflicts: ConflictChoice,
    /// The files that the choice above was made for.
    decided_for: Vec<Conflict>,
    details: bool,
    /// The names of the changed files, for the summaries that are open.
    lists: [Option<Entity<FileList>>; 4],
    conflict_list: Option<Entity<FileList>>,
    /// Said when nothing more urgent is, e.g. who signed a patch.
    caution: Option<(SharedString, SharedString)>,
    /// Why the last attempt to install was refused.
    refused: Option<Failure>,
    /// The comparison or the install asked for. Dropping it cancels it.
    request: Option<JobRequest>,
    installing: bool,
    watch: Option<JobWatch>,
    _task: Option<Task<()>>,
    _run_events: Option<Subscription>,
    _store: Subscription,
    primary: FocusHandle,
    dismiss: FocusHandle,
}

/// The library item that a source is about.
fn item_of(source: &UpdateSource) -> Option<CollectionId> {
    match source {
        UpdateSource::Version { item, .. } | UpdateSource::Profile { item, .. } | UpdateSource::Restore { item } => {
            Some(*item)
        }
        UpdateSource::Patch { .. } => None,
    }
}

impl Change {
    pub fn new(source: UpdateSource, host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let item = item_of(&source).and_then(|id| crate::app::store(cx).read(cx).item(id));
        let name = match (&source, item) {
            (_, Some(item)) => item.name.clone(),
            (UpdateSource::Patch { folder, .. }, _) => {
                folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
            }
            _ => String::new(),
        };
        let store = crate::app::store(cx);
        // A dialog is left for *Free up space* and made again; a page stays.
        let _store = cx.subscribe_in(&store, window, |change, _, event: &StoreEvent, window, cx| {
            if change.host == Host::Page && matches!(event, StoreEvent::Storage) && change.short_of_room() {
                change.compare(window, cx);
            }
        });
        let mut change = Self {
            source,
            host,
            name: if name.is_empty() { "Review changes".into() } else { name.into() },
            stage: Stage::Comparing(None),
            switch: None,
            keep_previous: None,
            conflicts: ConflictChoice::Stop,
            decided_for: Vec::new(),
            details: false,
            lists: Default::default(),
            conflict_list: None,
            caution: None,
            refused: None,
            request: None,
            installing: false,
            watch: None,
            _task: None,
            _run_events: None,
            _store,
            primary: cx.focus_handle(),
            dismiss: cx.focus_handle(),
        };
        change.compare(window, cx);
        change
    }

    pub fn set_caution(&mut self, caution: Option<(SharedString, SharedString)>) {
        self.caution = caution;
    }

    /// The install was started; what it is for can no longer be changed.
    pub fn is_running(&self) -> bool {
        self.installing || matches!(&self.stage, Stage::Running(..))
    }

    /// A comparison is running, or something was decided about it.
    pub fn holds_work(&self) -> bool {
        match &self.stage {
            Stage::Comparing(_) => true,
            Stage::Ready(_) => self.keep_previous.is_some() || self.conflicts != ConflictChoice::Stop,
            Stage::Failed(_) | Stage::Running(..) => false,
        }
    }

    /// The install was run and has ended.
    pub fn is_over(&self, cx: &App) -> bool {
        matches!(&self.stage, Stage::Running(_, run) if !run.read(cx).is_active())
    }

    /// The job that makes the change, once there is one.
    pub fn job(&self, cx: &App) -> Option<JobId> {
        let Stage::Running(_, run) = &self.stage else { return None };
        run.read(cx).job().map(|job| job.id)
    }

    /// The main button, once Enter may safely press it.
    pub fn safe_primary(&self) -> Option<FocusHandle> {
        let preview = self.ready_to_install()?;
        (!loses_edits(preview, self.choices(preview))).then(|| self.primary.clone())
    }

    /// Something more urgent is said in place of the caution.
    pub fn hides_caution(&self) -> bool {
        let Stage::Ready(preview) = &self.stage else { return false };
        !leaves_room_for_caution(model::issue(preview, self.choices(preview)))
    }

    /// What should have the focus on a page: the main button, or the way on once
    /// it has ended.
    pub fn next_focus(&self, cx: &App) -> Option<FocusHandle> {
        match &self.stage {
            Stage::Running(..) => (self.is_over(cx) && self.way_on(cx).is_some()).then(|| self.primary.clone()),
            _ => self.safe_primary(),
        }
    }

    /// How the page goes on after the change: to the folder, or back to what
    /// would change. A failure that offers *Try again* says that already.
    fn way_on(&self, cx: &App) -> Option<WayOn> {
        let Stage::Running(_, run) = &self.stage else { return None };
        let job = run.read(cx).job()?;
        match &job.state {
            JobState::Completed(_) => job.collection.map(WayOn::Folder),
            JobState::Failed(failure) if failure.can_retry => None,
            JobState::Failed(_) | JobState::Cancelled => Some(WayOn::Back),
            _ => None,
        }
    }

    fn short_of_room(&self) -> bool {
        matches!(&self.stage, Stage::Ready(preview)
            if model::issue(preview, self.choices(preview)) == Some(Issue::Space))
    }

    /// Asks for a fresh preview. Nothing on disk changes.
    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stage = Stage::Comparing(None);
        self.refused = None;
        self.installing = false;
        self.watch = None;
        self._run_events = None;
        self.lists = Default::default();
        self.conflict_list = None;
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        let source = self.source.clone();
        self._task = Some(run_in(
            window,
            cx,
            move |backend| {
                let switch = match &source {
                    UpdateSource::Profile { item, profile } => {
                        Some(Switch::between(&backend.profiles(*item)?, *profile))
                    }
                    _ => None,
                };
                let job = backend.preview_update(source)?;
                Ok((ticket.started(backend, job), switch))
            },
            |change, result, window, cx| match result {
                Ok((job, switch)) => {
                    change.switch = switch;
                    change.watch = Some(JobWatch::new(job, window, cx, |change, job, window, cx| {
                        change.on_comparison(&job.state, window, cx)
                    }));
                }
                Err(failure) => change.fail(failure, cx),
            },
        ));
        cx.notify();
    }

    /// [`Self::compare`] from a button in the body, which goes away with it.
    fn compare_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host == Host::Dialog {
            self.dismiss.focus(window, cx);
        }
        self.compare(window, cx);
    }

    fn on_comparison(&mut self, state: &JobState, window: &mut Window, cx: &mut Context<Self>) {
        match state {
            JobState::Completed(JobOutcome::Preview(preview)) => self.show(preview.clone(), window, cx),
            JobState::Running(live) => {
                self.stage = Stage::Comparing(live.progress.fraction());
                cx.notify();
            }
            JobState::Failed(failure) => self.fail(failure.clone(), cx),
            JobState::Cancelled => {
                let error = Error::new(ErrorKind::Cancelled, "the comparison was cancelled");
                self.fail(udm_api::explain::failure(&error), cx);
            }
            _ => {}
        }
    }

    fn fail(&mut self, failure: Failure, cx: &mut Context<Self>) {
        self.request = None;
        self.stage = Stage::Failed(failure);
        cx.notify();
    }

    fn show(&mut self, preview: Box<UpdatePreview>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = self.request.take() {
            request.settle();
        }
        // A choice about files holds only for exactly those files.
        if self.decided_for != preview.conflicts {
            self.conflicts = ConflictChoice::Stop;
            self.decided_for = preview.conflicts.clone();
        }
        self.conflict_list = (!preview.conflicts.is_empty())
            .then(|| cx.new(|cx| FileList::of_conflicts("Your files that are in the way", &preview.conflicts, cx)));
        self.stage = Stage::Ready(preview);
        // Enter does the main thing once there is one and nothing stands in its way.
        // A page decides this itself: it may not be in front.
        if self.host == Host::Dialog
            && let Some(primary) = self.safe_primary()
        {
            primary.focus(window, cx);
        }
        cx.notify();
    }

    fn choices(&self, preview: &UpdatePreview) -> Choices {
        Choices {
            keep_previous: can_choose_history(preview) && self.keep_previous.unwrap_or(preview.keep_previous_default),
            conflicts: self.conflicts,
        }
    }

    fn ready_to_install(&self) -> Option<&UpdatePreview> {
        let Stage::Ready(preview) = &self.stage else { return None };
        let ready = !self.installing && !nothing_to_do(preview) && blocker(preview, self.choices(preview)).is_none();
        ready.then_some(preview.as_ref())
    }

    /// Enter outside a button.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.safe_primary().is_some() {
            self.install(window, cx);
        }
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = self.ready_to_install() else { return };
        let Choices { keep_previous, conflicts } = self.choices(preview);
        let install = InstallRequest { preview: preview.id, keep_previous, conflicts };
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self.installing = true;
        self.refused = None;
        self._task = Some(run_in(
            window,
            cx,
            move |backend| backend.install(install).map(|job| ticket.started(backend, job)),
            |change, result, window, cx| {
                change.installing = false;
                match result {
                    Ok(job) => change.follow(job, window, cx),
                    Err(failure) => {
                        change.request = None;
                        change.refused = Some(failure);
                    }
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn follow(&mut self, job: JobId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = self.request.take() {
            request.settle();
        }
        let Stage::Ready(preview) = std::mem::replace(&mut self.stage, Stage::Comparing(None)) else { return };
        self.watch = None;
        let done = model::done_title(&preview, self.switch.as_ref());
        let expected = Expected { done: Some(done.into()), retry: true, on_page: self.host == Host::Page };
        let run = cx.new(|cx| JobRun::new(job, expected, window, cx));
        self._run_events = Some(cx.subscribe_in(&run, window, |change, _, event: &RunEvent, window, cx| match event {
            RunEvent::State => cx.notify(),
            RunEvent::Retry => change.compare_again(window, cx),
        }));
        self.stage = Stage::Running(preview, run);
        if self.host == Host::Dialog {
            self.dismiss.focus(window, cx);
        }
    }

    /// The title of the dialog around this.
    fn title(&self) -> SharedString {
        match &self.stage {
            Stage::Ready(preview) | Stage::Running(preview, _) => model::title(preview, self.switch.as_ref()).into(),
            _ => self.name.clone(),
        }
    }

    /// Why the last attempt was refused, with another comparison as the way on.
    fn refusal(&self, cx: &mut Context<Self>) -> Option<ErrorNotice> {
        let change = cx.entity();
        self.refused.clone().map(|failure| {
            ErrorNotice::new("preview-refused", failure)
                .on_retry(move |window, cx| change.update(cx, |change, cx| change.compare_again(window, cx)))
        })
    }

    /// The buttons, the main one last. A page has them in place, a dialog at its
    /// end.
    fn buttons(&self, cx: &mut Context<Self>) -> Vec<Button> {
        let in_dialog = self.host == Host::Dialog;
        let leave = |label: &'static str| in_dialog.then(|| close_button(label).track_focus(&self.dismiss));
        match &self.stage {
            Stage::Comparing(_) => leave("Cancel").into_iter().collect(),
            Stage::Failed(_) => leave("Close").into_iter().collect(),
            Stage::Ready(preview) if nothing_to_do(preview) => {
                leave("Close").map(|close| close.primary()).into_iter().collect()
            }
            Stage::Ready(preview) => {
                let blocked = blocker(preview, self.choices(preview)).is_some();
                let install = Button::new("preview-install")
                    .primary()
                    .caption(action_label(preview, self.switch.as_ref()))
                    .track_focus(&self.primary)
                    .loading(self.installing)
                    .main_off(self.installing || blocked, &tokens(cx))
                    .on_click(cx.listener(|change, _, window, cx| change.install(window, cx)));
                leave("Cancel").into_iter().chain([install]).collect()
            }
            Stage::Running(_, run) => {
                let run = run.read(cx);
                if run.is_active() {
                    let mut buttons = run.controls();
                    buttons.extend(leave(run.leave_label()));
                    return buttons;
                }
                if in_dialog {
                    return leave(run.leave_label()).map(|close| close.primary()).into_iter().collect();
                }
                let button =
                    |id: &'static str, label: &'static str| Button::new(id).caption(label).track_focus(&self.primary);
                match self.way_on(cx) {
                    Some(WayOn::Folder(id)) => vec![
                        button("open-folder", "Open folder")
                            .on_click(move |_, window, cx| nav::open_folder(id, window, cx)),
                    ],
                    Some(WayOn::Back) => vec![
                        button("change-back", "Back")
                            .on_click(cx.listener(|change, _, window, cx| change.compare_again(window, cx))),
                    ],
                    None => Vec::new(),
                }
            }
        }
    }

    /// Opens the add-ons of the folder, which a change may have switched off.
    fn show_addons(&self, id: CollectionId, window: &mut Window, cx: &mut App) {
        let place = Place::Folder { id, tab: ItemTab::Profiles };
        if self.host == Host::Dialog {
            show_folder(id, window, cx);
        }
        nav::go(place, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use udm_api::{ConflictChoice, UpdateSource};

    use super::{Change, Host, Stage};
    use crate::testing::App;

    fn open(app: &App, title: &str, cx: &mut TestAppContext) -> Entity<Change> {
        let (item, build) = app.version(title);
        let source = UpdateSource::Version { item, build };
        let change = app.act(cx, |window, cx| cx.new(|cx| Change::new(source, Host::Dialog, window, cx)));
        app.advance(cx, 1.0);
        change
    }

    #[gpui_kit::test]
    async fn a_new_comparison_keeps_what_was_decided(cx: &mut TestAppContext) {
        let app = App::open(cx, 900.0).await;
        let change = open(&app, "December Update", cx);
        let keep = change.update(cx, |change, _| {
            let Stage::Ready(preview) = &change.stage else { panic!("compared") };
            let keep = !preview.keep_previous_default;
            change.keep_previous = Some(keep);
            change.conflicts = ConflictChoice::KeepCopies;
            keep
        });
        app.act(cx, |window, cx| change.update(cx, |change, cx| change.compare_again(window, cx)));
        app.advance(cx, 1.0);
        change.read_with(cx, |change, _| {
            assert!(matches!(change.stage, Stage::Ready(_)));
            assert_eq!(change.keep_previous, Some(keep));
            assert_eq!(change.conflicts, ConflictChoice::KeepCopies);
        });
        // For other files the question has to be asked again.
        change.update(cx, |change, _| change.decided_for.truncate(1));
        app.act(cx, |window, cx| change.update(cx, |change, cx| change.compare_again(window, cx)));
        app.advance(cx, 1.0);
        change.read_with(cx, |change, _| assert_eq!(change.conflicts, ConflictChoice::Stop));
    }

    #[gpui_kit::test]
    async fn file_names_are_listed_only_while_open(cx: &mut TestAppContext) {
        let app = App::open(cx, 900.0).await;
        let change = open(&app, "V1.4.2", cx);
        change.update(cx, |change, cx| change.toggle_list(1, cx));
        assert!(change.read_with(cx, |change, _| change.lists[1].is_some() && change.lists[0].is_none()));
        change.update(cx, |change, cx| change.toggle_list(1, cx));
        assert!(change.read_with(cx, |change, _| change.lists[1].is_none()));
    }
}
