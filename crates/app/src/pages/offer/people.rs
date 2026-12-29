//! The left piece of the offer page while it lists somebody: friends and groups, or
//! the members of a group and how far each of them is.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Offer, OfferState, PeerRef, format};

use super::OfferPage;
use super::model::{member_word, members, part};
use crate::flows::people::{Whom, entries, more_button};
use crate::nav::{self, Dialog, OfferTo};
use crate::store::{People, perform, perform_then};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::menu::{MenuItem, MenuRow, menu};
use crate::ui::person::Disc;
use crate::ui::room::Room;
use crate::ui::seam::SmallSeam;
use crate::ui::{fade_ends, quiet_button};

/// A row as it is drawn.
struct Drawn {
    to: OfferTo,
    name: SharedString,
    line: SharedString,
    value: Option<SharedString>,
    can_choose: bool,
}

/// From the edge of a list in a piece to its rows, and in them to the text line.
fn to_text(room: &Room) -> f32 {
    room.text - if room.tight() { 8.0 } else { 12.0 }
}

/// At the left of a disc.
pub(super) fn beside_disc(room: &Room) -> f32 {
    if room.tight() { 14.0 } else { 16.0 }
}

/// Between a disc and what stands on the text line.
pub(super) fn after_disc(room: &Room) -> f32 {
    to_text(room) - beside_disc(room) - 44.0
}

/// A list that takes as much as it needs, and scrolls when that is not there.
fn fading(list: Stateful<Div>, scroll: &ScrollHandle, ground: Hsla) -> Div {
    let list = list.flex().flex_col().min_h_0().track_scroll(scroll).overflow_y_scroll();
    div().relative().flex().flex_col().min_h_0().child(list).child(fade_ends(scroll, ground, 44.0))
}

impl OfferPage {
    /// Everybody it can go to.
    pub(super) fn list(&self, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(build) = self.asked_for(cx) else { return Empty.into_any_element() };
        let people = crate::app::store(cx).read(cx).people();
        let rows: Vec<Drawn> = self.with_facts(build, cx, |facts| {
            facts
                .rows()
                .into_iter()
                .map(|row| Drawn {
                    to: row.to(),
                    name: row.name().to_string().into(),
                    line: facts.line(row).into(),
                    value: facts.value(row.to()).map(Into::into),
                    can_choose: facts.can_choose(row),
                })
                .collect()
        });
        let t = tokens(cx);
        let rows: Vec<AnyElement> =
            rows.into_iter().enumerate().map(|(at, row)| self.person_row(at, row, &people, room, window, cx)).collect();
        let someone = quiet_button("someone-new", Some(IconName::UserPlus), "Someone new…", cx)
            .on_click(cx.listener(|page, _, window, cx| page.choose(OfferTo::SomeoneNew, window, cx)));
        let group = quiet_button("new-group", Some(IconName::Users), "New group…", cx)
            .on_click(|_, window, cx| nav::open_dialog(Dialog::Group { id: None }, window, cx));
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .justify_center()
            .child(div().flex_none().pl(dp(to_text(room))).pb(dp(8.0)).text_color(t.fg_muted).child("Goes to"))
            .child({
                let list = div()
                    .id("people")
                    .role(Role::RadioGroup)
                    .aria_label("Goes to")
                    .gap(px(2.0))
                    .on_key_down(cx.listener(|page, event: &KeyDownEvent, window, cx| {
                        let step = match event.keystroke.key.as_str() {
                            _ if event.keystroke.modifiers.modified() => return,
                            "up" => -1,
                            "down" => 1,
                            "pageup" => -5,
                            "pagedown" => 5,
                            "home" => isize::MIN,
                            "end" => isize::MAX,
                            _ => return,
                        };
                        cx.stop_propagation();
                        page.step(step, window, cx);
                    }))
                    .children(rows);
                fading(list, &self.scroll, t.piece_old)
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    // Down here the seam is further away.
                    .when(room.tight(), |row| row.mr(dp(-40.0)))
                    .pt(dp(8.0))
                    // The glyph of a quiet button stands on the text line.
                    .pl(dp(to_text(room) - 12.0))
                    .gap_x(dp(8.0))
                    .child(someone)
                    .child(group),
            )
            .into_any_element()
    }

    fn person_row(
        &self,
        at: usize,
        row: Drawn,
        people: &People,
        room: &Room,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = tokens(cx);
        let Drawn { to, name, line, value, can_choose } = row;
        let chosen = self.chosen == Some(to);
        let disc = disc_of(to, people);
        let spoken = match value.as_ref().filter(|_| !chosen) {
            Some(value) => format!("{name}, {line}, {value}"),
            None => format!("{name}, {line}"),
        };
        let (hover, ring, accent) = (t.hover, t.focus_ring_inside(), t.accent);
        let group = SharedString::from(format!("person-{at}"));
        let more = self.more_about(at, to, window, cx);
        // Under the pointer the "…" takes the place of the word.
        let word = value.filter(|_| !chosen).map(|value| {
            div()
                .flex_none()
                .text_support()
                .text_color(t.fg_muted)
                .group_hover(group.clone(), |word| word.opacity(0.0))
                .child(value)
        });
        let more = more.map(|more| {
            let more = div().absolute().right(dp(8.0)).top_0().bottom_0().flex().items_center().child(more);
            let more = more.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            if chosen { more } else { more.opacity(0.0).group_hover(group.clone(), |more| more.opacity(1.0)) }
        });
        let ink = if can_choose { t.fg } else { t.fg_muted };
        let weight = if can_choose { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM };
        div()
            .id(("person", at))
            .role(Role::RadioButton)
            .aria_label(spoken)
            .aria_toggled(if chosen { accesskit::Toggled::True } else { accesskit::Toggled::False })
            .group(group)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(after_disc(room)))
            .w_full()
            .h(dp(room.row))
            .pl(dp(beside_disc(room)))
            .pr(dp(if chosen { 52.0 } else { 16.0 }))
            .rounded(px(14.0))
            .when(chosen, |row| {
                let bar = div().absolute().left_0().top(dp(20.0)).bottom(dp(20.0)).w(dp(3.0));
                row.bg(hover).child(bar.rounded_full().bg(accent))
            })
            .when(can_choose, |row| {
                row.cursor_pointer().when(!chosen, |row| row.hover(move |s| s.bg(hover))).on_click(cx.listener(
                    move |page, event: &ClickEvent, window, cx| match event {
                        // `Enter` on the chosen one goes on; a click on a group
                        // that was offered to opens its members.
                        ClickEvent::Keyboard(_) if page.chosen == Some(to) => page.press_chosen(window, cx),
                        _ => page.choose(to, window, cx),
                    },
                ))
            })
            .focus_visible(move |s| s.shadow(ring))
            .child(disc.large())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_item_name().font_weight(weight).text_color(ink).child(name))
                    .child(div().truncate().text_support().text_color(t.fg_muted).child(line)),
            )
            .children(word)
            .children(more)
            .test_support()
            // One stop for the whole list: the chosen one.
            .when_some(self.rows.get(&to), |row, focus| row.track_focus(&focus.clone().tab_stop(chosen)))
            .into_any_element()
    }

    /// The "…" of somebody in the list.
    fn more_about(&self, at: usize, to: OfferTo, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let build = self.asked_for(cx)?;
        let people = crate::app::store(cx).read(cx).people();
        let shared = self.with_facts(build, cx, |facts| facts.is_direct(to));
        let name = crate::app::store(cx).read(cx).item(self.item).map(|item| item.name.clone()).unwrap_or_default();
        let folder = shared.then_some((self.item, name));
        let id = SharedString::from(format!("about-{at}"));
        // Only the "…" of the chosen one is always in view, and Tab never stops at
        // something that is not.
        let chosen = self.chosen == Some(to);
        let about = |name: &str| more_button(&id, name).tab_stop(chosen);
        let menu = match to {
            OfferTo::Friend(who) => {
                let friend = people.friends.iter().find(|friend| friend.id == who)?.clone();
                let mut first = Vec::new();
                if chosen && self.can_make_file() && !self.with_facts(build, cx, |f| f.has_newer(who)) {
                    let page = cx.entity();
                    let make = move |window: &mut Window, cx: &mut App| {
                        page.update(cx, |page, cx| page.make_file(window, cx));
                    };
                    first.push(MenuRow::new(format!("Create a file for {}", friend.name), make).into());
                }
                let trigger = about(&friend.name);
                let whom = Whom::Friend(friend);
                menu(id, trigger, move |_| entries(&whom, folder.as_ref(), first.clone()), window, cx)
            }
            OfferTo::Group(group) => {
                let group = people.groups.iter().find(|known| known.id == group)?.clone();
                let trigger = about(&group.name);
                let whom = Whom::Group(group);
                menu(id, trigger, move |_| entries(&whom, folder.as_ref(), Vec::new()), window, cx)
            }
            OfferTo::Invited(invitation) => {
                let trigger = about("the invitation");
                menu(id, trigger, move |_| invitation_entries(invitation), window, cx)
            }
            OfferTo::SomeoneNew => return None,
        };
        Some(menu.into_any_element())
    }

    /// The members of the chosen group, and how far each of them is.
    pub(super) fn members(
        &self,
        offer: &Offer,
        room: &Room,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = tokens(cx);
        let people = crate::app::store(cx).read(cx).people();
        let Some(OfferTo::Group(id)) = self.chosen else { return Empty.into_any_element() };
        let name =
            people.groups.iter().find(|group| group.id == id).map(|group| group.name.clone()).unwrap_or_default();
        let height = if room.tight() { 40.0 } else { 46.0 };
        // Centred below the disc of the group.
        let inset = beside_disc(room) + (44.0 - 32.0) / 2.0;
        let row = |at: usize, person: &udm_api::OfferedTo| {
            let word: SharedString = member_word(person).into();
            let running = match person.state {
                OfferState::Getting { done_bytes, total_bytes } => Some((done_bytes, total_bytes)),
                _ => None,
            };
            let who = person.who.name.clone();
            let seam = running.map(|(done, total)| {
                let words = format!("{who}: {}", format::amount(done, total));
                SmallSeam::new(("member-seam", at), Some(part(done, total)), words).short()
            });
            div()
                .id(("member", at))
                .role(Role::ListItem)
                .aria_label(format!("{who}, {word}"))
                .flex()
                .flex_none()
                .items_center()
                .h(dp(height))
                .pl(dp(inset))
                .pr(dp(16.0))
                .child(Disc::of(&person.who, &people).listed())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pl(dp(to_text(room) - inset - 32.0))
                        .truncate()
                        .text_item_name()
                        .child(who.clone()),
                )
                .children(seam.map(|seam| div().flex_none().pl(dp(12.0)).child(seam)))
                .child(div().flex_none().pl(dp(14.0)).text_support().text_color(t.fg_muted).child(word))
                .test_support()
        };
        let more = self.more_about(usize::MAX, OfferTo::Group(id), window, cx);
        let rows: Vec<_> = members(offer).into_iter().enumerate().map(|(at, person)| row(at, person)).collect();
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .justify_center()
            .child(self.all_friends(room, cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(dp(room.row))
                    .pl(dp(beside_disc(room)))
                    .pr(dp(8.0))
                    .gap(dp(after_disc(room)))
                    .child(Disc::group().large())
                    .child(div().flex_1().min_w_0().truncate().text_page_title().child(name))
                    .children(more),
            )
            .child(fading(div().id("members").children(rows), &self.members_scroll, t.piece_old))
            .into_any_element()
    }

    /// The way back to the list.
    pub(super) fn all_friends(&self, room: &Room, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = tokens(cx);
        let hover = t.hover;
        let ring = t.focus_ring_inside();
        div()
            .id("all-friends")
            .role(Role::Button)
            .aria_label("All friends")
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .h(dp(36.0))
            .mb(dp(10.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .text_color(t.fg_muted)
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.shadow(ring))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w(dp(44.0))
                    .ml(dp(beside_disc(room)))
                    .mr(dp(after_disc(room)))
                    .child(crate::ui::icon(IconName::ArrowLeft, 16.0, t.fg_muted)),
            )
            .child("All friends")
            .on_click(cx.listener(|page, _, window, cx| page.show_list(window, cx)))
            .test_support()
    }
}

pub(super) fn disc_of(to: OfferTo, people: &People) -> Disc {
    match to {
        OfferTo::Friend(id) => match people.friends.iter().find(|friend| friend.id == id) {
            Some(friend) => {
                let who = PeerRef { id, name: friend.name.clone(), presence: friend.presence };
                Disc::of(&who, people)
            }
            None => Disc::new_person(),
        },
        OfferTo::Group(_) => Disc::group(),
        OfferTo::Invited(_) | OfferTo::SomeoneNew => Disc::new_person(),
    }
}

fn invitation_entries(id: udm_api::InvitationId) -> Vec<MenuItem> {
    let again = MenuRow::new("Copy again", move |window, cx| copy_again(id, window, cx));
    let withdraw = MenuRow::new("Withdraw invitation", move |window, cx| {
        perform(window, cx, Some("The invitation cannot be used any more"), move |b| b.withdraw_invitation(id));
    });
    vec![again.into(), withdraw.into()]
}

/// The same text once more.
pub(super) fn copy_again(id: udm_api::InvitationId, window: &mut Window, cx: &mut App) {
    perform_then(
        window,
        cx,
        move |backend| backend.invitation(id),
        |invitation, window, cx| {
            crate::flows::invitation::copy(&invitation, cx);
            nav::report("Invitation copied", window, cx);
        },
    );
}
