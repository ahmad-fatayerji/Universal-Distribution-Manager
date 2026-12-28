//! "Share my version": one dialog, mostly filled in already, then progress.

mod form;
mod view;

use std::collections::HashMap;

use gpui_kit::component::Disableable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{CollectionId, Failure, JobState};

use super::{DialogView, close_button};
use crate::flows::file_list::FileList;
use crate::flows::parts;
use crate::nav::{self, ItemTab, Page};
use crate::pages::friends::{audience_name, words};
use crate::store::{JobWatch, StoreEvent, run_in};
use crate::theme::dp;
use crate::ui::{ErrorNotice, JobRow, Notice, SkeletonRows, answer_footer, dialog_footer, hint};
use form::{Draft, Form};

/// Forms that wait, by folder.
#[derive(Default)]
struct Drafts(HashMap<CollectionId, Draft>);

impl Global for Drafts {}

enum Stage {
    Loading,
    Failed(Failure),
    Editing,
    /// The files that look private, all of them. The form waits.
    Files(Entity<FileList>),
    Sharing {
        job: Entity<JobRow>,
        failed: bool,
        names: String,
    },
    Done {
        names: String,
    },
}

pub struct ShareDialog {
    item: CollectionId,
    stage: Stage,
    /// Kept while sharing, so that a failure can go back to it as it was.
    form: Option<Form>,
    starting: bool,
    /// Why sharing could not be started.
    failure: Option<Failure>,
    /// Kept to the end: as long as it lives, this dialog says how it went and
    /// not a toast as well.
    _watch: Option<JobWatch>,
    primary: FocusHandle,
    _task: Option<Task<()>>,
    _store: Subscription,
}

impl ShareDialog {
    pub fn new(item: CollectionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _store = cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::Settings) {
                cx.notify();
            }
        });
        let mut dialog = Self {
            item,
            stage: Stage::Loading,
            form: None,
            starting: false,
            failure: None,
            _watch: None,
            primary: cx.focus_handle(),
            _task: None,
            _store,
        };
        dialog.load(window, cx);
        dialog
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.item;
        self.stage = Stage::Loading;
        let work = move |b: &dyn udm_api::Backend| b.preview_share(item);
        self._task = Some(run_in(window, cx, work, move |dialog, result, window, cx| {
            match result {
                Ok(preview) => {
                    let mut form = Form::new(preview, |d: &mut Self| d.form.as_mut(), window, cx);
                    if let Some(draft) = cx.default_global::<Drafts>().0.remove(&item) {
                        form.restore(draft, window, cx);
                    }
                    dialog.form = Some(form);
                    dialog.stage = Stage::Editing;
                }
                Err(failure) => dialog.stage = Stage::Failed(failure),
            }
            cx.notify();
        }));
        cx.notify();
    }

    fn review_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let files = cx.new(|cx| FileList::of_paths("Files that look private", &form.preview.sensitive, cx));
        self.stage = Stage::Files(files);
        self.primary.focus(window, cx);
        cx.notify();
    }

    fn back_to_form(&mut self, cx: &mut Context<Self>) {
        self.stage = Stage::Editing;
        cx.notify();
    }

    /// Leaving files out is done on the folder's Files tab. What was typed here
    /// is there again when sharing is opened next.
    fn open_files_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = &self.form {
            let draft = form.draft(cx);
            cx.default_global::<Drafts>().0.insert(self.item, draft);
        }
        nav::go(Page::Item { id: self.item, tab: ItemTab::Files }, window, cx);
    }

    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Form)) {
        if let Some(form) = &mut self.form {
            change(form);
            self.failure = None;
            cx.notify();
        }
    }

    fn ready(&self) -> bool {
        matches!(self.stage, Stage::Editing)
            && !self.starting
            && self.form.as_ref().is_some_and(|f| f.missing().is_none())
    }

    fn share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        let Some(form) = &self.form else { return };
        let names = words::name_list(form.audiences().iter().map(audience_name));
        let request = form.request(cx);
        self.starting = true;
        self.failure = None;
        self._task = Some(run_in(
            window,
            cx,
            move |b| b.share(request),
            |dialog, result, window, cx| {
                dialog.starting = false;
                match result {
                    Ok(id) => {
                        let watch = JobWatch::new(id, window, cx, |dialog: &mut Self, info, _, cx| {
                            match (&info.state, &mut dialog.stage) {
                                (JobState::Completed(_), Stage::Sharing { names, .. }) => {
                                    let names = std::mem::take(names);
                                    dialog.stage = Stage::Done { names };
                                }
                                (JobState::Failed(_), Stage::Sharing { failed, .. }) => *failed = true,
                                (JobState::Cancelled, _) => dialog.stage = Stage::Editing,
                                // The card shows progress by itself.
                                _ => return,
                            }
                            cx.notify();
                        });
                        let job = cx.new(|cx| JobRow::new(id, cx));
                        dialog.stage = Stage::Sharing { job, failed: false, names };
                        dialog._watch = Some(watch);
                        dialog.primary.focus(window, cx);
                    }
                    Err(failure) => dialog.failure = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }
}

impl DialogView for ShareDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Share my version".into()
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &self.stage {
            Stage::Loading | Stage::Editing => {
                let share = Button::new("share-version")
                    .primary()
                    .label("Share version")
                    .loading(self.starting)
                    .disabled(!self.ready())
                    .track_focus(&self.primary)
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.share(window, cx)));
                let missing = self.form.as_ref().and_then(Form::missing);
                answer_footer(
                    self.failure.clone().map(|failure| ErrorNotice::new("action-failed", failure)),
                    missing,
                    [close_button("Cancel"), share],
                    cx,
                )
            }
            Stage::Failed(_) => dialog_footer(None, [close_button("Close")]),
            Stage::Files(_) => {
                let tab = Button::new("open-files")
                    .label("Open the Files tab")
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.open_files_tab(window, cx)));
                let back = Button::new("back-to-form")
                    .primary()
                    .label("Back to sharing")
                    .track_focus(&self.primary)
                    .on_click(cx.listener(|dialog, _, _, cx| dialog.back_to_form(cx)));
                dialog_footer(None, [tab, back])
            }
            Stage::Sharing { failed, .. } => {
                let back = failed.then(|| {
                    Button::new("back").label("Back").on_click(cx.listener(|dialog, _, _, cx| {
                        dialog.stage = Stage::Editing;
                        cx.notify();
                    }))
                });
                dialog_footer(back, [close_button("Close").track_focus(&self.primary)])
            }
            Stage::Done { .. } => dialog_footer(None, [close_button("Done").primary().track_focus(&self.primary)]),
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.stage {
            Stage::Done { .. } => window.close_dialog(cx),
            Stage::Files(_) => self.back_to_form(cx),
            _ => self.share(window, cx),
        }
    }

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        Some(self.primary.clone())
    }

    fn width(&self) -> f32 {
        560.0
    }
}

impl Render for ShareDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.stage {
            Stage::Loading => SkeletonRows::new(3).into_any_element(),
            Stage::Failed(failure) => ErrorNotice::new("share-error", failure.clone())
                .on_retry({
                    let dialog = cx.weak_entity();
                    move |window, cx| {
                        let _ = dialog.update(cx, |dialog, cx| dialog.load(window, cx));
                    }
                })
                .into_any_element(),
            Stage::Editing => match &self.form {
                Some(form) => self.editing(form, cx).into_any_element(),
                None => SkeletonRows::new(3).into_any_element(),
            },
            Stage::Files(files) => div()
                .flex()
                .flex_col()
                .gap(dp(12.0))
                .child(parts::say(
                    "private-explained",
                    "These are part of the folder, so the people you share with receive them. To keep some of them \
                     to yourself, leave them out on the Files tab. What you have filled in here is kept.",
                ))
                .child(files.clone())
                .into_any_element(),
            Stage::Sharing { job, failed, .. } => div()
                .flex()
                .flex_col()
                .gap(dp(12.0))
                .child(job.clone())
                .children((!failed).then(|| hint("You can close this. Sharing goes on in the background.", cx)))
                .into_any_element(),
            Stage::Done { names } => Notice::success("shared", "Shared")
                .text(format!("{names} can now receive this version from this PC while the app is open."))
                .into_any_element(),
        };
        div().pb(dp(8.0)).child(body)
    }
}
