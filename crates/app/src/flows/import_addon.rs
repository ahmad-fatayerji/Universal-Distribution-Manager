//! An add-on file that was opened or dropped: which folder it is for and what it
//! is called there. It is stored next to the folder, which itself stays as it is.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::{Disableable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, Failure, ImportPackage, JobOutcome, PackageSource};

use super::parts::{Choice, Choices, library_choices, say};
use super::request::JobRequest;
use super::run::{Expected, JobRun, RunEvent};
use crate::dialogs::{DialogView, close_button};
use crate::nav::{self, ItemTab, Page};
use crate::store::{StoreEvent, run_in};
use crate::theme::tokens;
use crate::ui::{ErrorNotice, FormField, answer_footer, dialog_body, text_input};

enum Stage {
    Asking,
    Adding(CollectionId, Entity<JobRun>),
}

pub struct ImportAddonDialog {
    file: PathBuf,
    stage: Stage,
    items: Choices<CollectionId>,
    item: Option<CollectionId>,
    name: Entity<InputState>,
    failure: Option<Failure>,
    /// The job asked for, while it is starting.
    request: Option<JobRequest>,
    _starting: Option<Task<()>>,
    _run_events: Option<Subscription>,
    primary: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl ImportAddonDialog {
    /// `item` is the folder whose page the file was picked on.
    pub fn new(file: PathBuf, item: Option<CollectionId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let items: Choices<CollectionId> =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true));
        let suggested = file.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(suggested));
        let store = crate::app::store(cx);
        let _subscriptions = [
            cx.subscribe_in(&store, window, |dialog: &mut Self, _, event: &StoreEvent, window, cx| {
                if matches!(event, StoreEvent::Library) {
                    dialog.fill_items(window, cx);
                }
            }),
            cx.subscribe(
                &items,
                |dialog: &mut Self, _, event: &SelectEvent<SearchableVec<Choice<CollectionId>>>, cx| {
                    let SelectEvent::Confirm(chosen) = event;
                    dialog.item = *chosen;
                    dialog.failure = None;
                    cx.notify();
                },
            ),
            cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let mut dialog = Self {
            file,
            stage: Stage::Asking,
            items,
            item,
            name,
            failure: None,
            request: None,
            _starting: None,
            _run_events: None,
            primary: cx.focus_handle(),
            _subscriptions,
        };
        dialog.fill_items(window, cx);
        dialog
    }

    fn fill_items(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choices) = library_choices(cx) else { return };
        // Which of several folders it is for is written nowhere in the file name.
        if let [only] = choices.as_slice() {
            self.item = Some(only.value);
        }
        let chosen = self.item;
        self.items.update(cx, |items, cx| {
            items.set_items(SearchableVec::new(choices), window, cx);
            if let Some(chosen) = chosen {
                items.set_selected_value(&chosen, window, cx);
            }
        });
        cx.notify();
    }

    fn wanted(&self, cx: &App) -> Result<ImportPackage, &'static str> {
        let item = self.item.ok_or("Choose which folder it is for")?;
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return Err("Give it a name");
        }
        Ok(ImportPackage { item, name, from: PackageSource::File(self.file.clone()) })
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.request.is_some() || !matches!(self.stage, Stage::Asking) {
            return;
        }
        let Ok(wanted) = self.wanted(cx) else { return };
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self.failure = None;
        let (item, done) = (wanted.item, SharedString::from(format!("Added {}", wanted.name)));
        self._starting = Some(run_in(
            window,
            cx,
            move |backend| backend.import_package(wanted).map(|job| ticket.started(backend, job)),
            move |dialog, started, window, cx| {
                let request = dialog.request.take();
                match started {
                    Ok(job) => {
                        if let Some(request) = request {
                            request.settle();
                        }
                        let expected = Expected { done: Some(done), retry: true, ..Expected::default() };
                        let run = cx.new(|cx| JobRun::new(job, expected, window, cx));
                        dialog._run_events =
                            Some(cx.subscribe_in(&run, window, |dialog, _, event: &RunEvent, window, cx| {
                                if matches!(event, RunEvent::Retry) {
                                    dialog.stage = Stage::Asking;
                                    dialog.add(window, cx);
                                }
                                cx.notify();
                            }));
                        dialog.stage = Stage::Adding(item, run);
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

impl DialogView for ImportAddonDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Add an add-on".into()
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let failure = self.failure.clone().map(|failure| ErrorNotice::new("import-error", failure));
        match &self.stage {
            Stage::Asking => {
                let reason = self.wanted(cx).err();
                let busy = self.request.is_some();
                let add = Button::new("import-add")
                    .primary()
                    .label("Add")
                    .loading(busy)
                    .disabled(reason.is_some() || busy)
                    .track_focus(&self.primary)
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.add(window, cx)));
                answer_footer(failure, reason, [close_button("Cancel"), add], cx)
            }
            Stage::Adding(item, run) => {
                let id = *item;
                let run = run.read(cx);
                let mut buttons = run.controls();
                if run.has_succeeded() {
                    buttons.push(close_button("Done"));
                    buttons.push(
                        Button::new("import-show").primary().label("Show add-ons").track_focus(&self.primary).on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                nav::go(Page::Item { id, tab: ItemTab::Profiles }, window, cx);
                            },
                        ),
                    );
                } else {
                    buttons.push(close_button(run.leave_label()).track_focus(&self.primary));
                }
                answer_footer(failure, None, buttons, cx)
            }
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add(window, cx);
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(if self.item.is_some() { self.primary.clone() } else { self.items.focus_handle(cx) })
    }
}

impl Render for ImportAddonDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Stage::Adding(_, run) = &self.stage {
            let stored = matches!(run.read(cx).outcome(), Some(JobOutcome::PackageImported(_)));
            return dialog_body().child(run.clone()).when(stored, |body| {
                body.child(say(
                    "import-off",
                    "It is stored but not in use. Switch it on in one of the folder's profiles; you see what changes \
                     before it is applied.",
                ))
            });
        }
        let file = self.file.file_name().unwrap_or(self.file.as_os_str()).to_string_lossy().into_owned();
        let nothing_there = crate::app::store(cx).read(cx).library().ready().is_some_and(|items| items.is_empty());
        dialog_body()
            .child(say("import-what", format!("{file} is an add-on. Adding it does not change your files.")))
            .child(
                FormField::new("Folder it is for")
                    .help("The one that it was made for. Its files are compared with that folder.")
                    .error(
                        nothing_there
                            .then_some("Your library is empty. Add the folder first, then open this file again."),
                    )
                    .child(
                        Select::new(&self.items)
                            .placeholder("Choose a folder")
                            .accessibility_label("Folder it is for")
                            .bg(tokens(cx).surface),
                    ),
            )
            .child(
                FormField::new("Name")
                    .help("How it is listed among your add-ons.")
                    .child(text_input(&self.name, "Name", cx)),
            )
    }
}
