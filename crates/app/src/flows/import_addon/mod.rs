//! Making an add-on, or adding one from a file: choose where it comes from,
//! review its files, name it. It is stored next to the folder and nothing is
//! switched on; the last step offers to put it into a profile.

mod after;
mod list;
mod model;
mod view;

use std::path::PathBuf;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SearchableVec, SelectEvent, SelectState};
use gpui_kit::*;
use udm_api::{
    CollectionId, Error, ErrorKind, Failure, ImportPackage, ImportPreview, JobOutcome, JobState, PackageSource,
    ProfileId,
};

use self::after::After;
use self::list::Files;
use super::parts::{Choice, Choices, library_choices};
use super::request::JobRequest;
use super::run::{Expected, JobRun, RunEvent};
use crate::store::{JobWatch, StoreEvent, run_in};
use crate::ui::{PathChanged, PathField, PathKind};

/// Where the files of the add-on are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Folder,
    Copy,
    Changes,
    File,
}

impl Source {
    const ALL: [Self; 4] = [Self::Folder, Self::Copy, Self::Changes, Self::File];
}

enum Stage {
    Choosing,
    /// Working out what the add-on would consist of.
    Reading,
    Failed(Failure),
    Review(Entity<Files>),
    Adding(Entity<Files>, Entity<JobRun>),
}

pub struct ImportAddonDialog {
    /// The add-on file that was opened or dropped. Then there is no source to choose.
    opened: Option<PathBuf>,
    item: Option<CollectionId>,
    /// The folder has to be chosen here: the opened file does not say it.
    ask_folder: bool,
    /// The profile that was open when this was started.
    into: Option<ProfileId>,
    items: Choices<CollectionId>,
    source: Source,
    folder: Entity<PathField>,
    copy: Entity<PathField>,
    file: Entity<PathField>,
    name: Entity<InputState>,
    /// The name last suggested, so that a name the user typed is left alone.
    suggested: String,
    stage: Stage,
    /// What was reviewed, to add exactly that.
    reviewed: Option<PackageSource>,
    after: After,
    failure: Option<Failure>,
    /// The job asked for. Closing the dialog drops it, which cancels a comparison.
    request: Option<JobRequest>,
    watch: Option<JobWatch>,
    _task: Option<Task<()>>,
    _run_events: Option<Subscription>,
    _files_changed: Option<Subscription>,
    primary: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ImportAddonDialog {
    /// For a file that was opened; `item` is the folder where that is known.
    pub fn opened(file: PathBuf, item: Option<CollectionId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut dialog = Self::build(Some(file), item, None, window, cx);
        dialog.ask_folder = item.is_none();
        dialog.fill_items(window, cx);
        if dialog.item.is_some() {
            dialog.ask_folder = false;
            dialog.review(window, cx);
        }
        dialog
    }

    /// From the folder's own page, starting with the choice of the source.
    pub fn new(item: CollectionId, into: Option<ProfileId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(None, Some(item), into, window, cx)
    }

    fn build(
        opened: Option<PathBuf>,
        item: Option<CollectionId>,
        into: Option<ProfileId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let items: Choices<CollectionId> =
            cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true));
        let mut field = |kind, name: &'static str| cx.new(|cx| PathField::new(kind, name, window, cx));
        let folder = field(PathKind::Folder, "Folder with changed files");
        let copy = field(PathKind::Folder, "Modified copy");
        let file = field(PathKind::OpenFile("Add-on", &["udmaddon"]), "Add-on file");
        let name = cx.new(|cx| InputState::new(window, cx));
        let store = crate::app::store(cx);
        let mut _subscriptions = vec![
            cx.subscribe_in(&store, window, |dialog: &mut Self, _, event: &StoreEvent, window, cx| {
                if matches!(event, StoreEvent::Library) && dialog.ask_folder {
                    dialog.fill_items(window, cx);
                }
            }),
            cx.subscribe(
                &items,
                |dialog: &mut Self, _, event: &SelectEvent<SearchableVec<Choice<CollectionId>>>, cx| {
                    let SelectEvent::Confirm(chosen) = event;
                    dialog.item = *chosen;
                    cx.notify();
                },
            ),
            cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        for path in [&folder, &copy, &file] {
            _subscriptions.push(cx.subscribe(path, |dialog: &mut Self, _, _: &PathChanged, cx| {
                dialog.failure = None;
                cx.notify();
            }));
        }
        Self {
            opened,
            item,
            ask_folder: false,
            into,
            items,
            source: Source::Folder,
            folder,
            copy,
            file,
            name,
            suggested: String::new(),
            stage: Stage::Choosing,
            reviewed: None,
            after: After::NotAsked,
            failure: None,
            request: None,
            watch: None,
            _task: None,
            _run_events: None,
            _files_changed: None,
            primary: cx.focus_handle(),
            _subscriptions,
        }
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

    fn path_field(&self) -> Option<&Entity<PathField>> {
        match self.source {
            Source::Folder => Some(&self.folder),
            Source::Copy => Some(&self.copy),
            Source::File => Some(&self.file),
            Source::Changes => None,
        }
    }

    /// The source as chosen, or what is still missing.
    fn from(&self, cx: &App) -> Result<PackageSource, &'static str> {
        if self.item.is_none() {
            return Err("Choose which folder it is for");
        }
        if let Some(file) = &self.opened {
            return Ok(PackageSource::File(file.clone()));
        }
        let path = || self.path_field().and_then(|field| field.read(cx).path(cx));
        match self.source {
            Source::Folder => path().map(PackageSource::Folder).ok_or("Choose the folder"),
            Source::Copy => path().map(PackageSource::ModifiedCopy).ok_or("Choose the copy"),
            Source::File => path().map(PackageSource::File).ok_or("Choose the add-on file"),
            Source::Changes => Ok(PackageSource::CurrentChanges),
        }
    }

    /// Whether there is a step before the review to go back to.
    fn can_go_back(&self) -> bool {
        self.opened.is_none() || self.ask_folder
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stage = Stage::Choosing;
        self.request = None;
        self.watch = None;
        self.failure = None;
        self.primary.focus(window, cx);
        cx.notify();
    }

    /// Asks what the add-on would consist of. Nothing is stored.
    fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Ok(from), Some(item)) = (self.from(cx), self.item) else { return };
        self.stage = Stage::Reading;
        self.failure = None;
        self.watch = None;
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self._task = Some(run_in(
            window,
            cx,
            move |backend| backend.preview_import(item, from).map(|job| ticket.started(backend, job)),
            |dialog, started, window, cx| match started {
                Ok(job) => {
                    dialog.watch = Some(JobWatch::new(job, window, cx, |dialog, job, window, cx| match &job.state {
                        JobState::Completed(JobOutcome::ImportPreview(preview)) => {
                            dialog.prepare((**preview).clone(), window, cx)
                        }
                        JobState::Failed(failure) => dialog.fail(failure.clone(), cx),
                        JobState::Cancelled => {
                            let error = Error::new(ErrorKind::Cancelled, "the comparison was cancelled");
                            dialog.fail(udm_api::explain::failure(&error), cx);
                        }
                        _ => {}
                    }));
                }
                Err(failure) => dialog.fail(failure, cx),
            },
        ));
        cx.notify();
    }

    fn fail(&mut self, failure: Failure, cx: &mut Context<Self>) {
        self.request = None;
        self.stage = Stage::Failed(failure);
        cx.notify();
    }

    /// Sorts a list that may be very long away from the screen, then shows it.
    fn prepare(&mut self, preview: ImportPreview, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = self.request.take() {
            request.settle();
        }
        let ImportPreview { from, suggested_name, files, .. } = preview;
        let choosable = !matches!(from, PackageSource::File(_));
        self._task = Some(cx.spawn_in(window, async move |dialog, cx| {
            let prepared = cx.background_spawn(async move { list::prepare(files) }).await;
            let _ = dialog.update_in(cx, |dialog, window, cx| {
                if dialog.name.read(cx).value().as_ref() == dialog.suggested {
                    let suggested = suggested_name.clone();
                    dialog.name.update(cx, |name, cx| name.set_value(suggested, window, cx));
                }
                dialog.suggested = suggested_name;
                dialog.reviewed = Some(from);
                let files = cx.new(|cx| Files::new(prepared, choosable, window, cx));
                dialog._files_changed = Some(cx.observe(&files, |_, _, cx| cx.notify()));
                dialog.stage = Stage::Review(files);
                // Enter accepts what is suggested.
                dialog.primary.focus(window, cx);
                cx.notify();
            });
        }));
    }

    /// Why *Add add-on* cannot be pressed yet.
    fn missing(&self, files: &Files, cx: &App) -> Option<&'static str> {
        if files.total().files == 0 {
            Some("Tick at least one file")
        } else if self.name.read(cx).value().trim().is_empty() {
            Some("Give it a name")
        } else {
            None
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Stage::Review(files) = &self.stage else { return };
        if self.request.is_some() || self.missing(files.read(cx), cx).is_some() {
            return;
        }
        let (Some(item), Some(from)) = (self.item, self.reviewed.clone()) else { return };
        let files = files.clone();
        let name = self.name.read(cx).value().trim().to_string();
        let leave_out = files.read(cx).left_out();
        let done = SharedString::from(format!("Added {name}"));
        let wanted = ImportPackage { item, name, from, leave_out };
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self.failure = None;
        self._task = Some(run_in(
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
                                if matches!(event, RunEvent::Retry)
                                    && let Stage::Adding(files, _) = &dialog.stage
                                {
                                    dialog.stage = Stage::Review(files.clone());
                                    dialog.add(window, cx);
                                }
                                cx.notify();
                            }));
                        dialog.stage = Stage::Adding(files, run);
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
