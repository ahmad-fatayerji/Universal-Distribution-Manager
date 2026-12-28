//! What an update would do, then doing it, in one dialog. Receiving a version,
//! going back, switching profile, restoring and installing a patch are the same
//! dialog with a different [`UpdateSource`].

mod model;
mod view;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    CollectionId, Conflict, ConflictChoice, Error, ErrorKind, Failure, InstallRequest, JobId, JobOutcome, JobState,
    UpdatePreview, UpdateSource,
};

use self::model::{
    Choices, Switch, action_label, blocker, can_choose_history, done_title, loses_edits, nothing_to_do, plan,
};
use super::file_list::FileList;
use super::parts::{self, view_folder};
use super::request::JobRequest;
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::{DialogView, close_button};
use crate::nav::{self, ItemTab, Page};
use crate::store::{JobWatch, run_in};
use crate::ui::{ErrorNotice, JobProgressBar, Notice, SkeletonRows, answer_footer, dialog_body};

enum Stage {
    /// How far the comparison is, once that is known.
    Comparing(Option<f32>),
    Failed(Failure),
    Ready(Box<UpdatePreview>),
    Running(Box<UpdatePreview>, Entity<JobRun>),
}

pub struct PreviewDialog {
    source: UpdateSource,
    /// What the item is called, for the title.
    name: SharedString,
    stage: Stage,
    /// The two profiles, for a change of profile.
    switch: Option<Switch>,
    /// The user's own choice, which a new comparison leaves alone.
    keep_previous: Option<bool>,
    conflicts: ConflictChoice,
    /// The files that the choice above was made for.
    decided_for: Vec<Conflict>,
    /// The names of the changed files, for the summaries that are open.
    lists: [Option<Entity<FileList>>; 4],
    conflict_list: Option<Entity<FileList>>,
    all_notes: bool,
    /// Why the last attempt to install was refused.
    refused: Option<Failure>,
    /// The comparison or the install asked for. Closing the dialog drops it.
    request: Option<JobRequest>,
    installing: bool,
    watch: Option<JobWatch>,
    _task: Option<Task<()>>,
    _run_events: Option<Subscription>,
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

impl PreviewDialog {
    pub fn new(source: UpdateSource, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let item = item_of(&source).and_then(|id| crate::app::store(cx).read(cx).item(id));
        let name = match (&source, item) {
            (_, Some(item)) => item.name.clone(),
            (UpdateSource::Patch { folder, .. }, _) => {
                folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
            }
            _ => String::new(),
        };
        let mut dialog = Self {
            source,
            name: if name.is_empty() { "Review changes".into() } else { name.into() },
            stage: Stage::Comparing(None),
            switch: None,
            keep_previous: None,
            conflicts: ConflictChoice::Stop,
            decided_for: Vec::new(),
            lists: Default::default(),
            conflict_list: None,
            all_notes: false,
            refused: None,
            request: None,
            installing: false,
            watch: None,
            _task: None,
            _run_events: None,
            primary: cx.focus_handle(),
            dismiss: cx.focus_handle(),
        };
        dialog.compare(window, cx);
        dialog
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
            |dialog, result, window, cx| match result {
                Ok((job, switch)) => {
                    dialog.switch = switch;
                    dialog.watch = Some(JobWatch::new(job, window, cx, |dialog, job, window, cx| {
                        dialog.on_comparison(&job.state, window, cx)
                    }));
                }
                Err(failure) => dialog.fail(failure, cx),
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
        self.name = preview.item_name.clone().into();
        // A choice about files holds only for exactly those files.
        if self.decided_for != preview.conflicts {
            self.conflicts = ConflictChoice::Stop;
            self.decided_for = preview.conflicts.clone();
        }
        self.conflict_list = (!preview.conflicts.is_empty())
            .then(|| cx.new(|cx| FileList::of_conflicts("Your files that are in the way", &preview.conflicts, cx)));
        self.stage = Stage::Ready(preview);
        // Enter does the main thing once there is one and nothing stands in its way.
        if self.ready_to_install().is_some_and(|preview| !loses_edits(preview, self.choices(preview))) {
            self.primary.focus(window, cx);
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
            |dialog, result, window, cx| {
                dialog.installing = false;
                match result {
                    Ok(job) => dialog.follow(job, window, cx),
                    Err(failure) => {
                        dialog.request = None;
                        dialog.refused = Some(failure);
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
        let expected = Expected {
            plan: Some(plan(&preview)),
            done: Some(done_title(&preview, self.switch.as_ref()).into()),
            retry: true,
        };
        let run = cx.new(|cx| JobRun::new(job, expected, window, cx));
        self._run_events = Some(cx.subscribe_in(&run, window, |dialog, _, event: &RunEvent, window, cx| match event {
            RunEvent::State => cx.notify(),
            RunEvent::Retry => dialog.compare_again(window, cx),
        }));
        self.stage = Stage::Running(preview, run);
        self.dismiss.focus(window, cx);
    }

    /// The buttons while comparing, choosing or waiting, and why the last one
    /// cannot be pressed.
    fn buttons(&self, cx: &mut Context<Self>) -> (Option<&'static str>, Vec<Button>) {
        let cancel = |label: &'static str| close_button(label).track_focus(&self.dismiss);
        match &self.stage {
            Stage::Comparing(_) => (None, vec![cancel("Cancel")]),
            Stage::Failed(_) => (None, vec![cancel("Close")]),
            Stage::Ready(preview) if nothing_to_do(preview) => (None, vec![cancel("Close").primary()]),
            Stage::Ready(preview) => {
                let reason = blocker(preview, self.choices(preview)).map(|blocker| blocker.reason());
                let install = Button::new("preview-install")
                    .primary()
                    .label(action_label(preview, self.switch.as_ref()))
                    .track_focus(&self.primary)
                    .loading(self.installing)
                    .disabled(self.installing || reason.is_some())
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.install(window, cx)));
                (reason, vec![cancel("Cancel"), install])
            }
            Stage::Running(preview, run) => {
                let run = run.read(cx);
                if run.is_active() {
                    let mut buttons = run.controls();
                    buttons.push(cancel(run.leave_label()));
                    return (None, buttons);
                }
                // A profile is switched from the page of the folder itself.
                let from_elsewhere = !matches!(preview.source, UpdateSource::Profile { .. });
                let item = run.job().and_then(|job| job.collection).filter(|_| run.has_succeeded() && from_elsewhere);
                let mut buttons: Vec<_> = item.map(view_folder).into_iter().collect();
                buttons.push(cancel(run.leave_label()).primary());
                (None, buttons)
            }
        }
    }

    /// What is worth knowing once the update is in: add-ons that no longer run.
    fn aftermath(preview: &UpdatePreview, run: &JobRun) -> Option<Notice> {
        let id = run.job()?.collection?;
        if !run.has_succeeded() || preview.dropped_packages.is_empty() {
            return None;
        }
        let names = parts::join_names(&preview.dropped_packages);
        let (title, text) = if preview.dropped_packages.len() == 1 {
            (format!("{names} was switched off"), "It does not fit this version. It stays stored for later.")
        } else {
            (format!("{names} were switched off"), "They do not fit this version. They stay stored for later.")
        };
        Some(Notice::info("run-addons", title).text(text).action(
            Button::new("run-show-addons").label("Show add-ons").on_click(move |_, window, cx| {
                gpui_kit::component::WindowExt::close_dialog(window, cx);
                nav::go(Page::Item { id, tab: ItemTab::Profiles }, window, cx);
            }),
        ))
    }
}

impl DialogView for PreviewDialog {
    fn title(&self, _cx: &App) -> SharedString {
        self.name.clone()
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let refused = self.refused.clone().map(|failure| {
            let dialog = cx.entity();
            ErrorNotice::new("preview-refused", failure)
                .on_retry(move |window, cx| dialog.update(cx, |dialog, cx| dialog.compare_again(window, cx)))
        });
        let (reason, buttons) = self.buttons(cx);
        answer_footer(refused, reason, buttons, cx)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready_to_install().is_some_and(|preview| !loses_edits(preview, self.choices(preview))) {
            self.install(window, cx);
        }
    }

    fn initial_focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.dismiss.clone())
    }

    fn width(&self) -> f32 {
        640.0
    }
}

impl Render for PreviewDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.stage {
            Stage::Comparing(done) => dialog_body()
                .child(parts::say("preview-comparing", "Working out what changes. Your files are only read."))
                .map(|body| match done {
                    Some(done) => body.child(JobProgressBar::new("preview-progress", Some(*done))),
                    None => body.child(SkeletonRows::new(3)),
                })
                .into_any_element(),
            Stage::Failed(failure) => {
                let dialog = cx.entity();
                dialog_body()
                    .child(
                        ErrorNotice::new("preview-error", failure.clone()).on_retry(move |window, cx| {
                            dialog.update(cx, |dialog, cx| dialog.compare_again(window, cx))
                        }),
                    )
                    .into_any_element()
            }
            Stage::Ready(preview) => self.ready(preview, cx).into_any_element(),
            Stage::Running(preview, run) => {
                dialog_body().child(run.clone()).children(Self::aftermath(preview, run.read(cx))).into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use udm_api::{ConflictChoice, UpdateSource};

    use super::{PreviewDialog, Stage};
    use crate::testing::App;

    fn open(app: &App, title: &str, cx: &mut TestAppContext) -> Entity<PreviewDialog> {
        let (item, build) = app.version(title);
        let source = UpdateSource::Version { item, build };
        let dialog = app.act(cx, |window, cx| cx.new(|cx| PreviewDialog::new(source, window, cx)));
        app.advance(cx, 1.0);
        dialog
    }

    #[gpui_kit::test]
    async fn a_new_comparison_keeps_what_was_decided(cx: &mut TestAppContext) {
        let app = App::open(cx, 900.0).await;
        let dialog = open(&app, "December Update", cx);
        let keep = dialog.update(cx, |dialog, _| {
            let Stage::Ready(preview) = &dialog.stage else { panic!("compared") };
            let keep = !preview.keep_previous_default;
            dialog.keep_previous = Some(keep);
            dialog.conflicts = ConflictChoice::KeepCopies;
            keep
        });
        app.act(cx, |window, cx| dialog.update(cx, |dialog, cx| dialog.compare_again(window, cx)));
        app.advance(cx, 1.0);
        dialog.read_with(cx, |dialog, _| {
            assert!(matches!(dialog.stage, Stage::Ready(_)));
            assert_eq!(dialog.keep_previous, Some(keep));
            assert_eq!(dialog.conflicts, ConflictChoice::KeepCopies);
        });
        // For other files the question has to be asked again.
        dialog.update(cx, |dialog, _| dialog.decided_for.truncate(1));
        app.act(cx, |window, cx| dialog.update(cx, |dialog, cx| dialog.compare_again(window, cx)));
        app.advance(cx, 1.0);
        dialog.read_with(cx, |dialog, _| assert_eq!(dialog.conflicts, ConflictChoice::Stop));
    }

    #[gpui_kit::test]
    async fn file_names_are_listed_only_while_open(cx: &mut TestAppContext) {
        let app = App::open(cx, 900.0).await;
        let dialog = open(&app, "V1.4.2", cx);
        dialog.update(cx, |dialog, cx| dialog.toggle_list(1, cx));
        assert!(dialog.read_with(cx, |dialog, _| dialog.lists[1].is_some() && dialog.lists[0].is_none()));
        dialog.update(cx, |dialog, cx| dialog.toggle_list(1, cx));
        assert!(dialog.read_with(cx, |dialog, _| dialog.lists[1].is_none()));
    }
}
