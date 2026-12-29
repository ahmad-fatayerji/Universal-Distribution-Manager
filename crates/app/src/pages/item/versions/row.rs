//! One version: a tile, its name, its date and one value. What can be done with
//! it shows in the place of the value under the pointer and with the keyboard; a
//! click opens everything known about it.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Availability, BuildId, PatchBase, PatchTarget, Relationship, UpdateSource, VersionInfo};

use super::super::words::is_idle;
use super::VersionsTab;
use super::model::{action_label, date_line, dispute, files_here, list_here, value_words};
use crate::nav::{self, PatchSides, Place};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::room::Room;
use crate::ui::{ButtonExt as _, OpenSelected, SelectNext, SelectPrevious, Tile, Tone, dot, quiet_button, reveal_line};

/// A stable element id for a version.
pub(super) fn key(build: BuildId) -> u64 {
    let mut first = [0; 8];
    first.copy_from_slice(&build.0[..8]);
    u64::from_be_bytes(first)
}

/// Below this width the date goes under the name.
const DATE_BESIDE: f32 = 800.0;

fn glyph(version: &VersionInfo) -> IconName {
    let unknown = version.title.is_none() && version.custom_name.is_none() && version.number.is_none();
    match version.availability {
        _ if unknown => IconName::CircleQuestionMark,
        Availability::Installed | Availability::Offline => IconName::RotateCcwClock,
        Availability::NeedsDownload | Availability::Unavailable => IconName::CloudDownload,
    }
}

/// From this version and the installed one, the older first where that is known.
fn patch_from(item: udm_api::CollectionId, version: &VersionInfo, installed: Option<&VersionInfo>) -> PatchSides {
    let known = |build| PatchBase::KnownVersion { item, build };
    let target = |build| PatchTarget::KnownVersion { item, build };
    match installed {
        Some(installed) => match version.relationship {
            Relationship::Newer(_) => {
                PatchSides { from: Some(known(installed.build)), to: Some(target(version.build)) }
            }
            _ => PatchSides { from: Some(known(version.build)), to: Some(target(installed.build)) },
        },
        None => PatchSides { from: None, to: Some(target(version.build)) },
    }
}

impl VersionsTab {
    pub(super) fn version_row(
        &self,
        version: &VersionInfo,
        all: &[VersionInfo],
        room: &Room,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = tokens(cx);
        let item = self.item;
        let build = version.build;
        let open = self.open == Some(build);
        let title = version.title().to_string();
        let value = value_words(version);
        let date = date_line(version, all);
        let spoken: SharedString = format!("{title}, {date}, {value}").into();
        let group = SharedString::from(format!("version-{}", key(build)));
        let cursor = self.cursor() == Some(build);
        // What the keyboard can go to is visible, also while it is on a button
        // instead of the row.
        let reached = cursor && window.last_input_was_keyboard() && self.focus.contains_focused(window, cx);
        let selected = reached && self.focus.is_focused(window);
        let beside = room.width >= DATE_BESIDE;
        let unknown = version.title.is_none() && version.custom_name.is_none() && version.number.is_none();

        let date = div()
            .flex()
            .items_center()
            .gap(dp(8.0))
            .text_support()
            .text_color(t.fg_muted)
            // Something waits for a decision.
            .children(dispute(version).map(|_| dot(Tone::Warning.color(&t))))
            .child(div().min_w_0().truncate().child(date));
        let name =
            div().truncate().text_item_name().when(unknown, |name| name.text_color(t.fg_muted)).child(title.clone());
        let words = match beside {
            true => div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(dp(16.0))
                .child(div().w(dp(190.0)).flex_none().child(name))
                .child(div().min_w_0().flex_1().child(date)),
            false => div().flex_1().min_w_0().child(name).child(date),
        };

        let installed = all.iter().find(|version| version.is_current);
        let (social, idle) = {
            let store = crate::app::store(cx).read(cx);
            (store.is_social(), store.item(item).is_some_and(|item| is_idle(&item.status)))
        };
        let is_here = idle && files_here(version);
        // Of what is gone, a patch to what is installed can still be made.
        let gone = version.availability == Availability::Unavailable && list_here(version);
        let from_it = gone && installed.is_some() && !matches!(version.relationship, Relationship::Newer(_));
        let patch = (is_here || (idle && from_it)).then(|| {
            let sides = patch_from(item, version, installed);
            quiet_button("patch-row", None, "Create patch", cx)
                .accessibility_label(format!("Create patch: {title}"))
                .tab_stop(cursor)
                .on_click(move |_, window, cx| nav::new_patch(sides.clone(), window, cx))
        });
        // Only what is complete here can go from here to somebody else.
        let offer = (social && is_here).then(|| {
            quiet_button("offer-row", None, "Offer…", cx)
                .accessibility_label(format!("Offer {title} to a friend"))
                .tab_stop(cursor)
                .on_click(move |_, window, cx| {
                    nav::go(Place::Offer { item, build: Some(build), to: None }, window, cx);
                })
        });
        let action = action_label(version).filter(|_| idle).map(|label| {
            let page = self.page.clone();
            Button::new(("switch", key(build)))
                .caption(label)
                .accessibility_label(format!("{label}: {title}"))
                .tab_stop(cursor)
                .on_click(move |_, window, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.start(UpdateSource::Version { item, build }, window, cx);
                    });
                })
        });
        let actions: Vec<Button> = offer.into_iter().chain(patch).chain(action).collect();
        let has_actions = !actions.is_empty();
        let value = div().text_support().text_color(t.fg_muted).text_right().truncate().child(value);
        let trailing = div()
            .relative()
            .flex_none()
            .h(dp(36.0))
            .min_w(dp(if beside { 200.0 } else { 120.0 }))
            .flex()
            .items_center()
            .justify_end()
            .child(
                div()
                    .when(has_actions && reached, |value| value.opacity(0.))
                    .when(has_actions, |value| value.group_hover(group.clone(), |s| s.opacity(0.)))
                    .child(value),
            )
            .when(has_actions, |trailing| {
                trailing.child(
                    div()
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(dp(8.0))
                        .opacity(if reached { 1. } else { 0. })
                        .group_hover(group.clone(), |s| s.opacity(1.))
                        .child(div().id("action").flex().gap(dp(8.0)).occlude().children(actions)),
                )
            });

        let (hover, ring) = (t.hover, t.focus_ring_inside());
        let line = div()
            .id(("version", key(build)))
            .role(Role::ListItem)
            .aria_label(spoken)
            .aria_expanded(open)
            .aria_selected(selected)
            .flex()
            .items_center()
            .gap(dp(room.tile_gap()))
            .min_h(dp(room.row))
            .pl(dp(room.tile_left))
            .pr(dp(16.0))
            .rounded(px(14.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .when(reached || open, |row| row.bg(hover))
            .when(selected, |row| row.shadow(ring))
            .when(open, |row| {
                row.relative().child(
                    div().absolute().left_0().top(dp(22.0)).bottom(dp(22.0)).w(dp(3.0)).rounded_full().bg(t.accent),
                )
            })
            .on_click(cx.listener(move |tab, _: &ClickEvent, _, cx| tab.toggle(build, cx)))
            .child(Tile::new(glyph(version), room).quiet(!reached))
            .child(words)
            .child(trailing)
            .test_support()
            // Only the line has the focus, not the details below it, which can
            // be taller than the window.
            .key_context("List")
            .when(cursor, |line| line.track_focus(&self.focus))
            .on_action(cx.listener(|tab, _: &SelectPrevious, window, cx| tab.select(-1, window, cx)))
            .on_action(cx.listener(|tab, _: &SelectNext, window, cx| tab.select(1, window, cx)))
            .on_action(cx.listener(move |tab, _: &OpenSelected, window, cx| {
                if tab.focus.is_focused(window) {
                    tab.toggle(build, cx);
                } else {
                    // Enter on a button of the row belongs to the button.
                    cx.propagate();
                }
            }));

        let reveal = (self.reveal == Some(build)).then(|| {
            let tab = cx.weak_entity();
            reveal_line(&self.list, move |cx| {
                let _ = tab.update(cx, |tab, _| tab.reveal = None);
            })
        });
        div()
            .group(group)
            .relative()
            .w_full()
            // As a column, what is laid over the row starts at its top.
            .flex()
            .flex_col()
            .child(line)
            .when(open, |row| row.child(self.version_details(version, room.text, cx)))
            .children(reveal)
    }
}
