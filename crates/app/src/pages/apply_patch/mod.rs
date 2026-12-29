//! The *Apply a patch* tab: the patch and the folder it changes, one sentence
//! about what happens, and *Apply*.

#[cfg(test)]
mod tests;
mod view;

use std::path::{Path, PathBuf};

use gpui_kit::*;
use udm_api::{Backend, Failure, JobId, PatchInfo, UpdateSource};

use crate::flows::change::{Change, Host};
use crate::flows::pick::{Pick, pick};
use crate::nav::{self, Dialog, Place};
use crate::store::run_in;

/// A folder of the library.
#[derive(Clone)]
struct Known {
    name: SharedString,
    path: PathBuf,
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
        let library = backend
            .library()?
            .into_iter()
            .map(|item| {
                let fits = info.matches.contains(&item.id);
                Known { name: item.name.into(), path: item.path, fits }
            })
            .collect();
        Ok(Self { info, signer, library })
    }

    fn fitting(&self) -> impl Iterator<Item = &Known> {
        self.library.iter().filter(|folder| folder.fits)
    }
}

/// What to say about a signature that is no reason to feel safe.
fn caution(signer: &Signer) -> Option<(SharedString, SharedString)> {
    let title = match signer {
        Signer::Known(_) => return None,
        Signer::Stranger => "Signed by someone you don't know",
        Signer::Nobody => "Nobody has signed this patch",
    };
    Some((title.into(), "Nothing in it is ever run. Apply only patches you trust.".into()))
}

enum Patch {
    None,
    Reading,
    Opened(Box<Opened>),
    Failed(Failure),
}

pub struct ApplyPatchPage {
    file: Option<PathBuf>,
    patch: Patch,
    folder: Option<PathBuf>,
    /// The folder was chosen by hand, so another patch does not replace it.
    chosen: bool,
    /// What the change would do, once there is a patch and a folder.
    change: Option<Entity<Change>>,
    /// The patch had to be chosen here first.
    began_empty: bool,
    width: Option<Pixels>,
    scroll: ScrollHandle,
    /// The page itself, while no control is the next thing to do.
    resting: FocusHandle,
    choose_patch: FocusHandle,
    choose_folder: FocusHandle,
    _reading: Option<Task<()>>,
    _picking: Option<Task<()>>,
    _change_events: Option<Subscription>,
}

impl ApplyPatchPage {
    pub fn new(file: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            file: None,
            patch: Patch::None,
            folder: None,
            chosen: false,
            change: None,
            began_empty: file.is_none(),
            width: None,
            scroll: ScrollHandle::new(),
            resting: cx.focus_handle(),
            choose_patch: cx.focus_handle(),
            choose_folder: cx.focus_handle(),
            _reading: None,
            _picking: None,
            _change_events: None,
        };
        if let Some(file) = file {
            page.open(file, window, cx);
        }
        page
    }

    /// What should have the focus when the tab is shown: the first thing still
    /// to do.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let next = || self.change.as_ref().and_then(|change| change.read(cx).next_focus(cx));
        match (&self.file, &self.folder) {
            (None, _) => self.choose_patch.clone(),
            (_, None) => self.choose_folder.clone(),
            _ => next().unwrap_or_else(|| self.resting.clone()),
        }
        .focus(window, cx);
    }

    fn busy(&self, cx: &App) -> bool {
        self.change.as_ref().is_some_and(|change| change.read(cx).is_running() && !self.finished(cx))
    }

    fn finished(&self, cx: &App) -> bool {
        self.change.as_ref().is_some_and(|change| change.read(cx).is_over(cx))
    }

    /// The job that is shown here.
    pub fn job(&self, cx: &App) -> Option<JobId> {
        self.change.as_ref()?.read(cx).job(cx)
    }

    /// Another patch than the one the tab was opened for, or none.
    fn change_file(&mut self, file: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        nav::page_shows(cx.entity_id(), Place::ApplyPatch { file: file.clone(), folder: None }, window, cx);
        match file {
            Some(file) => self.open(file, window, cx),
            None => {
                (self.file, self.patch, self._reading) = (None, Patch::None, None);
                self.began_empty = true;
                let kept = self.folder.take().filter(|_| self.chosen);
                self.set_folder(kept, window, cx);
            }
        }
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
                    Err(failure) => {
                        page.patch = Patch::Failed(failure);
                        page.file = None;
                    }
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Compares again whenever the pair changes.
    fn set_folder(&mut self, folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.folder = folder;
        self.change = None;
        self._change_events = None;
        if let (Patch::Opened(opened), Some(file), Some(folder)) = (&self.patch, &self.file, &self.folder) {
            let source = UpdateSource::Patch { file: file.clone(), folder: folder.clone() };
            let caution = caution(&opened.signer);
            let change = cx.new(|cx| {
                let mut change = Change::new(source, Host::Page, window, cx);
                change.set_caution(caution);
                change
            });
            self._change_events = Some(cx.observe_in(&change, window, |page, change, window, cx| {
                // Enter goes on, as long as nothing else has been picked up.
                let waiting = [&page.resting, &page.choose_patch, &page.choose_folder];
                if waiting.iter().any(|handle| handle.is_focused(window))
                    && let Some(next) = change.read(cx).next_focus(cx)
                {
                    next.focus(window, cx);
                }
                cx.notify();
            }));
            self.change = Some(change);
        }
        cx.notify();
    }

    /// A folder chosen by hand, or none again.
    fn choose_folder_path(&mut self, folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen = folder.is_some();
        self.set_folder(folder, window, cx);
    }

    fn remove_patch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_file(None, window, cx);
        self.focus(window, cx);
    }

    /// Files and folders dropped on one side, or anywhere on the page. Returns
    /// whether they were taken.
    fn take(&mut self, on_side: bool, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(first) = paths.first() else { return false };
        if self.busy(cx) {
            return false;
        }
        let ending = first.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
        match ending.as_deref() {
            Some("udmpatch") => self.change_file(Some(first.clone()), window, cx),
            Some("udmaddon") => {
                if on_side {
                    nav::open_dialog(Dialog::ImportAddon { file: first.clone(), item: None }, window, cx);
                }
                return on_side;
            }
            _ => self.choose_folder_path(Some(first.clone()), window, cx),
        }
        self.focus(window, cx);
        true
    }

    fn browse_patch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let what = Pick::File("Patch", &["udmpatch"]);
        self._picking = Some(pick(what, None, window, cx, |page, path, window, cx| {
            page.change_file(Some(path), window, cx);
            page.focus(window, cx);
        }));
    }

    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._picking = Some(pick(Pick::Folder, None, window, cx, |page, path, window, cx| {
            page.choose_folder_path(Some(path), window, cx);
            page.focus(window, cx);
        }));
    }
}
