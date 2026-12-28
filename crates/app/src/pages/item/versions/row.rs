//! One version: a mark, its name, its date and one value. Its action shows on
//! hover and focus; a click opens everything known about it.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{BuildId, UpdateSource, VersionInfo};

use super::VersionsTab;
use super::model::{action_label, date_line, dispute, value_words};
use crate::nav::{self, Dialog};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, OpenSelected, SelectNext, SelectPrevious, Tone, dot, reveal_line};

/// A stable element id for a version.
pub(super) fn key(build: BuildId) -> u64 {
    let mut first = [0; 8];
    first.copy_from_slice(&build.0[..8]);
    u64::from_be_bytes(first)
}

/// Where a row is on its surface.
pub(super) struct Edges<'a> {
    pub first: bool,
    pub last: bool,
    /// Every version there is, to make a patch with and to be told apart from.
    pub all: &'a [VersionInfo],
}

/// Below this width the date goes under the name.
const DATE_BESIDE: f32 = 620.0;

impl VersionsTab {
    pub(super) fn version_row(
        &self,
        version: &VersionInfo,
        edges: &Edges<'_>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = tokens(cx);
        let item = self.item;
        let build = version.build;
        let open = self.expanded.contains(&build);
        let title = version.title().to_string();
        let value = value_words(version);
        let date = date_line(version, edges.all);
        let pairs = edges.all.len() > 1;
        let spoken: SharedString = format!("{title}, {date}, {value}").into();
        let group = SharedString::from(format!("version-{}", key(build)));
        let cursor = self.cursor() == Some(build);
        // What the keyboard can go to is visible, also while it is on the box or
        // the button instead of the row.
        let reached = cursor && window.last_input_was_keyboard() && self.focus.contains_focused(window, cx);
        let selected = reached && self.focus.is_focused(window);
        let ticked = self.ticked.contains(&build);
        let beside = self.width >= DATE_BESIDE;

        let installed = version.is_current;
        let bullet = div()
            .size(dp(8.0))
            .rounded_full()
            .border_1()
            .border_color(t.fg_muted)
            .when(installed, |bullet| bullet.bg(t.fg).border_color(t.fg));
        // The dot becomes a checkbox under the pointer and the keyboard.
        let shows_box = pairs && (ticked || reached);
        let mark = div()
            .relative()
            .flex_none()
            .size(dp(28.0))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(shows_box, |dot| dot.opacity(0.))
                    .when(pairs, |dot| dot.group_hover(group.clone(), |s| s.opacity(0.)))
                    .child(bullet),
            )
            .when(pairs, |mark| {
                let tick = Checkbox::new(("pick", key(build)))
                    .checked(ticked)
                    .tab_stop(cursor)
                    .accessibility_label(format!("Pick for a patch: {title}"))
                    .on_change(cx.listener(move |tab, _: &bool, window, cx| tab.tick(build, window, cx)));
                mark.child(
                    div()
                        .id("tick")
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(if shows_box { 1. } else { 0. })
                        .group_hover(group.clone(), |s| s.opacity(1.))
                        // Ticking is not opening the row.
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(tick),
                )
            });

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
        let name = div()
            .flex_1()
            .min_w_0()
            .child(div().truncate().text_item_name().when(unknown, |n| n.text_color(t.fg_muted)).child(title.clone()));
        let (name, date) = if beside { (name, Some(date)) } else { (name.child(date), None) };

        let action = action_label(version).map(|label| {
            Button::new(("switch", key(build)))
                .label(label)
                .accessibility_label(format!("{label}: {title}"))
                .slim()
                .tab_stop(cursor)
                .on_click(move |_, window, cx| {
                    nav::open_dialog(Dialog::Preview(UpdateSource::Version { item, build }), window, cx)
                })
        });
        let has_action = action.is_some();
        let trailing = div()
            .relative()
            .flex_none()
            .w(dp(if beside { 140. } else { 96. }))
            .h(dp(28.0))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .text_support()
                    .text_color(t.fg_muted)
                    .when(has_action && reached, |value| value.opacity(0.))
                    .when(has_action, |value| value.group_hover(group.clone(), |s| s.opacity(0.)))
                    .child(value.clone()),
            )
            .children(action.map(|action| {
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .opacity(if reached { 1. } else { 0. })
                    .group_hover(group.clone(), |s| s.opacity(1.))
                    .child(div().id("action").on_click(|_, _, cx| cx.stop_propagation()).child(action))
            }));

        let (hover, ring) = (t.row_hover(), t.focus_ring_inside());
        let line = div()
            .id(("version", key(build)))
            .role(Role::ListItem)
            .aria_label(spoken)
            .aria_expanded(open)
            .aria_selected(selected)
            .flex()
            .items_center()
            .gap(dp(8.0))
            .h(dp(if beside { 44. } else { 56. }))
            .px(dp(8.0))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .when(reached, |row| row.bg(hover))
            .when(selected, |row| row.shadow(ring))
            .on_click(cx.listener(move |tab, event: &ClickEvent, _, cx| {
                // Space ticks the row, which its key handler has done by now.
                let space = matches!(event, ClickEvent::Keyboard(key) if key.button == KeyboardButton::Space);
                if !space {
                    tab.toggle(build, cx);
                }
            }))
            .child(mark)
            .child(name)
            .children(date.map(|date| date.flex_none().w(dp(240.0))))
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
            }))
            .on_key_down(cx.listener(move |tab, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "space" && tab.focus.is_focused(window) {
                    cx.stop_propagation();
                    tab.tick(build, window, cx);
                }
            }));

        let reveal = (self.reveal == Some(build)).then(|| {
            let tab = cx.weak_entity();
            reveal_line(&self.list, move |cx| {
                let _ = tab.update(cx, |tab, _| tab.reveal = None);
            })
        });
        let row = div()
            .group(group.clone())
            .relative()
            // As a column, what is laid over the row starts at its top.
            .flex()
            .flex_col()
            .child(line)
            .when(open, |row| row.child(self.version_details(version, cx)))
            .children(reveal);

        // Each row is its part of the one surface under all of them.
        div()
            .px(dp(4.))
            .bg(t.surface)
            .border_color(t.border)
            .border_l_1()
            .border_r_1()
            .when(edges.first, |part| part.pt(dp(4.)).border_t_1().rounded_t(px(8.)))
            .when(edges.last, |part| part.pb(dp(4.)).border_b_1().rounded_b(px(8.)))
            .child(row)
    }
}
