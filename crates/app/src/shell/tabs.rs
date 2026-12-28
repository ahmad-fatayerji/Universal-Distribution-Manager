//! The tabs: what is open, which is in front, and the view of each. A view is
//! made when its tab is first shown and kept until the tab is closed.

use gpui_kit::*;
use udm_api::{CollectionId, JobId};

use crate::nav::{ItemTab, Place};
use crate::pages::apply_patch::ApplyPatchPage;
use crate::pages::home::HomePage;
use crate::pages::item::ItemPage;
use crate::pages::new_patch::NewPatchPage;

#[derive(Clone)]
pub enum View {
    Home(Entity<HomePage>),
    Folder(Entity<ItemPage>),
    NewPatch(Entity<NewPatchPage>),
    ApplyPatch(Entity<ApplyPatchPage>),
}

impl View {
    pub fn any(&self) -> AnyView {
        match self {
            Self::Home(view) => view.clone().into(),
            Self::Folder(view) => view.clone().into(),
            Self::NewPatch(view) => view.clone().into(),
            Self::ApplyPatch(view) => view.clone().into(),
        }
    }

    /// Has places of its own to drop files on, which the window's hint would
    /// hide.
    pub fn takes_drops(&self) -> bool {
        matches!(self, Self::NewPatch(_) | Self::ApplyPatch(_))
    }

    /// The job whose progress and end the page shows itself.
    fn job(&self, cx: &App) -> Option<JobId> {
        match self {
            Self::NewPatch(page) => page.read(cx).job(cx),
            Self::ApplyPatch(page) => page.read(cx).job(cx),
            _ => None,
        }
    }

    fn build(place: &Place, window: &mut Window, cx: &mut App) -> Self {
        match place {
            Place::Home => Self::Home(cx.new(|cx| HomePage::new(window, cx))),
            Place::Folder { id, tab } => Self::Folder(cx.new(|cx| ItemPage::new(*id, *tab, window, cx))),
            Place::NewPatch(sides) => Self::NewPatch(cx.new(|cx| NewPatchPage::new(sides.clone(), window, cx))),
            Place::ApplyPatch { file } => Self::ApplyPatch(cx.new(|cx| ApplyPatchPage::new(file.clone(), window, cx))),
        }
    }
}

pub struct Tab {
    /// Tells tabs apart while their order changes.
    pub key: usize,
    pub place: Place,
    view: Option<View>,
    /// Its folder has been in the library, so that it can be closed once it is
    /// removed from there.
    seen: bool,
}

/// Home is always the first tab, so there is always one in front.
pub struct Tabs {
    list: Vec<Tab>,
    active: usize,
    next_key: usize,
}

impl Tabs {
    pub fn new() -> Self {
        let home = Tab { key: 0, place: Place::Home, view: None, seen: false };
        Self { list: vec![home], active: 0, next_key: 1 }
    }

    pub fn all(&self) -> &[Tab] {
        &self.list
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn front(&self) -> &Tab {
        &self.list[self.active]
    }

    pub fn position(&self, key: usize) -> Option<usize> {
        self.list.iter().position(|tab| tab.key == key)
    }

    /// The folder whose tab is in front.
    pub fn folder(&self) -> Option<CollectionId> {
        match self.front().place {
            Place::Folder { id, .. } => Some(id),
            _ => None,
        }
    }

    /// The tab that already shows `place`. Every new patch gets a tab of its own.
    fn find(&self, place: &Place) -> Option<usize> {
        match place {
            Place::Folder { id, .. } => self.of_folder(*id),
            Place::NewPatch(_) => None,
            _ => self.list.iter().position(|tab| tab.place == *place),
        }
    }

    /// The tab of a folder, if it has one.
    pub fn of_folder(&self, folder: CollectionId) -> Option<usize> {
        self.list.iter().position(|tab| matches!(tab.place, Place::Folder { id, .. } if id == folder))
    }

    fn push(&mut self, place: Place) -> usize {
        self.list.push(Tab { key: self.next_key, place, view: None, seen: false });
        self.next_key += 1;
        self.list.len() - 1
    }

    /// Adds a tab without showing it, as restored ones are.
    pub fn add(&mut self, place: Place) {
        if self.find(&place).is_none() {
            self.push(place);
        }
    }

    /// Where `place` is shown: its tab, opened if need be.
    pub fn open(&mut self, place: Place, window: &mut Window, cx: &mut App) -> usize {
        let Some(at) = self.find(&place) else { return self.push(place) };
        if let Place::Folder { tab, .. } = place {
            self.show_part(at, tab, window, cx);
        }
        at
    }

    fn show_part(&mut self, at: usize, part: ItemTab, window: &mut Window, cx: &mut App) {
        let tab = &mut self.list[at];
        if let Place::Folder { tab: shown, .. } = &mut tab.place {
            *shown = part;
        }
        if let Some(View::Folder(page)) = &tab.view {
            page.update(cx, |page, cx| page.show(part, window, cx));
        }
    }

    /// Brings a tab to the front and returns its view.
    pub fn activate(&mut self, at: usize, window: &mut Window, cx: &mut App) -> View {
        self.active = at.min(self.list.len() - 1);
        let tab = &mut self.list[self.active];
        tab.view.get_or_insert_with(|| View::build(&tab.place, window, cx)).clone()
    }

    /// Says what a page shows now, which can be another place than it was opened
    /// for.
    pub fn rename(&mut self, page: EntityId, place: Place) {
        let shows = |tab: &&mut Tab| tab.view.as_ref().is_some_and(|view| view.any().entity_id() == page);
        if let Some(tab) = self.list.iter_mut().find(shows) {
            tab.place = place;
        }
    }

    /// Whether a job is shown by a page behind another tab, where nobody sees how
    /// it ends.
    pub fn hide(&self, job: JobId, cx: &App) -> bool {
        let mut behind = self.list.iter().enumerate().filter(|(at, _)| *at != self.active);
        behind.any(|(_, tab)| tab.view.as_ref().and_then(|view| view.job(cx)) == Some(job))
    }

    /// The view of the tab in front, which [`Self::activate`] has made.
    pub fn view(&self) -> Option<&View> {
        self.front().view.as_ref()
    }

    /// Removes a tab other than Home. The one in front afterwards is its
    /// neighbour, and still has to be activated.
    pub fn close(&mut self, at: usize) -> bool {
        if at == 0 || at >= self.list.len() {
            return false;
        }
        self.list.remove(at);
        if self.active > at || self.active == self.list.len() {
            self.active -= 1;
        }
        true
    }

    /// The tab `step` places further on, round the end.
    pub fn neighbour(&self, step: isize) -> usize {
        (self.active as isize + step).rem_euclid(self.list.len() as isize) as usize
    }

    /// Closes the tabs of folders that are gone. A restored tab of a folder that
    /// is no longer there goes as well.
    pub fn prune(&mut self, exists: impl Fn(CollectionId) -> bool) -> bool {
        let gone: Vec<usize> = (1..self.list.len())
            .rev()
            .filter(|&at| {
                let tab = &mut self.list[at];
                let Place::Folder { id, .. } = tab.place else { return false };
                let there = exists(id);
                let gone = !there && (tab.seen || tab.view.is_none());
                tab.seen |= there;
                gone
            })
            .collect();
        for &at in &gone {
            self.close(at);
        }
        !gone.is_empty()
    }
}
