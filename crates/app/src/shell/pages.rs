//! The pages of the window: the one shown, the way back to those before it, and
//! the views that are kept so that a page is found as it was left.

use gpui_kit::*;
use udm_api::{CollectionId, JobId, JobInfo, JobState, PatchBase, PatchTarget};

use crate::nav::{ItemTab, PatchSides, Place};
use crate::pages::apply_patch::ApplyPatchPage;
use crate::pages::home::HomePage;
use crate::pages::item::{ItemPage, is_change};
use crate::pages::new_patch::NewPatchPage;
use crate::pages::offer::OfferPage;
use crate::panels::{ActivityPanel, PeoplePanel};

/// How far back the way is remembered.
const WAY_BACK: usize = 32;
/// Views that are kept at most.
const KEPT: usize = 16;

#[derive(Clone)]
pub enum View {
    Home(Entity<HomePage>),
    Folder(Entity<ItemPage>),
    NewPatch(Entity<NewPatchPage>),
    Offer(Entity<OfferPage>),
    ApplyPatch(Entity<ApplyPatchPage>),
    Friends(Entity<PeoplePanel>),
    Activity(Entity<ActivityPanel>),
}

impl View {
    pub fn any(&self) -> AnyView {
        match self {
            Self::Home(view) => view.clone().into(),
            Self::Folder(view) => view.clone().into(),
            Self::NewPatch(view) => view.clone().into(),
            Self::Offer(view) => view.clone().into(),
            Self::ApplyPatch(view) => view.clone().into(),
            Self::Friends(view) => view.clone().into(),
            Self::Activity(view) => view.clone().into(),
        }
    }

    /// Has places of its own to drop files on, which the window's hint would
    /// hide.
    pub fn takes_drops(&self) -> bool {
        matches!(self, Self::NewPatch(_) | Self::ApplyPatch(_))
    }

    /// The job whose progress and end the page shows itself.
    pub fn job(&self, cx: &App) -> Option<JobId> {
        match self {
            Self::NewPatch(page) => page.read(cx).job(cx),
            Self::Offer(page) => page.read(cx).job(cx),
            Self::ApplyPatch(page) => page.read(cx).job(cx),
            _ => None,
        }
    }

    /// Whether the page's work is running, or has come to its result.
    fn work(&self, cx: &App) -> Option<bool> {
        let store = crate::app::store(cx);
        let state = &store.read(cx).job(self.job(cx)?)?.state;
        match state {
            state if state.is_active() => Some(true),
            JobState::Completed(_) => Some(false),
            _ => None,
        }
    }

    fn build(place: &Place, window: &mut Window, cx: &mut App) -> Self {
        match place {
            Place::Home => Self::Home(cx.new(|cx| HomePage::new(window, cx))),
            Place::Folder { id, tab } => Self::Folder(cx.new(|cx| ItemPage::new(*id, *tab, window, cx))),
            Place::NewPatch(sides) => Self::NewPatch(cx.new(|cx| NewPatchPage::new(sides.clone(), window, cx))),
            Place::Offer { item, build, to } => {
                Self::Offer(cx.new(|cx| OfferPage::new(*item, *build, *to, window, cx)))
            }
            Place::ApplyPatch { file, folder } => {
                Self::ApplyPatch(cx.new(|cx| ApplyPatchPage::new(file.clone(), folder.clone(), window, cx)))
            }
            Place::Friends { .. } => Self::Friends(cx.new(|cx| PeoplePanel::new(window, cx))),
            Place::Activity => Self::Activity(cx.new(|cx| ActivityPanel::new(window, cx))),
        }
    }
}

/// Which view a place is shown by. There is one create page per folder and one
/// for folders outside UDM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Home,
    Folder(CollectionId),
    Create(Option<CollectionId>),
    Offer(CollectionId),
    Apply,
    Friends,
    Activity,
}

/// The folder that the sides of a patch belong to.
fn folder_of(sides: &PatchSides) -> Option<CollectionId> {
    match (&sides.to, &sides.from) {
        (Some(PatchTarget::KnownVersion { item, .. }), _) | (_, Some(PatchBase::KnownVersion { item, .. })) => {
            Some(*item)
        }
        _ => None,
    }
}

impl Key {
    pub fn of(place: &Place) -> Self {
        match place {
            Place::Home => Self::Home,
            Place::Folder { id, .. } => Self::Folder(*id),
            Place::NewPatch(sides) => Self::Create(folder_of(sides)),
            Place::Offer { item, .. } => Self::Offer(*item),
            Place::ApplyPatch { .. } => Self::Apply,
            Place::Friends { .. } => Self::Friends,
            Place::Activity => Self::Activity,
        }
    }

    fn folder(self) -> Option<CollectionId> {
        match self {
            Self::Folder(id) | Self::Create(Some(id)) | Self::Offer(id) => Some(id),
            _ => None,
        }
    }
}

struct Page {
    key: Key,
    view: View,
    /// What it was opened with.
    asked: Place,
    /// What it shows now.
    opened: Place,
    /// Where the focus was when it was left.
    focus: Option<FocusHandle>,
    used: u64,
    /// The folder has been in the library, so the page goes once it is removed.
    seen: bool,
}

pub struct Pages {
    kept: Vec<Page>,
    current: Place,
    /// Which of the kept pages is shown.
    shown: Key,
    back: Vec<Place>,
    clock: u64,
}

impl Pages {
    pub fn new() -> Self {
        Self { kept: Vec::new(), current: Place::Home, shown: Key::Home, back: Vec::new(), clock: 0 }
    }

    pub fn current(&self) -> &Place {
        &self.current
    }

    #[cfg(test)]
    pub fn history(&self) -> &[Place] {
        &self.back
    }

    /// The folder of the page shown.
    pub fn folder(&self) -> Option<CollectionId> {
        Key::of(&self.current).folder()
    }

    fn at(&self, key: Key) -> Option<usize> {
        self.kept.iter().position(|page| page.key == key)
    }

    /// The view of the page shown, which [`Self::go`] has made.
    pub fn view(&self) -> Option<&View> {
        self.at(self.shown).map(|at| &self.kept[at].view)
    }

    /// The part of a folder that its page showed last.
    pub fn part_of(&self, id: CollectionId) -> ItemTab {
        match self.at(Key::Folder(id)).map(|at| &self.kept[at].opened) {
            Some(Place::Folder { tab, .. }) => *tab,
            _ => ItemTab::default(),
        }
    }

    /// Goes to a place and remembers the way there.
    pub fn go(&mut self, place: Place, focus: Option<FocusHandle>, window: &mut Window, cx: &mut App) {
        self.leave(focus, cx);
        if place == Place::Home {
            self.back.clear();
        } else if Key::of(&place) != self.shown {
            self.back.push(self.current.clone());
            if self.back.len() > WAY_BACK {
                self.back.remove(0);
            }
        }
        self.show(place, true, window, cx);
    }

    /// Goes to a place in the stead of the one shown.
    pub fn replace(&mut self, place: Place, window: &mut Window, cx: &mut App) {
        self.leave(None, cx);
        self.show(place, true, window, cx);
    }

    /// Goes to a place from a page that has done what it was for. Earlier visits of
    /// that place are what the way back began with.
    pub fn finish(&mut self, place: Place, window: &mut Window, cx: &mut App) {
        self.leave(None, cx);
        let key = Key::of(&place);
        if let Some(at) = self.back.iter().rposition(|earlier| Key::of(earlier) == key) {
            self.back.truncate(at);
        }
        self.show(place, true, window, cx);
    }

    /// Where the way back leads.
    pub fn back(&mut self, focus: Option<FocusHandle>, window: &mut Window, cx: &mut App) {
        if self.current == Place::Home {
            return;
        }
        self.leave(focus, cx);
        let place = self.back.pop().unwrap_or(Place::Home);
        self.show(place, false, window, cx);
    }

    /// The page shown is left: its focus is kept, and a page whose work has come
    /// to its result starts anew the next time.
    fn leave(&mut self, focus: Option<FocusHandle>, cx: &mut App) {
        let Some(at) = self.at(self.shown) else { return };
        match &self.kept[at].view {
            View::Folder(folder) => folder.clone().update(cx, |folder, _| folder.left()),
            View::Home(home) => home.clone().update(cx, |home, _| home.left()),
            _ => {}
        }
        // An empty form may have something to begin with the next time.
        let empty = matches!(&self.kept[at].view, View::NewPatch(page) if page.read(cx).is_empty());
        if empty || self.kept[at].view.work(cx) == Some(false) {
            self.kept.remove(at);
        } else {
            self.kept[at].focus = focus;
        }
    }

    /// *Create patch* without sides is about the folder that was opened last, so
    /// the page that folder has already is the one to show.
    fn begun(&self, place: Place, cx: &App) -> Place {
        let last = || crate::app::store(cx).read(cx).recent().first().copied();
        match &place {
            Place::NewPatch(sides) if *sides == PatchSides::default() => {
                let at = last().and_then(|id| self.at(Key::Create(Some(id))));
                at.map_or(place, |at| self.kept[at].opened.clone())
            }
            _ => place,
        }
    }

    fn show(&mut self, place: Place, arriving: bool, window: &mut Window, cx: &mut App) {
        let place = self.begun(place, cx);
        let key = Key::of(&place);
        self.clock += 1;
        self.shown = key;
        if let Some(at) = self.at(key) {
            let page = &mut self.kept[at];
            let working = page.view.work(cx) == Some(true);
            // Sides or a file of its own start it anew, unless it is at work.
            let brings = match &place {
                Place::NewPatch(sides) => *sides != PatchSides::default(),
                // Another version, or somebody else.
                Place::Offer { .. } => true,
                Place::ApplyPatch { file, .. } => file.is_some(),
                _ => false,
            };
            // The button of a folder asks for the same each time, and what was
            // chosen on the page since then stays.
            let again = key.folder().is_some() && page.asked == place;
            let own = arriving && !working && brings && !again && page.opened != place;
            if own {
                self.kept.remove(at);
            }
        }
        match self.at(key) {
            Some(at) => {
                let page = &mut self.kept[at];
                page.used = self.clock;
                if let View::Home(home) = &page.view {
                    home.update(cx, |home, cx| home.in_front(window, cx));
                }
                if let (View::Folder(view), Place::Folder { tab, .. }) = (&page.view, &place) {
                    view.update(cx, |view, cx| view.show(*tab, window, cx));
                    page.opened = place.clone();
                }
            }
            None => {
                let view = View::build(&place, window, cx);
                let (asked, opened) = (place.clone(), place.clone());
                let store = crate::app::store(cx);
                let seen = key.folder().is_some_and(|id| store.read(cx).item(id).is_some());
                self.kept.push(Page { key, view, asked, opened, focus: None, used: self.clock, seen });
            }
        }
        // A form that is come back to still holds what it was opened with.
        self.current = match (&place, self.at(key)) {
            (Place::NewPatch(_) | Place::ApplyPatch { .. }, Some(at)) => self.kept[at].opened.clone(),
            _ => place.clone(),
        };
        if let (Some(View::Friends(view)), Place::Friends { item }) =
            (self.at(key).map(|at| &self.kept[at].view), &place)
        {
            view.update(cx, |view, cx| view.show_folder(*item, cx));
        }
        self.forget_old(cx);
    }

    fn forget_old(&mut self, cx: &App) {
        while self.kept.len() > KEPT {
            let current = self.shown;
            let oldest = self
                .kept
                .iter()
                .enumerate()
                .filter(|(_, page)| page.key != current && page.key != Key::Home && page.view.work(cx) != Some(true))
                .min_by_key(|(_, page)| page.used)
                .map(|(at, _)| at);
            let Some(at) = oldest else { return };
            self.kept.remove(at);
        }
    }

    /// Where the focus was on the page shown, if it was left with one.
    pub fn take_focus(&mut self) -> Option<FocusHandle> {
        let at = self.at(self.shown)?;
        self.kept[at].focus.take()
    }

    /// Says what a page shows now, which can be another place than it was opened
    /// for.
    pub fn rename(&mut self, page: EntityId, place: Place) {
        let Some(at) = self.kept.iter().position(|kept| kept.view.any().entity_id() == page) else { return };
        let key = Key::of(&place);
        let was = std::mem::replace(&mut self.kept[at].opened, place.clone());
        for earlier in self.back.iter_mut().filter(|earlier| **earlier == was) {
            *earlier = place.clone();
        }
        if self.shown == self.kept[at].key {
            self.current = place;
        }
        // Its folder may have another page of the kind, which it stands beside then.
        if self.at(key).is_none() {
            if self.shown == self.kept[at].key {
                self.shown = key;
            }
            self.kept[at].key = key;
        }
    }

    /// Whether a job is shown by a page that is not in view, where nobody sees
    /// how it ends.
    pub fn hide(&self, job: JobId, cx: &App) -> bool {
        self.kept.iter().filter(|page| page.key != self.shown).any(|page| page.view.job(cx) == Some(job))
    }

    /// Whether a page in view shows the job.
    pub fn shows(&self, job: &JobInfo, cx: &App) -> bool {
        match self.view() {
            Some(View::Folder(page)) => page.read(cx).tells(job),
            // The row of the folder has its new version. What went wrong, it does not say.
            Some(View::Home(_)) => matches!(job.state, JobState::Completed(_)) && is_change(job.kind),
            Some(view) => view.job(cx) == Some(job.id),
            None => false,
        }
    }

    /// Forgets the pages of folders that are gone, unless one is still at work.
    /// True if the page shown was one of them; it then has to be left.
    pub fn prune(&mut self, exists: impl Fn(CollectionId) -> bool, cx: &App) -> bool {
        let mut gone = Vec::new();
        self.kept.retain_mut(|page| {
            let Some(id) = page.key.folder() else { return true };
            let there = exists(id);
            let removed = !there && page.seen && page.view.work(cx).is_none();
            page.seen |= there;
            if removed {
                gone.push(page.key);
            }
            !removed
        });
        self.back.retain(|place| !gone.contains(&Key::of(place)));
        gone.contains(&self.shown)
    }
}
