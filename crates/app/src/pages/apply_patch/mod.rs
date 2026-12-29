//! The apply page: the folder at the left, the patch at the right, and one
//! sentence about what happens. The work is sewn on the same page.

#[cfg(test)]
mod tests;
mod view;

use std::path::{Path, PathBuf};

use gpui_kit::*;
use udm_api::{
    Backend, BuildId, CollectionId, Failure, JobId, JobInfo, JobState, PatchInfo, UpdatePreview, UpdateSource,
};

use crate::flows::change::model::{Choices, can_choose_history};
use crate::flows::change::{Change, Host, Started, State};
use crate::flows::pick::{Pick, pick};
use crate::nav::{self, Dialog, Place};
use crate::store::{JobWatch, perform, run_in};

/// A folder of the library.
#[derive(Clone)]
struct Known {
    name: SharedString,
    path: PathBuf,
    /// What it holds now.
    version: Option<SharedString>,
    fits: bool,
}

/// Who signed a patch, in the words of this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Signer {
    /// A friend or a member of a group.
    Known(String),
    Stranger,
    Nobody,
}

struct Opened {
    info: PatchInfo,
    signer: Signer,
    /// What the version it starts from is called, if that is known here.
    from: Option<SharedString>,
    library: Vec<Known>,
}

impl Opened {
    /// Reads everything in one go, so that it does not depend on what the rest
    /// of the app has loaded: a patch can be the first thing that is opened.
    fn read(backend: &dyn Backend, file: &Path) -> udm_api::Result<Self> {
        let info = backend.inspect_patch(file)?;
        let signer = match &info.publisher {
            None => Signer::Nobody,
            Some(publisher) if publisher.name.is_empty() => Signer::Stranger,
            Some(publisher) => Signer::Known(publisher.name.clone()),
        };
        let items = backend.library()?;
        let called = |id: CollectionId, build: BuildId| {
            let versions = backend.versions(id).unwrap_or_default();
            versions.into_iter().find(|version| version.build == build)?.title
        };
        let from = items.iter().find_map(|item| called(item.id, info.from_build)).map(Into::into);
        let folder = |item: udm_api::LibraryItem| Known {
            fits: info.matches.contains(&item.id),
            version: item.version.and_then(|version| version.title).map(Into::into),
            name: item.name.into(),
            path: item.path,
        };
        let mut library: Vec<_> = items.into_iter().map(folder).collect();
        // Those that it fits come first.
        library.sort_by_key(|folder| !folder.fits);
        Ok(Self { info, signer, from, library })
    }

    fn fitting(&self) -> impl Iterator<Item = &Known> {
        self.library.iter().filter(|folder| folder.fits)
    }
}

enum Patch {
    None,
    Reading,
    Opened(Box<Opened>),
    Failed(Failure),
}

/// The change as it was decided, for what is said about it afterwards.
struct Work {
    watch: JobWatch,
    preview: UpdatePreview,
    /// What was there before stays on this PC.
    kept: bool,
}

pub struct ApplyPatchPage {
    file: Option<PathBuf>,
    patch: Patch,
    folder: Option<PathBuf>,
    /// The folder was chosen by hand, so another patch does not replace it.
    chosen: bool,
    /// What the change would do, once there is a patch and a folder.
    change: Option<Entity<Change>>,
    work: Option<Work>,
    /// How the last attempt ended, until something is changed.
    ended: Option<&'static str>,
    /// The menu of the folder is open.
    open: bool,
    /// The page itself, where `Enter` presses the main button.
    resting: FocusHandle,
    _reading: Option<Task<()>>,
    _picking: Option<Task<()>>,
    _change: Option<[Subscription; 2]>,
}

/// What stands on the page.
enum Stage {
    /// No patch, no folder, or neither.
    Choosing,
    Comparing,
    Failed(Failure),
    Ready(Box<UpdatePreview>, Choices),
    Working(Box<JobInfo>),
    Done(Box<JobInfo>),
}

impl ApplyPatchPage {
    pub fn new(file: Option<PathBuf>, folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            file: None,
            patch: Patch::None,
            chosen: folder.is_some(),
            folder,
            change: None,
            work: None,
            ended: None,
            open: false,
            resting: cx.focus_handle(),
            _reading: None,
            _picking: None,
            _change: None,
        };
        if let Some(file) = file {
            page.open(file, window, cx);
        }
        page
    }

    /// The page itself has the focus: `Enter` does what comes next, and `Tab` goes
    /// to what stands on it.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.resting.focus(window, cx);
    }

    /// The job that is shown here.
    pub fn job(&self, _: &App) -> Option<JobId> {
        self.work.as_ref().map(|work| work.watch.id())
    }

    fn stage(&self, cx: &App) -> Stage {
        let job = self.job(cx).and_then(|id| crate::app::store(cx).read(cx).job(id));
        match job {
            Some(job) if job.state.is_active() => return Stage::Working(Box::new(job.clone())),
            Some(job) if matches!(job.state, JobState::Completed(_)) => return Stage::Done(Box::new(job.clone())),
            Some(JobInfo { state: JobState::Failed(failure), .. }) => return Stage::Failed(failure.clone()),
            _ => {}
        }
        let Some(change) = &self.change else { return Stage::Choosing };
        let change = change.read(cx);
        match (change.refused(), change.state()) {
            (Some(failure), _) => Stage::Failed(failure.clone()),
            (_, State::Comparing) => Stage::Comparing,
            (_, State::Failed(failure)) => Stage::Failed(failure.clone()),
            (_, State::Ready(preview, choices)) => Stage::Ready(Box::new(preview.clone()), choices),
        }
    }

    fn opened(&self) -> Option<&Opened> {
        match &self.patch {
            Patch::Opened(opened) => Some(opened),
            _ => None,
        }
    }

    fn known(&self) -> Option<&Known> {
        let path = self.folder.as_ref()?;
        self.opened()?.library.iter().find(|folder| folder.path == *path)
    }

    /// The page shows another patch than the one it was opened for.
    fn change_file(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let place = Place::ApplyPatch { file: Some(file.clone()), folder: None };
        nav::page_shows(cx.entity_id(), place, window, cx);
        self.open(file, window, cx);
    }

    fn open(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.file = Some(file.clone());
        self.patch = Patch::Reading;
        let kept = self.folder.take().filter(|_| self.chosen);
        self.set_folder(kept, window, cx);
        self._reading = Some(run_in(
            window,
            cx,
            move |backend| Opened::read(backend, &file),
            |page, opened, window, cx| {
                match opened {
                    Ok(opened) => {
                        // With exactly one folder that fits there is nothing to ask.
                        let mut fitting = opened.fitting();
                        let only = match (fitting.next(), fitting.next()) {
                            (Some(folder), None) => Some(folder.path.clone()),
                            _ => None,
                        };
                        drop(fitting);
                        let only = page.folder.clone().or(only);
                        page.patch = Patch::Opened(Box::new(opened));
                        page.set_folder(only, window, cx);
                    }
                    Err(failure) => page.patch = Patch::Failed(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Compares again whenever the pair changes.
    fn set_folder(&mut self, folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.folder = folder;
        (self.change, self._change, self.work, self.ended) = (None, None, None, None);
        if let (Patch::Opened(_), Some(file), Some(folder)) = (&self.patch, &self.file, &self.folder) {
            let source = UpdateSource::Patch { file: file.clone(), folder: folder.clone() };
            let change = cx.new(|cx| Change::new(source, Host::Page, window, cx));
            self._change = Some([
                cx.observe(&change, |_, _, cx| cx.notify()),
                cx.subscribe_in(&change, window, |page, change, started: &Started, window, cx| {
                    page.started(change, started.0, window, cx);
                }),
            ]);
            self.change = Some(change);
        }
        cx.notify();
    }

    fn started(&mut self, change: &Entity<Change>, job: JobId, window: &mut Window, cx: &mut Context<Self>) {
        let State::Ready(preview, choices) = change.read(cx).state() else { return };
        let (preview, kept) = (preview.clone(), choices.keep_previous && can_choose_history(preview));
        let watch = JobWatch::new(job, window, cx, |page, job, window, cx| {
            if matches!(job.state, JobState::Cancelled) {
                page.compare_again(window, cx);
                page.ended = Some("Cancelled. Nothing was changed.");
            }
            if !job.state.is_active() && window.focused(cx).is_none() {
                page.resting.focus(window, cx);
            }
            cx.notify();
        });
        self.work = Some(Work { watch, preview, kept });
        self.ended = None;
        self.resting.focus(window, cx);
        cx.notify();
    }

    /// Looks at the same pair once more: what was compared is used up.
    fn compare_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The next attempt takes the place of the one that failed.
        if let Some(Stage::Failed(_)) = self.work.as_ref().map(|_| self.stage(cx))
            && let Some(failed) = self.job(cx)
        {
            perform(window, cx, None, move |backend| backend.dismiss_job(failed));
        }
        (self.work, self.ended) = (None, None);
        if let Some(change) = &self.change {
            change.update(cx, |change, cx| change.compare(window, cx));
        }
        cx.notify();
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(change) = &self.change {
            change.update(cx, |change, cx| change.install(window, cx));
        }
    }

    /// The decision, or everything there is to know about the change.
    fn decide(&mut self, unfolded: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(change) = self.change.clone() else { return };
        if unfolded {
            change.update(cx, |change, cx| change.unfold(cx));
        }
        nav::open_dialog(Dialog::Decide(change), window, cx);
    }

    fn keep(&mut self, keep: bool, cx: &mut Context<Self>) {
        self.ended = None;
        if let Some(change) = &self.change {
            change.update(cx, |change, cx| change.keep(keep, cx));
        }
    }

    fn choose_folder(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = true;
        self.set_folder(Some(folder), window, cx);
        self.focus(window, cx);
    }

    /// Files and folders dropped on a piece, or anywhere on the page. Returns
    /// whether they were taken.
    fn take(&mut self, on_piece: bool, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(first) = paths.first() else { return false };
        if matches!(self.stage(cx), Stage::Working(_)) {
            return false;
        }
        let ending = first.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
        match ending.as_deref() {
            Some("udmpatch") => self.change_file(first.clone(), window, cx),
            Some("udmaddon") => {
                if on_piece {
                    nav::open_dialog(Dialog::ImportAddon { file: first.clone(), item: None }, window, cx);
                }
                return on_piece;
            }
            _ => self.choose_folder(first.clone(), window, cx),
        }
        self.focus(window, cx);
        true
    }

    fn browse_patch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let what = Pick::File("Patch", &["udmpatch"]);
        self._picking = Some(pick(what, None, window, cx, |page, path, window, cx| {
            page.change_file(path, window, cx);
            page.focus(window, cx);
        }));
    }

    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._picking =
            Some(pick(Pick::Folder, None, window, cx, |page, path, window, cx| page.choose_folder(path, window, cx)));
    }
}
