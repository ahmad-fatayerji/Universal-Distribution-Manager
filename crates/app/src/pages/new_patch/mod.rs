//! The *New patch* tab: the old version, the new one, and one button. The work and
//! its result stay on the same page.

mod model;
mod picker;
mod send;
#[cfg(test)]
mod tests;
mod view;

use std::path::{Path, PathBuf};

use gpui_kit::component::input::{InputState, TextareaState};
use gpui_kit::*;
use udm_api::{
    Backend, BuildId, CollectionId, CreatePatch, Failure, JobId, JobOutcome, LibraryItem, PatchBase, PatchTarget,
    Preset, Relationship, VersionInfo,
};

use self::model::{file_name, free_file, free_path, version_line, with_extension};
use self::picker::Picker;
use crate::flows::pick::{Pick, pick};
use crate::flows::request::JobRequest;
use crate::flows::run::{Expected, JobRun, RunEvent};
use crate::nav::{self, Dialog, PatchSides};
use crate::pages::item::version_before;
use crate::pages::sides::file_title;
use crate::store::{Loadable, Loaded, StoreEvent, run_in};

/// Where the last patch was saved, offered for the next one.
#[derive(Default)]
pub struct LastPatchFolder(pub Option<PathBuf>);

impl Global for LastPatchFolder {}

/// A library folder and what can be taken from it.
pub struct Folder {
    id: CollectionId,
    name: String,
    path: PathBuf,
    versions: Vec<VersionInfo>,
}

fn folders(backend: &dyn Backend) -> udm_api::Result<Vec<Folder>> {
    let folder = |item: LibraryItem| {
        // One folder that cannot be read does not take the others away.
        let versions = backend.versions(item.id).unwrap_or_default();
        Folder { id: item.id, name: item.name, path: item.path, versions }
    };
    Ok(backend.library()?.into_iter().map(folder).collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    From,
    To,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    Folder(PathBuf),
    Version {
        item: CollectionId,
        build: BuildId,
    },
    /// A version information file, which only the old side can be.
    List(PathBuf),
}

struct Side {
    source: Source,
    /// Why a folder cannot be used, once the engine has looked.
    problem: Option<SharedString>,
    _looking: Option<Task<()>>,
}

/// The file the user chose in the system's dialog.
struct SavedAs {
    file: PathBuf,
    /// The chosen name was taken, so the file got a number.
    numbered: bool,
    _looking: Option<Task<()>>,
}

enum Stage {
    Form,
    Starting,
    Working(Entity<JobRun>),
}

pub struct NewPatchPage {
    library: Entity<Loaded<Vec<Folder>>>,
    from: Option<Side>,
    to: Option<Side>,
    /// Which of [`PRESETS`], once it was touched here. The settings say until then.
    preset: Option<usize>,
    /// The fields that hardly anybody needs are shown.
    options: bool,
    name: Entity<InputState>,
    notes: Entity<TextareaState>,
    saved_as: Option<SavedAs>,
    /// The folder of that file, which stays when the sides change.
    save_in: Option<PathBuf>,
    stage: Stage,
    failure: Option<Failure>,
    request: Option<JobRequest>,
    /// Something had to be chosen here first.
    began_empty: bool,
    picker: Option<Picker>,
    width: Option<Pixels>,
    scroll: ScrollHandle,
    /// The page itself, while no control is the next thing to do.
    resting: FocusHandle,
    choose_from: FocusHandle,
    choose_to: FocusHandle,
    primary: FocusHandle,
    _checking: Option<Task<()>>,
    _task: Option<Task<()>>,
    _picking: Option<Task<()>>,
    _run_events: Option<Subscription>,
    _subscriptions: [Subscription; 3],
}

/// *Speed or size*, here and in the settings.
pub const PRESETS: [(Preset, &str); 3] =
    [(Preset::Fast, "Fast"), (Preset::Balanced, "Balanced"), (Preset::MaximumSavings, "Smallest")];

impl NewPatchPage {
    pub fn new(sides: PatchSides, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let library = Loaded::new(cx, folders, |event| matches!(event, StoreEvent::Library));
        let _subscriptions = [
            cx.observe(&library, |_, _, cx| cx.notify()),
            cx.observe_global_in::<LastPatchFolder>(window, |_, _, cx| cx.notify()),
            cx.subscribe(&crate::app::store(cx), |_, _, event, cx| {
                if matches!(event, StoreEvent::Settings) {
                    cx.notify();
                }
            }),
        ];
        let mut page = Self {
            library,
            from: None,
            to: None,
            preset: None,
            options: false,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("For example: December Update")),
            notes: cx.new(|cx| TextareaState::new(window, cx).rows(3).placeholder("What changed")),
            saved_as: None,
            save_in: None,
            stage: Stage::Form,
            failure: None,
            request: None,
            began_empty: sides.from.is_none() || sides.to.is_none(),
            picker: None,
            width: None,
            scroll: ScrollHandle::new(),
            resting: cx.focus_handle(),
            choose_from: cx.focus_handle(),
            choose_to: cx.focus_handle(),
            primary: cx.focus_handle(),
            _checking: None,
            _task: None,
            _picking: None,
            _run_events: None,
            _subscriptions,
        };
        let from = sides.from.map(|base| match base {
            PatchBase::OldFolder(path) => Source::Folder(path),
            PatchBase::FileList(path) => Source::List(path),
            PatchBase::KnownVersion { item, build } => Source::Version { item, build },
        });
        let to = sides.to.map(|target| match target {
            PatchTarget::Folder(path) => Source::Folder(path),
            PatchTarget::KnownVersion { item, build } => Source::Version { item, build },
        });
        for (which, source) in [(Which::From, from), (Which::To, to)] {
            if let Some(source) = source {
                page.set(which, source, window, cx);
            }
        }
        page.check_last_folder(window, cx);
        page
    }

    /// A folder that is gone, as on a drive that was unplugged, is not offered.
    fn check_last_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = cx.try_global::<LastPatchFolder>().and_then(|last| last.0.clone()) else { return };
        let checked = last.clone();
        self._checking = Some(run_in(
            window,
            cx,
            move |backend| backend.inspect_path(&checked),
            move |_, found, _, cx| {
                let gone = found.map_or(true, |found| found.is_file);
                if gone && cx.global::<LastPatchFolder>().0.as_ref() == Some(&last) {
                    cx.set_global(LastPatchFolder(None));
                }
            },
        ));
    }

    /// What should have the focus when the tab is shown: the first thing still
    /// to do. A button that is off or gone cannot hold it, and without the focus
    /// no shortcut works.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.stage, &self.from, &self.to) {
            (Stage::Form, None, _) => &self.choose_from,
            (Stage::Form, _, None) => &self.choose_to,
            (Stage::Form, ..) if self.ready() => &self.primary,
            (Stage::Working(run), ..) if !run.read(cx).is_active() => &self.primary,
            _ => &self.resting,
        }
        .focus(window, cx);
    }

    /// The job that is shown here.
    pub fn job(&self, cx: &App) -> Option<JobId> {
        let Stage::Working(run) = &self.stage else { return None };
        run.read(cx).job().map(|job| job.id)
    }

    fn side(&mut self, which: Which) -> &mut Option<Side> {
        match which {
            Which::From => &mut self.from,
            Which::To => &mut self.to,
        }
    }

    fn set(&mut self, which: Which, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        let looking = match &source {
            Source::Folder(path) => {
                let (path, looked_at) = (path.clone(), path.clone());
                Some(run_in(
                    window,
                    cx,
                    move |backend| backend.inspect_path(&path),
                    move |page, found, _, cx| {
                        let problem = match found {
                            Err(failure) => Some(crate::ui::advice(&failure)),
                            Ok(found) if found.is_file => Some("This is a file. Choose a folder.".into()),
                            Ok(found) if found.is_empty => Some("There is nothing in it.".into()),
                            Ok(_) => None,
                        };
                        let side = page.side(which).as_mut();
                        if let Some(side) = side.filter(|side| side.source == Source::Folder(looked_at.clone())) {
                            side.problem = problem;
                            cx.notify();
                        }
                    },
                ))
            }
            _ => None,
        };
        *self.side(which) = Some(Side { source, problem: None, _looking: looking });
        self.saved_as = None;
        self.failure = None;
        cx.notify();
    }

    fn remove(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        *self.side(which) = None;
        self.began_empty = true;
        self.saved_as = None;
        self.focus(window, cx);
        cx.notify();
    }

    fn swap(&mut self, cx: &mut Context<Self>) {
        if !self.can_swap() {
            return;
        }
        std::mem::swap(&mut self.from, &mut self.to);
        self.saved_as = None;
        cx.notify();
    }

    /// A version information file describes only what is there before.
    fn can_swap(&self) -> bool {
        !matches!(&self.from, Some(Side { source: Source::List(_), .. }))
    }

    /// Files and folders dropped on one side, or anywhere on the page. Returns
    /// whether they were something to make a patch of.
    fn take(&mut self, on: Option<Which>, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) -> bool {
        let over = match &self.stage {
            Stage::Form => None,
            Stage::Working(run) if !run.read(cx).is_active() => Some(run.read(cx).has_succeeded()),
            _ => return false,
        };
        let ending = |path: &Path| path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
        let Some(first) = paths.first() else { return false };
        match ending(first).as_deref() {
            // Meant for the other pages: they open as from anywhere else.
            Some("udmpatch") => {
                if on.is_some() {
                    nav::apply_patch(Some(first.clone()), window, cx);
                }
                return on.is_some();
            }
            Some("udmaddon") => {
                if on.is_some() {
                    nav::open_dialog(Dialog::ImportAddon { file: first.clone(), item: None }, window, cx);
                }
                return on.is_some();
            }
            _ => {}
        }
        // What was made is done with; what did not work can be changed.
        match over {
            Some(true) => self.start_over(window, cx),
            Some(false) => self.stage = Stage::Form,
            None => {}
        }
        match paths {
            _ if ending(first).as_deref() == Some("udmlist") => {
                self.set(Which::From, Source::List(first.clone()), window, cx);
            }
            [from, to, ..] => {
                self.set(Which::From, Source::Folder(from.clone()), window, cx);
                self.set(Which::To, Source::Folder(to.clone()), window, cx);
            }
            _ => {
                let which = on.unwrap_or(if self.from.is_none() { Which::From } else { Which::To });
                self.set(which, Source::Folder(first.clone()), window, cx);
            }
        }
        self.focus(window, cx);
        true
    }

    fn browse(&mut self, which: Which, list: bool, window: &mut Window, cx: &mut Context<Self>) {
        let what = match list {
            true => Pick::File("Version information", &["udmlist"]),
            false => Pick::Folder,
        };
        self._picking = Some(pick(what, None, window, cx, move |page, path, window, cx| {
            let source = if list { Source::List(path) } else { Source::Folder(path) };
            page.set(which, source, window, cx);
            page.focus(window, cx);
        }));
    }

    fn version<'a>(&self, item: CollectionId, build: BuildId, cx: &'a App) -> Option<(&'a Folder, &'a VersionInfo)> {
        let folder = self.library.read(cx).ready()?.iter().find(|folder| folder.id == item)?;
        Some((folder, folder.versions.iter().find(|version| version.build == build)?))
    }

    /// The other side of a version that was just picked, where the choice is as
    /// good as made: from an older version to the installed one, or from the one
    /// before to the installed one. Nothing is guessed about an unknown order.
    fn complete(&mut self, which: Which, picked: &Source, window: &mut Window, cx: &mut Context<Self>) {
        let Source::Version { item, build } = *picked else { return };
        let other = {
            let Some((folder, version)) = self.version(item, build, cx) else { return };
            match which {
                Which::From if self.to.is_none() && matches!(version.relationship, Relationship::Older(_)) => {
                    folder.versions.iter().find(|version| version.is_current)
                }
                Which::To if self.from.is_none() && version.is_current => version_before(&folder.versions),
                _ => None,
            }
            .map(|version| version.build)
        };
        if let Some(build) = other {
            let side = if which == Which::From { Which::To } else { Which::From };
            self.set(side, Source::Version { item, build }, window, cx);
        }
    }

    /// What a side is called, and the muted line under that.
    fn words(&self, source: &Source, cx: &App) -> (String, String) {
        match source {
            Source::Folder(path) => (file_title(path), path.display().to_string()),
            Source::List(path) => (file_title(path), "Version information file".into()),
            Source::Version { item, build } => match self.version(*item, *build, cx) {
                Some((folder, version)) => {
                    (version.title().into(), version_line(&folder.name, version, &folder.versions))
                }
                None => match self.library.read(cx).value() {
                    Loadable::Loading => ("A version".into(), "Loading…".into()),
                    _ => ("A version".into(), "It could not be read".into()),
                },
            },
        }
    }

    /// The two sides have the same thing in them.
    fn identical(&self) -> bool {
        matches!((&self.from, &self.to), (Some(from), Some(to)) if from.source == to.source)
    }

    fn ready(&self) -> bool {
        let usable = |side: &Option<Side>| side.as_ref().is_some_and(|side| side.problem.is_none());
        usable(&self.from) && usable(&self.to) && !self.identical()
    }

    /// Which of [`PRESETS`] is chosen.
    fn preset(&self, cx: &App) -> usize {
        self.preset.unwrap_or_else(|| {
            let settings = crate::app::store(cx).read(cx).settings();
            let usual = settings.ready().map_or_else(Preset::default, |settings| settings.preset);
            PRESETS.iter().position(|(preset, _)| *preset == usual).unwrap_or(1)
        })
    }

    /// The suggested name of the file.
    fn suggested_name(&self, cx: &App) -> String {
        let Some(to) = &self.to else { return file_name("Patch", None) };
        let typed = self.name.read(cx).value().trim().to_string();
        let (name, version) = match &to.source {
            Source::Version { item, build } => match self.version(*item, *build, cx) {
                Some((folder, version)) => (folder.name.clone(), version.title.clone()),
                None => ("Patch".into(), None),
            },
            Source::Folder(path) | Source::List(path) => (file_title(path), None),
        };
        file_name(&name, Some(typed.as_str()).filter(|typed| !typed.is_empty()).or(version.as_deref()))
    }

    /// Where it was asked for, else next to the last patch, else next to the new
    /// folder.
    fn output_folder(&self, cx: &App) -> PathBuf {
        let last = || cx.try_global::<LastPatchFolder>().and_then(|last| last.0.clone());
        if let Some(folder) = self.save_in.clone().or_else(last) {
            return folder;
        }
        let new = self.to.as_ref().and_then(|to| match &to.source {
            Source::Folder(path) => Some(path.clone()),
            Source::Version { item, build } => self.version(*item, *build, cx).map(|(folder, _)| folder.path.clone()),
            Source::List(_) => None,
        });
        new.and_then(|path| path.parent().map(Path::to_path_buf)).unwrap_or_else(|| {
            let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
            home.join("Documents")
        })
    }

    fn change_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let what = Pick::Save("Patch", &["udmpatch"], self.suggested_name(cx));
        let folder = self.output_folder(cx);
        self._picking =
            Some(pick(what, Some(&folder), window, cx, |page, path, window, cx| page.save_as(&path, window, cx)));
    }

    pub(crate) fn save_as(&mut self, chosen: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let file = with_extension(chosen);
        self.save_in = file.parent().map(Path::to_path_buf);
        let wanted = file.clone();
        let looking = run_in(
            window,
            cx,
            move |_| Ok(free_file(&wanted)),
            |page, free, _, cx| {
                if let (Some(saved), Ok(free)) = (&mut page.saved_as, free) {
                    saved.numbered = saved.file != free;
                    saved.file = free;
                    cx.notify();
                }
            },
        );
        self.saved_as = Some(SavedAs { file, numbered: false, _looking: Some(looking) });
        cx.notify();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() || matches!(self.stage, Stage::Starting) {
            return;
        }
        let (Some(from), Some(to)) = (&self.from, &self.to) else { return };
        let base = match from.source.clone() {
            Source::Folder(path) => PatchBase::OldFolder(path),
            Source::List(path) => PatchBase::FileList(path),
            Source::Version { item, build } => PatchBase::KnownVersion { item, build },
        };
        let new = match to.source.clone() {
            Source::Folder(path) => PatchTarget::Folder(path),
            Source::Version { item, build } => PatchTarget::KnownVersion { item, build },
            Source::List(_) => return,
        };
        let label = Some(self.name.read(cx).value().trim().to_string()).filter(|label| !label.is_empty());
        let notes = self.notes.read(cx).value().trim().to_string();
        let (preset, _) = PRESETS[self.preset(cx).min(PRESETS.len() - 1)];
        let chosen = self.saved_as.as_ref().map(|saved| saved.file.clone());
        let (folder, name) = (self.output_folder(cx), self.suggested_name(cx));
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self.stage = Stage::Starting;
        self.failure = None;
        self._task = Some(run_in(
            window,
            cx,
            move |backend| {
                let output = chosen.map_or_else(|| free_path(&folder, &name), |chosen| free_file(&chosen));
                let into = output.parent().map(Path::to_path_buf);
                let job = backend.create_patch(CreatePatch { new, base, output, preset, label, notes })?;
                Ok((ticket.started(backend, job), into))
            },
            |page, started, window, cx| {
                match started {
                    Ok((job, into)) => {
                        if let Some(request) = page.request.take() {
                            request.settle();
                        }
                        cx.set_global(LastPatchFolder(into));
                        let expected = Expected { done: None, retry: true, on_page: true };
                        let run = cx.new(|cx| JobRun::new(job, expected, window, cx));
                        page._run_events = Some(cx.subscribe_in(&run, window, Self::on_run));
                        page.stage = Stage::Working(run);
                    }
                    Err(failure) => {
                        page.request = None;
                        page.stage = Stage::Form;
                        page.failure = Some(failure);
                    }
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn on_run(&mut self, run: &Entity<JobRun>, event: &RunEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            RunEvent::State => {
                if matches!(run.read(cx).outcome(), Some(JobOutcome::PatchCreated(_))) {
                    self.scroll.set_offset(Point::default());
                }
                // On to what comes next, unless something else was picked up.
                if self.resting.is_focused(window) {
                    self.focus(window, cx);
                }
                cx.notify();
            }
            RunEvent::Retry => {
                self.stage = Stage::Form;
                self.create(window, cx);
            }
        }
    }

    /// Back to the form, as it was filled in.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stage = Stage::Form;
        self.focus(window, cx);
        cx.notify();
    }

    fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.from, self.to, self.saved_as, self.failure) = (None, None, None, None);
        (self.options, self.began_empty) = (false, true);
        self.name.update(cx, |name, cx| name.set_value("", window, cx));
        self.notes.update(cx, |notes, cx| notes.set_value("", window, cx));
        self.back(window, cx);
    }
}
