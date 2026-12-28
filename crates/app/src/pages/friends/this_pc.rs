//! The card about this PC: its name, whether it can be reached, and the switch
//! that turns sharing on and off.

use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ConnectionState, MyDevice};

use super::{FriendsPage, words};
use crate::nav::{self, Dialog};
use crate::store::perform;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{IconTile, StatusBadge, card, hint, text_input};

/// The field while this PC's name is being changed.
pub struct Rename {
    input: Entity<InputState>,
    empty: bool,
    _subscription: Subscription,
}

impl FriendsPage {
    fn start_rename(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let _subscription = cx.subscribe_in(&input, window, |page, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => page.save_name(window, cx),
            InputEvent::Change => {
                if let Some(rename) = page.rename.as_mut().filter(|rename| rename.empty) {
                    rename.empty = false;
                    cx.notify();
                }
            }
            _ => {}
        });
        input.focus_handle(cx).focus(window, cx);
        self.rename = Some(Rename { input, empty: false, _subscription });
        self.resized(cx);
    }

    fn save_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rename) = &mut self.rename else { return };
        let name = rename.input.read(cx).value().trim().to_string();
        if name.is_empty() {
            rename.empty = true;
            cx.notify();
            return;
        }
        self.stop_rename(window, cx);
        perform(window, cx, Some("Name changed"), move |backend| backend.set_display_name(&name));
    }

    fn stop_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rename = None;
        self.rename_button.focus(window, cx);
        self.resized(cx);
    }

    pub(super) fn this_pc(&self, me: &MyDevice, cx: &mut Context<Self>) -> Div {
        let sharing = crate::app::store(cx).read(cx).settings().ready().map(|s| s.sharing_enabled);
        let name = match &self.rename {
            Some(rename) => self.rename_field(rename, cx),
            None => self.name(me, sharing.unwrap_or(false), cx),
        };
        let t = tokens(cx);
        card(cx)
            .child(div().px(dp(16.0)).py(dp(16.0)).child(name))
            .child(div().px(dp(16.0)).py(dp(16.0)).border_t_1().border_color(t.border).child(self.sharing(sharing, cx)))
    }

    fn name(&self, me: &MyDevice, sharing: bool, cx: &mut Context<Self>) -> Div {
        // The connection is only as fresh as the last load; the switch is at once.
        let state = if sharing { me.connection } else { ConnectionState::Off };
        let (word, icon, tone) = words::connection(state);
        let current = me.display_name.clone();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(dp(12.0))
            .child(IconTile::new(me.display_name.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w(dp(160.0))
                    .child(div().text_item_name().truncate().child(me.display_name.clone()))
                    .child(hint("This PC, as friends see it", cx)),
            )
            .child(StatusBadge::new(word, icon, tone))
            .child(
                Button::new("rename")
                    .label("Rename")
                    .accessibility_label("Rename this PC")
                    .track_focus(&self.rename_button)
                    .on_click(cx.listener(move |page, _, window, cx| page.start_rename(current.clone(), window, cx))),
            )
    }

    fn rename_field(&self, rename: &Rename, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(dp(4.0))
            .on_action(cx.listener(|page, _: &Escape, window, cx| page.stop_rename(window, cx)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(dp(8.0))
                    .child(div().flex_1().min_w(dp(200.0)).child(text_input(&rename.input, "Name of this PC", cx)))
                    .child(
                        Button::new("rename-cancel")
                            .label("Cancel")
                            .on_click(cx.listener(|page, _, window, cx| page.stop_rename(window, cx))),
                    )
                    .child(
                        Button::new("rename-save")
                            .label("Save name")
                            .on_click(cx.listener(|page, _, window, cx| page.save_name(window, cx))),
                    ),
            )
            .child(if rename.empty {
                let text = "Enter a name, so that friends know who you are.";
                div()
                    .id("name-error")
                    .role(Role::Alert)
                    .aria_label(text)
                    .text_support()
                    .text_color(tokens(cx).danger)
                    .child(text)
                    .into_any_element()
            } else {
                hint("Friends and group members see this name.", cx).into_any_element()
            })
    }

    /// `on` is `None` until the settings are there.
    fn sharing(&self, on: Option<bool>, cx: &App) -> Div {
        let help = if on == Some(false) {
            "Nobody can see or receive anything from this PC, and everything on it still works. Turn sharing on to \
             invite friends; nothing is uploaded until you share something. Without it, you can send changes as a file."
        } else {
            "Friends and groups you choose can receive what you share. Turn this off at any time."
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(dp(24.0))
            .gap_y(dp(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w(dp(240.0))
                    .child(div().text_body().font_weight(FontWeight::MEDIUM).child("Sharing"))
                    .child(hint(help, cx))
                    .when(on == Some(false), |text| {
                        text.child(div().flex().pt(dp(8.0)).child(
                            Button::new("patch").label("Create offline patch…").on_click(|_, window, cx| {
                                nav::open_dialog(Dialog::PatchCreate { item: None, file_list: None }, window, cx)
                            }),
                        ))
                    }),
            )
            .child(sharing_switch(on))
    }
}

fn sharing_switch(on: Option<bool>) -> impl IntoElement {
    let set = |on: bool, cx: &mut App| {
        crate::app::store(cx).update(cx, |store, cx| store.change_settings(|s| s.sharing_enabled = on, cx));
    };
    let checked = on == Some(true);
    // The switch itself is lower than other controls, so the space around it and
    // its word work too.
    div()
        .id("sharing-area")
        .flex()
        .flex_none()
        .items_center()
        .gap(dp(8.0))
        .h(dp(32.0))
        .text_body()
        .when(on.is_some(), |area| area.cursor_pointer().on_click(move |_, _, cx| set(!checked, cx)))
        .child(if checked { "On" } else { "Off" })
        .child(
            Switch::new("sharing")
                .checked(checked)
                .disabled(on.is_none())
                .accessibility_label("Sharing with friends and groups")
                .on_change(move |on, _, cx| {
                    cx.stop_propagation();
                    set(*on, cx);
                }),
        )
}
