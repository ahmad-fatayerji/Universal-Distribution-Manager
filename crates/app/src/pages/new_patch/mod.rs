//! The create page: which two versions, then where the patch goes. The work is
//! sewn on the same page, and its result stands there until the page is left.

mod model;
mod options;
mod picker;
#[cfg(test)]
mod tests;
mod view;

use std::path::{Path, PathBuf};

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::*;
use udm_api::{
    Audience, Backend, BuildId, CollectionId, CreatePatch, DeviceId, Failure, FriendVersion, JobId, JobInfo,
    JobOutcome, JobState, LibraryItem, OfferRequest, PatchBase, PatchEstimate, PatchSummary, PatchTarget, PeerRef,
    Preset, Relationship, VersionInfo,
};
use udm_core::version::MAX_NOTES_CHARS;

pub(crate) use self::model::{file_name, free_path};
use self::model::{file_title, free_file, with_extension};
use self::picker::Open;
use crate::flows::pick::{Pick, pick};
use crate::flows::request::JobRequest;
use crate::nav::{self, Dialog, OfferTo, PatchSides, Place};
use crate::pages::item::{files_here, list_here, version_before};
use crate::store::{JobWatch, Loaded, StoreEvent, perform_then, run, run_in};

/// Where patches are saved, unless something else is chosen.
fn patch_folder(cx: &App) -> Option<PathBuf> {
    crate::app::store(cx).read(cx).settings().ready()?.patch_folder.clone()
}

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
    Old,
    New,
}

impl Which {
    fn other(self) -> Self {
        match self {
            Self::Old => Self::New,
            Self::New => Self::Old,
        }
    }

    /// The files that are new must be here. Of the old version its list is enough.
    fn takes(self, version: &VersionInfo) -> bool {
        match self {
            Self::Old => list_here(version),
            Self::New => files_here(version),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    Folder(PathBuf),
    Version {
        item: CollectionId,
        build: BuildId,
    },
    /// A version file, which only the old side can be.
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

/// How large the patch will be, for the sides it was asked about.
struct Estimate {
    sides: (PatchBase, PatchTarget),
    found: Option<PatchEstimate>,
    asking: bool,
    _task: Task<()>,
}

/// What stands on the page.
enum Stage {
    Form,
    /// Asked for; the engine has not named the job yet.
    Starting,
    Working(Box<JobInfo>),
    Done(PatchSummary),
}

pub struct NewPatchPage {
    library: Entity<Loaded<Vec<Folder>>>,
    old: Option<Side>,
    new: Option<Side>,
    /// Nothing was chosen here so far, so what is certain can still be filled in.
    untouched: bool,
    /// The menu of a piece that is open.
    open: Option<Open>,
    /// Which of [`PRESETS`], once it was touched here. The settings say until then.
    preset: Option<usize>,
    name: Entity<InputState>,
    notes: Entity<TextareaState>,
    saved_as: Option<SavedAs>,
    /// The folder of that file, which stays when the sides change.
    save_in: Option<PathBuf>,
    /// The folder for patches could not be found, as on a drive that was
    /// unplugged, so it is not offered here.
    gone: Option<PathBuf>,
    estimate: Option<Estimate>,
    /// The versions that friends have of the folder of the new side.
    friends: (Option<CollectionId>, Vec<FriendVersion>),
    /// The patch that is being made, was made or could not be made.
    work: Option<JobWatch>,
    request: Option<JobRequest>,
    /// Why it could not be made.
    refused: Option<Failure>,
    /// The last one was cancelled, and nothing was changed here since.
    cancelled: bool,
    /// The engine found the same content on both sides.
    was_identical: bool,
    /// The page itself, where `Enter` presses the main button.
    resting: FocusHandle,
    _checking: Option<Task<()>>,
    _friends: Option<Task<()>>,
    _task: Option<Task<()>>,
    _picking: Option<Task<()>>,
    _subscriptions: [Subscription; 4],
}

/// *Speed or size*, here and in the settings.
pub const PRESETS: [(Preset, &str); 3] =
    [(Preset::Fast, "Fast"), (Preset::Balanced, "Balanced"), (Preset::MaximumSavings, "Smallest")];

/// The name of a version stands in a tab and on a piece.
const LONGEST_NAME: usize = 60;

/// As much of a text as a patch can hold, if that is not all of it.
fn fitting(text: &str, longest: usize) -> Option<String> {
    let allowed = |letter: &char| !letter.is_control() || matches!(letter, '\n' | '\r' | '\t');
    let fits: String = text.chars().filter(allowed).take(longest).collect();
    (fits != text).then_some(fits)
}

/// What each of them means, in the same words in both places.
pub fn preset_words(preset: Preset) -> &'static str {
    match preset {
        Preset::Fast => "Done sooner, the patch is larger.",
        Preset::Balanced => "Right for almost everything.",
        Preset::MaximumSavings => "Takes much longer, good for a slow connection.",
    }
}

impl NewPatchPage {
    pub fn new(sides: PatchSides, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let library = Loaded::new(cx, folders, |event| matches!(event, StoreEvent::Library));
        let name = cx.new(|cx| InputState::new(window, cx));
        let notes = cx.new(|cx| TextareaState::new(window, cx).rows(3).placeholder("Shown to whoever gets the patch"));
        let _subscriptions = [
            // No more than a patch can hold, which would otherwise be refused at the end.
            cx.subscribe_in(&name, window, |_, name, event: &InputEvent, window, cx| {
                if let (InputEvent::Change, Some(fits)) = (event, fitting(&name.read(cx).value(), LONGEST_NAME)) {
                    name.update(cx, |name, cx| name.set_value(fits, window, cx));
                }
            }),
            cx.subscribe_in(&notes, window, |_, notes, event: &InputEvent, window, cx| {
                if let (InputEvent::Change, Some(fits)) = (event, fitting(&notes.read(cx).value(), MAX_NOTES_CHARS)) {
                    notes.update(cx, |notes, cx| notes.set_value(fits, window, cx));
                }
            }),
            cx.observe_in(&library, window, |page, _, window, cx| {
                page.fill_in(window, cx);
                page.look_ahead(cx);
                cx.notify();
            }),
            cx.subscribe(&crate::app::store(cx), |page, _, event, cx| match event {
                StoreEvent::Settings => cx.notify(),
                StoreEvent::People => {
                    page.friends.0 = None;
                    page.look_at_friends(cx);
                    cx.notify();
                }
                _ => {}
            }),
        ];
        let mut page = Self {
            library,
            old: None,
            new: None,
            untouched: true,
            open: None,
            preset: None,
            name,
            notes,
            saved_as: None,
            save_in: None,
            gone: None,
            estimate: None,
            friends: (None, Vec::new()),
            work: None,
            request: None,
            refused: None,
            cancelled: false,
            was_identical: false,
            resting: cx.focus_handle(),
            _checking: None,
            _friends: None,
            _task: None,
            _picking: None,
            _subscriptions,
        };
        let old = sides.from.map(|base| match base {
            PatchBase::OldFolder(path) => Source::Folder(path),
            PatchBase::FileList(path) => Source::List(path),
            PatchBase::KnownVersion { item, build } => Source::Version { item, build },
        });
        let new = sides.to.map(|target| match target {
            PatchTarget::Folder(path) => Source::Folder(path),
            PatchTarget::KnownVersion { item, build } => Source::Version { item, build },
        });
        for (which, source) in [(Which::Old, old), (Which::New, new)] {
            if let Some(source) = source {
                page.put(which, source, window, cx);
            }
        }
        page.check_last_folder(window, cx);
        page
    }

    fn check_last_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = patch_folder(cx) else { return };
        let checked = last.clone();
        self._checking = Some(run_in(
            window,
            cx,
            move |backend| backend.inspect_path(&checked),
            move |page, found, _, cx| {
                page.gone = found.map_or(true, |found| found.is_file).then_some(last);
                cx.notify();
            },
        ));
    }

    /// The page itself has the focus: `Enter` then makes the patch, and `Tab` goes
    /// to what stands on it.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.resting.focus(window, cx);
    }

    /// Nothing was chosen here, so there is nothing to come back to.
    pub fn is_empty(&self) -> bool {
        self.old.is_none() && self.new.is_none() && self.work.is_none() && self.request.is_none()
    }

    /// The job that is shown here.
    pub fn job(&self, _: &App) -> Option<JobId> {
        self.work.as_ref().map(JobWatch::id)
    }

    fn followed<'a>(&self, cx: &'a App) -> Option<&'a JobInfo> {
        crate::app::store(cx).read(cx).job(self.job(cx)?)
    }

    fn stage(&self, cx: &App) -> Stage {
        if self.request.is_some() {
            return Stage::Starting;
        }
        match self.followed(cx) {
            Some(job) if job.state.is_active() => Stage::Working(Box::new(job.clone())),
            Some(JobInfo { state: JobState::Completed(JobOutcome::PatchCreated(patch)), .. }) => {
                Stage::Done(patch.clone())
            }
            _ => Stage::Form,
        }
    }

    fn side(&self, which: Which) -> Option<&Side> {
        match which {
            Which::Old => self.old.as_ref(),
            Which::New => self.new.as_ref(),
        }
    }

    fn side_mut(&mut self, which: Which) -> &mut Option<Side> {
        match which {
            Which::Old => &mut self.old,
            Which::New => &mut self.new,
        }
    }

    /// The folder in UDM that the patch is about.
    fn item(&self) -> Option<CollectionId> {
        [Which::New, Which::Old].into_iter().find_map(|which| match self.side(which)?.source {
            Source::Version { item, .. } => Some(item),
            _ => None,
        })
    }

    /// Something was chosen here.
    fn set(&mut self, which: Which, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        self.untouched = false;
        self.complete(which, &source, window, cx);
        self.put(which, source, window, cx);
        self.tell_place(window, cx);
    }

    fn put(&mut self, which: Which, source: Source, window: &mut Window, cx: &mut Context<Self>) {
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
                        let side = page.side_mut(which).as_mut();
                        if let Some(side) = side.filter(|side| side.source == Source::Folder(looked_at.clone())) {
                            side.problem = problem;
                            cx.notify();
                        }
                    },
                ))
            }
            _ => None,
        };
        *self.side_mut(which) = Some(Side { source, problem: None, _looking: looking });
        self.changed(cx);
    }

    /// What was said about the sides before is out of date.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.saved_as = None;
        self.settled(cx);
        self.look_ahead(cx);
        self.look_at_friends(cx);
        cx.notify();
    }

    /// How the last patch ended says nothing about the next one.
    fn settled(&mut self, cx: &mut Context<Self>) {
        (self.refused, self.work, self.cancelled, self.was_identical) = (None, None, false, false);
        cx.notify();
    }

    /// The page belongs to the folder of its sides: it is found again from there.
    fn tell_place(&self, window: &mut Window, cx: &mut Context<Self>) {
        let sides = PatchSides { from: self.base(), to: self.target() };
        nav::page_shows(cx.entity_id(), Place::NewPatch(sides), window, cx);
    }

    fn base(&self) -> Option<PatchBase> {
        Some(match self.old.as_ref()?.source.clone() {
            Source::Folder(path) => PatchBase::OldFolder(path),
            Source::List(path) => PatchBase::FileList(path),
            Source::Version { item, build } => PatchBase::KnownVersion { item, build },
        })
    }

    fn target(&self) -> Option<PatchTarget> {
        Some(match self.new.as_ref()?.source.clone() {
            Source::Folder(path) => PatchTarget::Folder(path),
            Source::Version { item, build } => PatchTarget::KnownVersion { item, build },
            Source::List(_) => return None,
        })
    }

    fn swap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_swap(cx) {
            return;
        }
        self.untouched = false;
        std::mem::swap(&mut self.old, &mut self.new);
        self.changed(cx);
        self.tell_place(window, cx);
    }

    /// A version file, or a version whose files are gone, is only something to
    /// start from.
    fn can_swap(&self, cx: &App) -> bool {
        match self.old.as_ref().map(|side| &side.source) {
            Some(Source::List(_)) => false,
            Some(Source::Version { .. }) => self.version_of(Which::Old, cx).is_none_or(|(_, old)| files_here(old)),
            Some(Source::Folder(_)) => true,
            None => self.new.is_some(),
        }
    }

    /// Files and folders dropped on one side, or anywhere on the page. Returns
    /// whether they were something to make a patch of.
    fn take(&mut self, on: Option<Which>, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) -> bool {
        let done = match self.stage(cx) {
            Stage::Form => false,
            Stage::Done(_) => true,
            Stage::Starting | Stage::Working(_) => return false,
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
        // What was made is done with.
        if done {
            self.start_over(window, cx);
        }
        match paths {
            _ if ending(first).as_deref() == Some("udmlist") => {
                self.set(Which::Old, Source::List(first.clone()), window, cx);
            }
            [old, new, ..] => {
                self.set(Which::Old, Source::Folder(old.clone()), window, cx);
                self.set(Which::New, Source::Folder(new.clone()), window, cx);
            }
            _ => {
                let which = on.unwrap_or(if self.old.is_none() { Which::Old } else { Which::New });
                self.set(which, Source::Folder(first.clone()), window, cx);
            }
        }
        self.focus(window, cx);
        true
    }

    fn browse(&mut self, which: Which, list: bool, window: &mut Window, cx: &mut Context<Self>) {
        let what = match list {
            true => Pick::File("Version file", &["udmlist"]),
            false => Pick::Folder,
        };
        self._picking = Some(pick(what, None, window, cx, move |page, path, window, cx| {
            let source = if list { Source::List(path) } else { Source::Folder(path) };
            page.set(which, source, window, cx);
            page.focus(window, cx);
        }));
    }

    fn folder<'a>(&self, item: CollectionId, cx: &'a App) -> Option<&'a Folder> {
        self.library.read(cx).ready()?.iter().find(|folder| folder.id == item)
    }

    fn version<'a>(&self, item: CollectionId, build: BuildId, cx: &'a App) -> Option<(&'a Folder, &'a VersionInfo)> {
        let folder = self.folder(item, cx)?;
        Some((folder, folder.versions.iter().find(|version| version.build == build)?))
    }

    /// The version of a side, if it is one of a folder in UDM.
    fn version_of<'a>(&self, which: Which, cx: &'a App) -> Option<(&'a Folder, &'a VersionInfo)> {
        match self.side(which)?.source {
            Source::Version { item, build } => self.version(item, build, cx),
            _ => None,
        }
    }

    /// What is certain is filled in when the page opens: the installed version of
    /// its folder, or of the one that was opened last if that has two versions
    /// here, and the version before it.
    fn fill_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.untouched || self.old.is_some() || self.library.read(cx).ready().is_none() {
            return;
        }
        let target = match &self.new {
            Some(side) => match side.source {
                Source::Version { item, build } => Some((item, build)),
                _ => None,
            },
            None => crate::app::store(cx).read(cx).recent().first().and_then(|&item| {
                let folder = self.folder(item, cx)?;
                let installed = folder.versions.iter().find(|version| version.is_current)?;
                let two = folder.versions.iter().filter(|version| list_here(version)).count() > 1;
                two.then_some((item, installed.build))
            }),
        };
        self.untouched = false;
        let Some((item, build)) = target else { return };
        let source = Source::Version { item, build };
        self.complete(Which::New, &source, window, cx);
        if self.new.is_none() {
            self.put(Which::New, source, window, cx);
        }
        self.tell_place(window, cx);
    }

    /// The other side of a version that was just picked, where the choice is as
    /// good as made: from an older version to the installed one, or from the one
    /// before to the installed one. Nothing is guessed about an unknown order.
    fn complete(&mut self, which: Which, picked: &Source, window: &mut Window, cx: &mut Context<Self>) {
        let Source::Version { item, build } = *picked else { return };
        let other = {
            let Some((folder, version)) = self.version(item, build, cx) else { return };
            match which {
                Which::Old if self.new.is_none() && matches!(version.relationship, Relationship::Older(_)) => {
                    folder.versions.iter().find(|version| version.is_current)
                }
                Which::New if self.old.is_none() && version.is_current => version_before(&folder.versions),
                _ => None,
            }
            .map(|version| version.build)
        };
        if let Some(build) = other {
            self.put(which.other(), Source::Version { item, build }, window, cx);
        }
    }

    /// Asks how large the patch will be. It is worked out from the lists of files,
    /// where both are here.
    fn look_ahead(&mut self, cx: &mut Context<Self>) {
        let (Some(base), Some(target)) = (self.base(), self.target()) else {
            self.estimate = None;
            return;
        };
        let sides = (base, target);
        if self.identical() || self.estimate.as_ref().is_some_and(|estimate| estimate.sides == sides) {
            return;
        }
        let (base, target) = sides.clone();
        let task = run(
            cx,
            move |backend| backend.estimate_patch(base, target),
            |page, found, cx| {
                if let Some(estimate) = &mut page.estimate {
                    // Without a size the page says what the patch does.
                    (estimate.found, estimate.asking) = (found.unwrap_or_default(), false);
                    cx.notify();
                }
            },
        );
        self.estimate = Some(Estimate { sides, found: None, asking: true, _task: task });
    }

    /// Which versions friends have of the folder, once there are any.
    fn look_at_friends(&mut self, cx: &mut Context<Self>) {
        let Some(Side { source: Source::Version { item, .. }, .. }) = &self.new else { return };
        let item = *item;
        if self.friends.0 == Some(item) || !crate::app::store(cx).read(cx).is_social() {
            return;
        }
        self.friends.0 = Some(item);
        self._friends = Some(run(
            cx,
            move |backend| backend.friend_versions(item),
            |page, versions, cx| {
                page.friends.1 = versions.unwrap_or_default();
                cx.notify();
            },
        ));
    }

    /// The version on the new side, if it can be offered: the friends of somebody
    /// who gives a version file away are not known.
    fn offered(&self, cx: &App) -> Option<(CollectionId, BuildId)> {
        let is_list = matches!(&self.old, Some(Side { source: Source::List(_), .. }));
        match self.new.as_ref()?.source {
            Source::Version { item, build } if !is_list && crate::app::store(cx).read(cx).is_social() => {
                Some((item, build))
            }
            _ => None,
        }
    }

    /// Who has exactly the old version, and was not offered the new one so far.
    /// Whoever is online comes first.
    fn likely_friend(&self, cx: &App) -> Option<&FriendVersion> {
        let (item, new) = self.offered(cx)?;
        let Source::Version { item: old_item, build: old } = self.old.as_ref()?.source else { return None };
        let people = crate::app::store(cx).read(cx).people();
        let has_offer = |who: DeviceId| {
            let mut offers = people.offers.iter().filter(|offer| offer.item == item && offer.version.build == new);
            offers.any(|offer| offer.people.iter().any(|person| person.who.id == who))
        };
        let mut fits: Vec<_> = self
            .friends
            .1
            .iter()
            .filter(|friend| old_item == item && friend.version.build == old && !has_offer(friend.who.id))
            .filter(|friend| people.friends.iter().any(|known| known.id == friend.who.id && !known.blocked))
            .collect();
        fits.sort_by_key(|friend| friend.who.presence == udm_api::Presence::Offline);
        fits.first().copied()
    }

    fn offer(&self, window: &mut Window, cx: &mut App) {
        if let Some((item, build)) = self.offered(cx) {
            nav::go(Place::Offer { item, build: Some(build), to: None }, window, cx);
        }
    }

    /// Offers the new version to somebody who shares the folder, and shows that.
    fn offer_to(&self, who: &PeerRef, window: &mut Window, cx: &mut App) {
        let Some((item, build)) = self.offered(cx) else { return };
        let (audience, to) = (vec![Audience::Friend { id: who.id, name: who.name.clone() }], who.id);
        // An order that is known goes along by itself; here nobody is asked for one.
        let request = OfferRequest {
            item,
            build,
            audience,
            invitation: None,
            follows: Vec::new(),
            text: None,
            allow_uploads: true,
        };
        perform_then(
            window,
            cx,
            move |backend| backend.offer(request),
            move |_, window, cx| {
                let to = Some(OfferTo::Friend(to));
                nav::go(Place::Offer { item, build: Some(build), to }, window, cx);
            },
        );
    }

    /// The two sides have the same thing in them.
    fn identical(&self) -> bool {
        matches!((&self.old, &self.new), (Some(old), Some(new)) if old.source == new.source)
    }

    /// The new side is known to be older than the old one.
    fn goes_back(&self, cx: &App) -> bool {
        let (Some((from, old)), Some((to, new))) = (self.version_of(Which::Old, cx), self.version_of(Which::New, cx))
        else {
            return false;
        };
        let older = |version: &VersionInfo| matches!(version.relationship, Relationship::Older(_));
        let newer = |version: &VersionInfo| matches!(version.relationship, Relationship::Newer(_));
        // Both are only known in relation to the installed one.
        from.id == to.id && ((older(new) && (old.is_current || newer(old))) || (new.is_current && newer(old)))
    }

    fn ready(&self) -> bool {
        let usable = |side: &Option<Side>| side.as_ref().is_some_and(|side| side.problem.is_none());
        usable(&self.old) && usable(&self.new) && !self.identical()
    }

    /// Which of [`PRESETS`] is chosen.
    fn preset(&self, cx: &App) -> usize {
        self.preset.unwrap_or_else(|| {
            let settings = crate::app::store(cx).read(cx).settings();
            let usual = settings.ready().map_or_else(Preset::default, |settings| settings.preset);
            PRESETS.iter().position(|(preset, _)| *preset == usual).unwrap_or(1)
        })
    }

    /// The name that was typed for the new version.
    fn typed_name(&self, cx: &App) -> Option<String> {
        Some(self.name.read(cx).value().trim().to_owned()).filter(|name| !name.is_empty())
    }

    /// The suggested name of the file.
    fn suggested_name(&self, cx: &App) -> String {
        let Some(new) = &self.new else { return file_name("Patch", None) };
        let (name, version) = match &new.source {
            Source::Version { item, build } => match self.version(*item, *build, cx) {
                Some((folder, version)) => (folder.name.clone(), version.title.clone()),
                None => ("Patch".into(), None),
            },
            Source::Folder(path) | Source::List(path) => (file_title(path), None),
        };
        file_name(&name, self.typed_name(cx).or(version).as_deref())
    }

    /// The folder that was used last, if it is there.
    fn last_folder(&self, cx: &App) -> Option<PathBuf> {
        patch_folder(cx).filter(|folder| self.gone.as_ref() != Some(folder))
    }

    /// Beside the folder that the patch is for.
    fn beside_folder(&self, cx: &App) -> Option<PathBuf> {
        let path = match &self.new.as_ref()?.source {
            Source::Folder(path) => path.clone(),
            Source::Version { item, build } => self.version(*item, *build, cx)?.0.path.clone(),
            Source::List(_) => return None,
        };
        path.parent().map(Path::to_path_buf)
    }

    /// Where it was asked for, else next to the last patch, else next to the new
    /// folder.
    fn output_folder(&self, cx: &App) -> PathBuf {
        self.save_in
            .clone()
            .or_else(|| self.last_folder(cx))
            .or_else(|| self.beside_folder(cx))
            .or_else(|| crate::app::documents(cx))
            .unwrap_or_default()
    }

    fn save_into(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        (self.save_in, self.saved_as) = (Some(folder), None);
        self.settled(cx);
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
        if !self.ready() || !matches!(self.stage(cx), Stage::Form) {
            return;
        }
        let (Some(base), Some(new)) = (self.base(), self.target()) else { return };
        let label = self.typed_name(cx);
        let notes = self.notes.read(cx).value().trim().to_string();
        let (preset, _) = PRESETS[self.preset(cx).min(PRESETS.len() - 1)];
        let chosen = self.saved_as.as_ref().map(|saved| saved.file.clone());
        let (folder, name) = (self.output_folder(cx), self.suggested_name(cx));
        // The next try takes the place of the one that failed.
        let failed = self.followed(cx).filter(|job| matches!(job.state, JobState::Failed(_))).map(|job| job.id);
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        self.request = Some(request);
        self.settled(cx);
        self.open = None;
        self.resting.focus(window, cx);
        self._task = Some(run_in(
            window,
            cx,
            move |backend| {
                let output = chosen.map_or_else(|| free_path(&folder, &name), |chosen| free_file(&chosen));
                let into = output.parent().map(Path::to_path_buf);
                if let Some(failed) = failed {
                    // It may be off the list already.
                    let _ = backend.dismiss_job(failed);
                }
                let job = backend.create_patch(CreatePatch { new, base, output, preset, label, notes })?;
                Ok((ticket.started(backend, job), into))
            },
            |page, started, window, cx| {
                let request = page.request.take();
                match started {
                    Ok((job, into)) => {
                        if let Some(request) = request {
                            request.settle();
                        }
                        crate::app::store(cx).update(cx, |store, cx| {
                            store.change_settings(|settings| settings.patch_folder = into, cx);
                        });
                        page.work = Some(JobWatch::new(job, window, cx, |page, job, window, cx| {
                            match &job.state {
                                JobState::Failed(failure) => page.refused = Some(failure.clone()),
                                JobState::Cancelled => page.cancelled = true,
                                JobState::Completed(JobOutcome::PatchCreated(_)) => {}
                                JobState::Completed(_) => page.was_identical = true,
                                _ => return cx.notify(),
                            }
                            // The button that had the focus is gone.
                            page.resting.focus(window, cx);
                            cx.notify();
                        }));
                    }
                    Err(failure) => page.refused = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn start_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.old, self.new, self.save_in) = (None, None, None);
        self.name.update(cx, |name, cx| name.set_value("", window, cx));
        self.notes.update(cx, |notes, cx| notes.set_value("", window, cx));
        self.changed(cx);
    }
}
