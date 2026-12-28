//! Making an add-on, or adding one from a file: choose where it comes from,
//! review its files, name it. It is stored next to the folder and nothing is
//! switched on; the last step offers to put it into a profile.

mod after;
mod list;
mod model;
mod view;

use std::path::PathBuf;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use udm_api::{
    CollectionId, Error, ErrorKind, Failure, ImportPackage, ImportPreview, JobOutcome, JobState, PackageSource,
    ProfileId,
};

use self::after::After;
use self::list::Files;
use super::choose::{Choice, ChoiceList, Chosen};
use super::pick::{Pick, pick};
use super::request::JobRequest;
use super::run::{Expected, JobRun, RunEvent};
use crate::store::{JobWatch, StoreEvent, run_in};

/// Where the files of the add-on are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Folder,
    Copy,
    Changes,
    File,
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
    /// The folders to choose from, once the library is there, with their ids.
    folders: Option<(Entity<ChoiceList>, Vec<CollectionId>)>,
    /// What the review is, or was last, asked about.
    from: Option<PackageSource>,
    /// The profile that was open when this was started.
    into: Option<ProfileId>,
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
    _picking: Option<Task<()>>,
    _library: Option<Subscription>,
    /// To the list of folders, and later to that of profiles.
    _chosen: Option<Subscription>,
    /// Always on the one button that is there in every step, so that the focus
    /// is never lost with a button that goes away.
    primary: FocusHandle,
    _name_changed: Subscription,
}

impl ImportAddonDialog {
    /// For a file that was opened; `item` is the folder where that is known.
    pub fn opened(file: PathBuf, item: Option<CollectionId>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut dialog = Self::build(Some(file.clone()), item, None, window, cx);
        dialog.from = Some(PackageSource::File(file));
        if item.is_some() {
            dialog.review(window, cx);
            return dialog;
        }
        dialog.ask_folder = true;
        dialog.offer_folders(window, cx);
        // The file may have started the app, before the library was read.
        let store = crate::app::store(cx);
        dialog._library = Some(cx.subscribe_in(&store, window, |dialog, _, event: &StoreEvent, window, cx| {
            if matches!(event, StoreEvent::Library) && dialog.item.is_none() {
                dialog.offer_folders(window, cx);
            }
        }));
        dialog
    }

    /// Lists the folders to choose from. With only one there is nothing to ask.
    fn offer_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(items) = crate::app::store(cx).read(cx).library().ready().cloned() else { return };
        cx.notify();
        if let [only] = items.as_slice() {
            self.ask_folder = false;
            return self.choose_folder(only.id, window, cx);
        }
        let choices = items.iter().map(|item| Choice::new(item.name.clone())).collect();
        let ids = items.iter().map(|item| item.id).collect();
        let list = cx.new(|cx| ChoiceList::new("Folders", choices, window, cx));
        self._chosen = Some(cx.subscribe_in(&list, window, |dialog, _, chosen: &Chosen, window, cx| {
            let id = dialog.folders.as_ref().and_then(|(_, ids)| ids.get(chosen.0).copied());
            if let Some(id) = id {
                dialog.choose_folder(id, window, cx);
            }
        }));
        list.read(cx).focus_handle(cx).focus(window, cx);
        self.folders = Some((list, ids));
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
        let name = cx.new(|cx| InputState::new(window, cx));
        let _name_changed = cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            opened,
            item,
            ask_folder: false,
            folders: None,
            from: None,
            into,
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
            _picking: None,
            _library: None,
            _chosen: None,
            primary: cx.focus_handle(),
            _name_changed,
        }
    }

    /// The folder for an opened file that does not say which one it is for.
    fn choose_folder(&mut self, item: CollectionId, window: &mut Window, cx: &mut Context<Self>) {
        self.item = Some(item);
        self.review(window, cx);
    }

    /// Where the files are was chosen: they are looked at right away.
    fn take(&mut self, source: Source, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.from = match (source, path) {
            (Source::Changes, _) => Some(PackageSource::CurrentChanges),
            (Source::Folder, Some(path)) => Some(PackageSource::Folder(path)),
            (Source::Copy, Some(path)) => Some(PackageSource::ModifiedCopy(path)),
            (Source::File, Some(path)) => Some(PackageSource::File(path)),
            (_, None) => None,
        };
        self.review(window, cx);
    }

    fn browse(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        let what = match source {
            Source::File => Pick::File("Add-on", &["udmaddon"]),
            _ => Pick::Folder,
        };
        self._picking = Some(pick(what, None, window, cx, move |dialog, path, window, cx| {
            dialog.take(source, Some(path), window, cx)
        }));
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
        self.rest(window, cx);
        cx.notify();
    }

    /// Puts the focus where this step begins.
    fn rest(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.starting_focus(cx).focus(window, cx);
    }

    fn starting_focus(&self, cx: &App) -> FocusHandle {
        let list = match (&self.stage, &self.after) {
            (Stage::Choosing, _) if self.ask_folder => self.folders.as_ref().map(|(list, _)| list),
            (_, After::Choosing { list, .. }) => Some(list),
            _ => None,
        };
        list.map_or_else(|| self.primary.clone(), |list| list.read(cx).focus_handle(cx))
    }

    /// Asks what the add-on would consist of. Nothing is stored.
    fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(from), Some(item)) = (self.from.clone(), self.item) else { return };
        self.stage = Stage::Reading;
        self.failure = None;
        self.watch = None;
        self.primary.focus(window, cx);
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
                        let expected = Expected { done: Some(done), retry: true, on_page: false };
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
