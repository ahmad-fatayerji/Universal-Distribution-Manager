//! Friends & groups: this PC, the people it knows, what they offer and what
//! they receive from here. One virtualised list, so that it stays quick however
//! many people and folders there are.

mod menus;
mod model;
mod rows;
#[cfg(test)]
mod tests;
mod this_pc;
pub mod words;

pub use model::{audience_name, audience_names, offer_line};

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::*;
use udm_api::{CollectionId, DeviceId, SharedItem};

use model::{People, Row, SharedFolder};
use this_pc::Rename;

use crate::store::{Loadable, Loaded, StoreEvent};
use crate::ui::long_page;

/// Whether nothing is sent or received at all.
pub fn sharing_is_off(cx: &App) -> bool {
    crate::app::store(cx).read(cx).settings().ready().is_some_and(|settings| !settings.sharing_enabled)
}

/// The height of a friend's row.
const USUAL_ROW: f32 = 66.0;

pub struct FriendsPage {
    list: ListState,
    rows: Vec<Row>,
    people: Entity<Loaded<Arc<People>>>,
    folders: Entity<Loaded<Arc<Vec<SharedFolder>>>>,
    offers: Arc<Vec<SharedItem>>,
    /// What each friend receives and offers, in words.
    exchanges: HashMap<DeviceId, String>,
    /// The folders `folders` was read for: which, their names, and with how many
    /// people and groups they are shared.
    shared: Vec<(CollectionId, String, u32)>,
    rename: Option<Rename>,
    rename_button: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl FriendsPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let people =
            Loaded::new(cx, model::load_people, |event| matches!(event, StoreEvent::Sharing | StoreEvent::Settings));
        // Each folder's details are read, so not again for every change in the library.
        let folders = Loaded::new(cx, model::load_folders, |event| matches!(event, StoreEvent::Sharing));
        let store = crate::app::store(cx);
        let _subscriptions = vec![
            cx.observe(&people, |page, _, cx| page.rebuild(cx)),
            cx.observe(&folders, |page, _, cx| page.rebuild(cx)),
            cx.subscribe(&store, |page, _, event: &StoreEvent, cx| match event {
                StoreEvent::Library => page.library_changed(cx),
                StoreEvent::Item(id) if page.shared.iter().any(|(shared, ..)| shared == id) => page.reload_folders(cx),
                StoreEvent::Settings => page.rebuild(cx),
                _ => {}
            }),
        ];
        let mut page = Self {
            list: ListState::new(0, ListAlignment::Top, px(0.0)),
            rows: Vec::new(),
            people,
            folders,
            offers: Arc::default(),
            exchanges: HashMap::new(),
            shared: Vec::new(),
            rename: None,
            rename_button: cx.focus_handle(),
            _subscriptions,
        };
        page.shared = page.shared_now(cx);
        page.rebuild(cx);
        page
    }

    fn shared_now(&self, cx: &App) -> Vec<(CollectionId, String, u32)> {
        let store = crate::app::store(cx).read(cx);
        let items = store.library().ready().map_or(&[][..], |items| items.as_slice());
        let shared = items.iter().filter(|item| item.shared_with > 0);
        shared.map(|item| (item.id, item.name.clone(), item.shared_with)).collect()
    }

    fn library_changed(&mut self, cx: &mut Context<Self>) {
        let shared = self.shared_now(cx);
        if shared != self.shared {
            self.shared = shared;
            self.reload_folders(cx);
        }
        let offers = crate::app::store(cx).read(cx).shared_items();
        if !Arc::ptr_eq(&offers, &self.offers) {
            self.rebuild(cx);
        }
    }

    fn reload_folders(&self, cx: &mut Context<Self>) {
        self.folders.update(cx, |folders, cx| folders.reload(cx));
    }

    /// Works out the rows from what is loaded now.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.offers = crate::app::store(cx).read(cx).shared_items();
        let folders = self.folders.read(cx).value();
        let known = folders.ready().map_or(&[][..], |folders| folders.as_slice());
        self.exchanges = model::exchanges(known, &self.offers);
        let folders = if folders.failure().is_some() { None } else { Some(known.len()) };
        let rows = match self.people.read(cx).value() {
            Loadable::Loading => vec![Row::Header, Row::Loading],
            Loadable::Failed(_) => vec![Row::Header, Row::Failed],
            Loadable::Ready(people) => {
                model::rows(people.friends.len(), people.groups.len(), self.offers.len(), folders)
            }
        };
        if let Some((range, count)) = model::changed(&self.rows, &rows) {
            self.list.splice(range, count);
            // A guess for rows that were never drawn, or the scroll bar would
            // jump and a scroll would end too early.
            let _ = self.list.clone().with_uniform_item_height(px(USUAL_ROW));
        }
        self.rows = rows;
        self.resized(cx);
    }

    /// Something in the rows changed, and so maybe their heights.
    fn resized(&self, cx: &mut Context<Self>) {
        self.list.remeasure();
        cx.notify();
    }
}

impl Render for FriendsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        long_page("friends", &self.list, cx.processor(Self::row))
    }
}
