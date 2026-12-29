//! What a change would do, and the decision about it. Getting a version, going
//! back, switching add-ons, restoring and applying a patch are the same thing with
//! a different [`UpdateSource`]. Once it is decided the work belongs to the page.

mod asked;
mod dialog;
pub mod model;
mod view;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{
    CollectionId, Conflict, ConflictChoice, Error, ErrorKind, Failure, InstallRequest, JobId, JobOutcome, JobState,
    Relationship, UpdatePreview, UpdateSource,
};

use self::model::{Choices, Issue, Switch, action_label, blocker, can_choose_history, loses_edits, nothing_to_do};
use super::file_list::FileList;
use super::request::JobRequest;
use crate::dialogs::close_button;
use crate::store::{JobWatch, StoreEvent, run_in};
use crate::theme::tokens;
use crate::ui::{ButtonExt as _, ErrorNotice};

pub use asked::{Asked, Next};
pub use dialog::ChangeDialog;

/// Who holds the change, which decides what becomes of it when something else is
/// opened in the stead of its dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    /// The dialog itself: with it the change is gone.
    Dialog,
    /// A page, which goes on showing it.
    Page,
}

/// The change was decided, and this job makes it.
pub struct Started(pub JobId);

enum Stage {
    /// How far the comparison is, once that is known.
    Comparing(Option<f32>),
    Failed(Failure),
    Ready(Box<UpdatePreview>),
}

/// How far a change is, for a page that says it in its own way.
pub enum State<'a> {
    Comparing,
    Failed(&'a Failure),
    Ready(&'a UpdatePreview, Choices),
}

pub struct Change {
    source: UpdateSource,
    host: Host,
    /// What the folder is called, until the comparison says more.
    name: SharedString,
    stage: Stage,
    /// The two profiles, for a change of profile.
    switch: Option<Switch>,
    /// Back to what the folder held until another program changed it. Which of the
    /// two is newer may not be known.
    goes_back: bool,
    /// The user's own choice, which a new comparison leaves alone.
    keep_previous: Option<bool>,
    conflicts: ConflictChoice,
    /// The files that the choice above was made for.
    decided_for: Vec<Conflict>,
    details: bool,
    /// The names of the changed files, for the summaries that are open.
    lists: [Option<Entity<FileList>>; view::KINDS],
    conflict_list: Option<Entity<FileList>>,
    /// Why the last attempt to install was refused.
    refused: Option<Failure>,
    /// The comparison or the install asked for. Dropping it cancels it.
    request: Option<JobRequest>,
    installing: bool,
    made: bool,
    watch: Option<JobWatch>,
    _task: Option<Task<()>>,
    _store: Subscription,
    primary: FocusHandle,
    dismiss: FocusHandle,
}

impl EventEmitter<Started> for Change {}

/// Who updates the folder that is about to change, where a launcher does.
fn origin_of(preview: &UpdatePreview, cx: &App) -> Option<String> {
    let item = item_of(&preview.source)?;
    crate::app::store(cx).read(cx).item(item)?.origin.clone()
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
            goes_back: false,
            keep_previous: None,
            conflicts: ConflictChoice::Stop,
            decided_for: Vec::new(),
            details: false,
            lists: Default::default(),
            conflict_list: None,
            refused: None,
            request: None,
            installing: false,
            made: false,
            watch: None,
            _task: None,
            _store,
            primary: cx.focus_handle(),
            dismiss: cx.focus_handle(),
        };
        change.compare(window, cx);
        change
    }

    pub fn state(&self) -> State<'_> {
        match &self.stage {
            Stage::Comparing(_) => State::Comparing,
            Stage::Failed(failure) => State::Failed(failure),
            Stage::Ready(preview) => State::Ready(preview, self.choices(preview)),
        }
    }

    /// Why it was refused when it was to be made.
    pub fn refused(&self) -> Option<&Failure> {
        self.refused.as_ref()
    }

    /// It was decided, and the engine has not named the job yet.
    pub fn is_starting(&self) -> bool {
        self.installing
    }

    /// The job that makes it has begun.
    pub fn is_made(&self) -> bool {
        self.made
    }

    /// Whether it needs no word from anybody: into an empty folder, or only forward
    /// to what is known to be newer with what is there now kept, nothing lost or
    /// switched off by it, and nothing in its way.
    pub fn goes_ahead(&self) -> bool {
        let Stage::Ready(preview) = &self.stage else { return false };
        let choices = self.choices(preview);
        let forward = matches!(preview.relationship, Relationship::Newer(_))
            && choices.keep_previous
            && can_choose_history(preview);
        (preview.from.is_none() || forward)
            && blocker(preview, choices).is_none()
            && preview.conflicts.is_empty()
            && preview.dropped_packages.is_empty()
            && !loses_edits(preview, choices)
            && !nothing_to_do(preview)
    }

    /// Whether what is there now stays on this PC.
    pub fn keep(&mut self, keep: bool, cx: &mut Context<Self>) {
        self.keep_previous = Some(keep);
        cx.notify();
    }

    /// The dialog opens with everything there is to know.
    pub fn unfold(&mut self, cx: &mut Context<Self>) {
        self.details = true;
        cx.notify();
    }

    /// A comparison is running, or something was decided about it.
    pub fn holds_work(&self) -> bool {
        match &self.stage {
            Stage::Comparing(_) => true,
            Stage::Ready(_) => self.keep_previous.is_some() || self.conflicts != ConflictChoice::Stop,
            Stage::Failed(_) => false,
        }
    }

    /// The main button, once Enter may safely press it.
    fn safe_primary(&self) -> Option<FocusHandle> {
        let preview = self.ready_to_install()?;
        (!loses_edits(preview, self.choices(preview))).then(|| self.primary.clone())
    }

    fn short_of_room(&self) -> bool {
        matches!(&self.stage, Stage::Ready(preview)
            if model::issue(preview, self.choices(preview)) == Some(Issue::Space))
    }

    /// Asks for a fresh preview. Nothing on disk changes.
    pub fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stage = Stage::Comparing(None);
        self.refused = None;
        self.installing = false;
        self.watch = None;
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
        self.dismiss.focus(window, cx);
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
        self.conflict_list = (!preview.conflicts.is_empty() && !self.undoes_an_update(&preview))
            .then(|| cx.new(|cx| FileList::of_conflicts("Your files that are in the way", &preview.conflicts, cx)));
        self.stage = Stage::Ready(preview);
        // Enter does the main thing once there is one and nothing stands in its way.
        // On a page it is not in front unless its button has the focus already.
        if let Some(primary) = self.safe_primary().filter(|_| self.dismiss.is_focused(window)) {
            primary.focus(window, cx);
        }
        cx.notify();
    }

    fn choices(&self, preview: &UpdatePreview) -> Choices {
        Choices {
            keep_previous: can_choose_history(preview) && self.keep_previous.unwrap_or(preview.keep_previous_default),
            conflicts: if self.undoes_an_update(preview) { ConflictChoice::Overwrite } else { self.conflicts },
        }
    }

    /// Going back while what the other program installed is not recorded. Its files
    /// are all in the way then: they are what one goes back from, not the user's
    /// own, and copies of each of them would be of no use to anybody.
    fn undoes_an_update(&self, preview: &UpdatePreview) -> bool {
        self.goes_back && matches!(preview.source, UpdateSource::Restore { .. })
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

    pub fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = self.ready_to_install() else { return };
        let Choices { keep_previous, conflicts } = self.choices(preview);
        let install = InstallRequest { preview: preview.id, keep_previous, conflicts };
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self.installing = true;
        self.refused = None;
        // What a change of add-ons cannot put back is said again once it is done.
        let switched = match (&self.source, &self.stage) {
            (UpdateSource::Profile { item, .. }, Stage::Ready(preview)) => Some((*item, preview.not_restored.count)),
            _ => None,
        };
        self._task = Some(run_in(
            window,
            cx,
            move |backend| backend.install(install).map(|job| ticket.started(backend, job)),
            move |change, result, _, cx| {
                change.installing = false;
                let request = change.request.take();
                match result {
                    Ok(job) => {
                        if let Some(request) = request {
                            request.settle();
                        }
                        change.watch = None;
                        change.made = true;
                        if let Some((item, count)) = switched {
                            let store = crate::app::store(cx);
                            store.update(cx, |store, _| store.expect_not_put_back(job, item, count));
                        }
                        cx.emit(Started(job));
                    }
                    Err(failure) => change.refused = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// The title of the dialog around this.
    fn title(&self) -> SharedString {
        match &self.stage {
            Stage::Ready(preview) if self.goes_back => model::back_title(preview).into(),
            Stage::Ready(preview) => model::title(preview, self.switch.as_ref()).into(),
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

    /// The buttons of the dialog, the main one last.
    fn buttons(&self, cx: &mut Context<Self>) -> Vec<Button> {
        let leave = |label: &'static str| close_button(label).track_focus(&self.dismiss);
        match &self.stage {
            Stage::Comparing(_) => vec![leave("Cancel")],
            Stage::Failed(_) => vec![leave("Close")],
            Stage::Ready(preview) if nothing_to_do(preview) => vec![leave("Close").primary()],
            Stage::Ready(preview) => {
                let blocked = blocker(preview, self.choices(preview)).is_some();
                let verb = if self.goes_back { "Go back" } else { action_label(preview, self.switch.as_ref()) };
                let install = Button::new("preview-install")
                    .primary()
                    .caption(verb)
                    .track_focus(&self.primary)
                    .loading(self.installing)
                    .main_off(self.installing || blocked, &tokens(cx))
                    .on_click(cx.listener(|change, _, window, cx| change.install(window, cx)));
                vec![leave("Cancel"), install]
            }
        }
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
