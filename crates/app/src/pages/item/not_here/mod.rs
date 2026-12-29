//! The page of a folder that somebody offers and that is not on this PC yet:
//! where does it go? Nothing is linked and nothing comes here before the button is
//! pressed. Once it is, the folder is in the library, and the page of the folder
//! goes on with getting the version.

mod model;
#[cfg(test)]
mod tests;
mod view;

use std::path::PathBuf;

use gpui_kit::*;
use udm_api::{Backend, BuildId, CollectionId, Failure, LinkTarget};

use self::model::{Found, Kind, Place, new_in, parents, picked};
use crate::flows::pick::{Pick, pick};
use crate::nav;
use crate::store::{Loadable, StoreEvent, run, run_in};

/// The folder was linked, and this version is wanted for it.
pub(super) struct Linked(pub BuildId);

pub(super) struct NotHere {
    item: CollectionId,
    /// What was found last. It stays when nobody offers it any more, to say so.
    found: Option<Found>,
    /// Somebody still offers it.
    offered: bool,
    /// Another version than the one it began with.
    version: Option<BuildId>,
    /// Where it could go, the likeliest first; `None` until that was looked at.
    places: Option<Vec<Place>>,
    chosen: Option<PathBuf>,
    looking: Option<Task<()>>,
    picking: Option<Task<()>>,
    linking: Option<Task<()>>,
    /// The folder is linked, and the library does not know it yet.
    linked: bool,
    _store: Subscription,
}

impl EventEmitter<Linked> for NotHere {}

impl NotHere {
    pub fn new(item: CollectionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _store = cx.subscribe_in(&store, window, |page: &mut Self, _, event: &StoreEvent, _, cx| {
            if matches!(event, StoreEvent::Library | StoreEvent::People | StoreEvent::Sharing) {
                page.find(cx);
            }
        });
        let mut page = Self {
            item,
            found: None,
            offered: false,
            version: None,
            places: None,
            chosen: None,
            looking: None,
            picking: None,
            linking: None,
            linked: false,
            _store,
        };
        page.find(cx);
        page
    }

    /// Takes what is offered now. People come online while the page is open.
    fn find(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let (people, shared) = (store.read(cx).people(), store.read(cx).shared_items());
        let found = Found::new(self.item, &people.incoming, &shared);
        self.offered = found.is_some();
        if found.is_some() {
            self.found = found;
        }
        self.look(cx);
        cx.notify();
    }

    /// Looks once where it could go.
    fn look(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let store = store.read(cx);
        let (Some(found), Loadable::Ready(library)) = (&self.found, store.library()) else { return };
        if self.places.is_some() || self.looking.is_some() {
            return;
        }
        let like = found.looks_like.clone().map(|path| {
            let known = library.iter().find(|item| item.path == path);
            let version = known.and_then(|item| item.version.as_ref()).and_then(|version| version.title.clone());
            Place { path, kind: Kind::LooksLike(version), free: None }
        });
        let (parents, name) = (parents(library, crate::app::documents(cx)), found.name.clone());
        let look = move |backend: &dyn Backend| {
            let new = parents.iter().filter_map(|parent| new_in(backend, parent, &name));
            Ok(like.into_iter().chain(new).collect::<Vec<_>>())
        };
        self.looking = Some(run(cx, look, |page: &mut Self, places, cx| {
            page.looking = None;
            page.places = Some(places.unwrap_or_default());
            cx.notify();
        }));
    }

    fn place(&self) -> Option<&Place> {
        let places = self.places.as_ref()?;
        places.iter().find(|place| Some(&place.path) == self.chosen.as_ref()).or_else(|| places.first())
    }

    /// The version on the page.
    fn build(&self) -> Option<BuildId> {
        let found = self.found.as_ref()?;
        self.version.filter(|build| found.version(*build).is_some()).or_else(|| found.first())
    }

    /// Why it does not fit there.
    fn shortage(&self) -> Option<String> {
        let version = self.found.as_ref()?.version(self.build()?)?;
        self.place()?.shortage(version.full_size)
    }

    fn is_busy(&self) -> bool {
        self.linked || self.linking.is_some()
    }

    /// *Another place…*
    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = &self.found else { return };
        let name = found.name.clone();
        let start = self.place().and_then(|place| place.path.parent().map(PathBuf::from));
        self.picking = Some(pick(Pick::Folder, start.as_deref(), window, cx, move |page, folder, window, cx| {
            let look = move |backend: &dyn Backend| picked(backend, &folder, &name);
            page.picking =
                Some(run_in(window, cx, look, |page, found, window, cx| page.offer_places(found, window, cx)));
        }));
    }

    fn offer_places(&mut self, found: Result<Vec<Place>, Failure>, window: &mut Window, cx: &mut Context<Self>) {
        match found {
            Ok(found) => {
                self.chosen = found.first().map(|place| place.path.clone());
                let places = self.places.get_or_insert_default();
                places.retain(|place| !found.iter().any(|new| new.path == place.path));
                places.extend(found);
            }
            Err(failure) => crate::ui::toast_failure(window, cx, &failure),
        }
        cx.notify();
    }

    fn get(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy() || self.shortage().is_some() {
            return;
        }
        let (Some(build), Some(place)) = (self.build(), self.place()) else { return };
        let target = match place.kind {
            Kind::New => LinkTarget::NewFolder(place.path.clone()),
            Kind::LooksLike(_) | Kind::Existing => LinkTarget::ExistingFolder(place.path.clone()),
        };
        let item = self.item;
        self.linking = Some(run_in(
            window,
            cx,
            move |backend| backend.link_shared_item(item, target),
            move |page, linked, window, cx| {
                page.linking = None;
                match linked {
                    Ok(()) => {
                        page.linked = true;
                        cx.emit(Linked(build));
                    }
                    Err(failure) => {
                        crate::ui::toast_failure(window, cx, &failure);
                        // The place may be why.
                        page.places = None;
                        page.look(cx);
                    }
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn not_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(offer) = self.found.as_ref().and_then(|found| found.offer.as_ref()) else { return };
        let (id, who) = (offer.id, offer.from.name.clone());
        crate::store::perform_then(
            window,
            cx,
            move |backend| backend.answer_offer(id, udm_api::OfferAnswer::NotNow),
            move |(), window, cx| {
                nav::go(nav::Place::Home, window, cx);
                nav::report(format!("{who} is told: not now. You can still get it under Add folder."), window, cx);
            },
        );
    }
}
