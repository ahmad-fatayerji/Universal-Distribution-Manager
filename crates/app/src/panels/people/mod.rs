//! The *People* panel: what concerns the open folder, what friends offer, the
//! friends and the groups. While sharing is off it is one sentence and one
//! button.

mod menus;
mod model;
#[cfg(test)]
mod tests;
pub mod words;

pub use model::{audience_name, audience_names};

use std::sync::Arc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Backend, CollectionId, FollowMode, Friend, Presence, SharedItem};

use self::model::{People, SharedFolder};
use crate::nav::{self, Dialog};
use crate::store::{Loadable, Loaded, StoreEvent};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, ErrorNotice, IconButton, SkeletonRows, dot, link, section_label};

/// Whether nothing is sent or received at all.
pub fn sharing_is_off(cx: &App) -> bool {
    crate::app::store(cx).read(cx).settings().ready().is_some_and(|settings| !settings.sharing_enabled)
}

/// Whether this person has turned sharing on.
pub fn sharing_is_on(cx: &App) -> bool {
    crate::app::store(cx).read(cx).settings().ready().is_some_and(|settings| settings.sharing_enabled)
}

/// The open folder with who may receive it.
struct About {
    folder: CollectionId,
    data: Entity<Loaded<Arc<SharedFolder>>>,
    _changed: Subscription,
}

fn load_about(backend: &dyn Backend, id: CollectionId) -> udm_api::Result<Arc<SharedFolder>> {
    let (friends, groups) = (backend.friends()?, backend.groups()?);
    Ok(Arc::new(model::shared_folder(backend.item(id)?, &friends, &groups)))
}

pub struct PeoplePanel {
    people: Entity<Loaded<Arc<People>>>,
    /// Every shared folder, for what goes back and forth with each friend.
    folders: Entity<Loaded<Arc<Vec<SharedFolder>>>>,
    about: Option<About>,
    _subscriptions: [Subscription; 3],
}

impl PeoplePanel {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let people =
            Loaded::new(cx, model::load_people, |event| matches!(event, StoreEvent::Sharing | StoreEvent::Settings));
        // Each folder's details are read, so not again for every change in the library.
        let folders = Loaded::new(cx, model::load_folders, |event| matches!(event, StoreEvent::Sharing));
        let store = crate::app::store(cx);
        let _subscriptions = [
            cx.observe(&people, |_, _, cx| cx.notify()),
            cx.observe(&folders, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Library | StoreEvent::Settings) {
                    cx.notify();
                }
            }),
        ];
        Self { people, folders, about: None, _subscriptions }
    }

    /// The folder whose tab is in front, if it is one.
    pub fn show_folder(&mut self, folder: Option<CollectionId>, cx: &mut Context<Self>) {
        if self.about.as_ref().map(|about| about.folder) == folder {
            return;
        }
        self.about = folder.map(|folder| {
            let data = Loaded::new(
                cx,
                move |backend| load_about(backend, folder),
                move |event| match event {
                    StoreEvent::Item(changed) => *changed == folder,
                    StoreEvent::Sharing => true,
                    _ => false,
                },
            );
            let _changed = cx.observe(&data, |_, _, cx| cx.notify());
            About { folder, data, _changed }
        });
        cx.notify();
    }

    /// Who has access to the open folder, and sharing it.
    fn about(&self, cx: &App) -> Option<Div> {
        let about = self.about.as_ref()?;
        let folder = about.data.read(cx).ready()?;
        let item = crate::app::store(cx).read(cx).item(about.folder)?.clone();
        let t = tokens(cx);
        let id = about.folder;
        let muted = |text: String| div().text_support().text_color(t.fg_muted).child(text);
        let access = match folder.audiences.as_slice() {
            [] => "Only you have it".to_string(),
            audiences => format!("Shared with {}", audience_names(audiences)),
        };
        // Being told of new versions is what the button says; that files change
        // without a question is worth a line.
        let installs = folder.following.filter(|following| following.mode == FollowMode::Install).map(|following| {
            format!("New versions from {} are installed without asking", menus::publisher_name(folder, following))
        });
        let empty = item.file_count == 0;
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(dp(8.0))
            .child(
                Button::new("share-about")
                    .label("Share")
                    .accessibility_label(format!("Share my version: {}", folder.name))
                    .sized()
                    .off(empty, &t)
                    .on_click(move |_, window, cx| {
                        nav::open_dialog(Dialog::Share { item: id, with: Vec::new() }, window, cx)
                    }),
            )
            .children((!folder.publishers.is_empty()).then(|| menus::follow_button(folder)));
        let head = div()
            .flex()
            .items_center()
            .gap(dp(8.0))
            .min_h(dp(28.0))
            .child(div().flex_1().min_w_0().truncate().child(section_label(folder.name.clone())))
            .children((!folder.audiences.is_empty()).then(|| menus::folder_menu(folder)));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(dp(4.0))
                .pb(dp(20.0))
                .border_b_1()
                .border_color(t.border)
                .child(head)
                .child(muted(access))
                .children(installs.map(muted))
                .child(div().pt(dp(8.0)).child(actions)),
        )
    }

    fn offers(&self, offers: &[SharedItem], cx: &App) -> Option<Div> {
        if offers.is_empty() {
            return None;
        }
        let rows = offers.iter().map(|offer| {
            let id = offer.collection;
            let line = model::offer_line(offer);
            line_row(SharedString::from(format!("offer-{id}")), offer.name.clone().into(), Some(line.into()), cx)
                .aria_label(format!("Get this folder: {}", offer.name))
                .on_click(move |_, window, cx| nav::open_dialog(Dialog::LinkItem { collection: id }, window, cx))
                .test_support()
        });
        Some(part("Shared with you").children(rows))
    }

    fn friends(&self, friends: &[Friend], offers: &[SharedItem], cx: &App) -> Option<Div> {
        if friends.is_empty() {
            return None;
        }
        let folders = self.folders.read(cx).ready().map_or(&[][..], |folders| folders.as_slice());
        let exchanges = model::exchanges(folders, offers);
        let rows = friends.iter().map(|friend| {
            let online = !friend.blocked && friend.presence != Presence::Offline;
            let state = match friend.last_seen.and_then(words::day) {
                _ if friend.blocked => "Blocked".to_string(),
                Some(day) if !online => format!("Last seen {day}"),
                _ => words::presence(friend.presence, None),
            };
            let exchange = exchanges.get(&friend.id).filter(|_| !friend.blocked).cloned();
            let spoken = [Some(friend.name.clone()), Some(state.clone()), exchange.clone()];
            let spoken = spoken.into_iter().flatten().collect::<Vec<_>>().join(", ");
            let name = SharedString::from(friend.name.clone());
            div()
                .id(SharedString::from(format!("friend-{}", friend.id)))
                .role(Role::ListItem)
                .aria_label(spoken)
                .flex()
                .items_center()
                .gap(dp(10.0))
                .min_h(dp(48.0))
                .child(avatar(&name, online, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_item_name().child(name))
                        .child(presence_line(state, online, cx)),
                )
                .child(menus::friend_menu(friend, exchange))
                .test_support()
        });
        Some(part("Friends").children(rows))
    }

    fn groups(&self, people: &People, cx: &App) -> Option<Div> {
        if people.groups.is_empty() {
            return None;
        }
        let rows = people.groups.iter().map(|group| {
            let id = group.id;
            line_row(SharedString::from(format!("group-{id}")), group.name.clone().into(), None, cx)
                .aria_label(format!("Group: {}", group.name))
                .on_click(move |_, window, cx| nav::open_dialog(Dialog::Group { id: Some(id) }, window, cx))
                .test_support()
        });
        let head = div().flex().items_center().justify_between().child(section_label("Groups")).child(
            IconButton::new("new-group", IconName::Plus, "New group…")
                .small()
                .on_click(|_, window, cx| nav::open_dialog(Dialog::Group { id: None }, window, cx)),
        );
        Some(div().flex().flex_col().gap(dp(4.0)).child(head).children(rows))
    }

    fn content(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let body = div().flex().flex_col().gap(dp(20.0));
        if sharing_is_off(cx) {
            let turn_on =
                Button::new("turn-on-sharing").primary().label("Turn on sharing").sized().on_click(|_, _, cx| {
                    crate::app::store(cx)
                        .update(cx, |store, cx| store.change_settings(|s| s.sharing_enabled = true, cx));
                });
            return body
                .items_start()
                .child(
                    div()
                        .text_color(t.fg_muted)
                        .child("Share versions with friends. Nothing is uploaded until you choose."),
                )
                .child(turn_on);
        }
        let people = match self.people.read(cx).value() {
            Loadable::Loading => return body.child(SkeletonRows::new(3)),
            Loadable::Failed(failure) => {
                let people = self.people.clone();
                return body.child(
                    ErrorNotice::new("friends-error", failure.clone())
                        .on_retry(move |_, cx| people.update(cx, |people, cx| people.reload(cx))),
                );
            }
            Loadable::Ready(people) => people.clone(),
        };
        let offers = crate::app::store(cx).read(cx).shared_items();
        let nobody = people.friends.is_empty() && people.groups.is_empty();
        let invite = Button::new("invite")
            .label("Invite")
            .accessibility_label("Invite a friend")
            .sized()
            .when(nobody, |button| button.primary())
            .on_click(|_, window, cx| nav::open_dialog(Dialog::Invite { group: None }, window, cx));
        let enter = Button::new("accept")
            .label("Enter invitation…")
            .sized()
            .on_click(|_, window, cx| nav::open_dialog(Dialog::AcceptInvitation { text: None }, window, cx));
        let actions = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(dp(8.0))
            .children(nobody.then(|| div().text_color(t.fg_muted).child("No friends yet")))
            .child(div().flex().flex_wrap().gap(dp(8.0)).child(invite).child(enter))
            .children(people.groups.is_empty().then(|| {
                link("new-group-link", "New group…", &t, |_, window, cx| {
                    nav::open_dialog(Dialog::Group { id: None }, window, cx)
                })
            }));
        body.children(self.about(cx))
            .children(self.offers(&offers, cx))
            .children(self.friends(&people.friends, &offers, cx))
            .child(actions)
            .children(self.groups(&people, cx))
    }
}

/// A heading and what is under it, without a box around them.
fn part(title: &'static str) -> Div {
    div().flex().flex_col().gap(dp(4.0)).child(section_label(title))
}

/// A row that opens something: a name and at most one muted line.
fn line_row(id: SharedString, name: SharedString, detail: Option<SharedString>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    let (hover, ring) = (t.row_hover(), t.focus_ring_inside());
    div()
        .id(id)
        .role(Role::Button)
        .focusable()
        .tab_stop(true)
        .flex()
        .flex_col()
        .justify_center()
        .min_h(dp(if detail.is_some() { 48.0 } else { 32.0 }))
        // The text is in line with the heading, the room under the pointer wider.
        .mx(dp(-8.0))
        .px(dp(8.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .focus_visible(move |s| s.shadow(ring))
        .child(div().truncate().text_item_name().child(name))
        .children(detail.map(|detail| div().truncate().text_small().text_color(t.fg_muted).child(detail)))
}

/// Whether somebody can be reached, in a word with Veil's dot in front of it.
pub fn presence_line(state: impl Into<SharedString>, online: bool, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .flex()
        .items_center()
        .gap(dp(6.0))
        .child(dot(if online { t.success } else { t.fg_muted.opacity(0.6) }).size(dp(6.0)))
        .child(div().min_w_0().truncate().text_small().text_color(t.fg_muted).child(state.into()))
}

/// Veil's round initial, faded for somebody who is not there.
pub fn avatar(name: &str, online: bool, cx: &App) -> Div {
    let t = tokens(cx);
    let initial: String = name.chars().next().map(|first| first.to_uppercase().collect()).unwrap_or_default();
    div()
        .flex_none()
        .size(dp(28.0))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(t.surface_raised)
        .border_1()
        .border_color(t.border)
        .text_small()
        .font_weight(FontWeight::MEDIUM)
        .when(!online, |face| face.opacity(0.55))
        .child(initial)
}

impl Render for PeoplePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.content(cx);
        div().id("people").size_full().overflow_y_scrollbar().child(div().px(dp(16.0)).pb(dp(16.0)).child(content))
    }
}
