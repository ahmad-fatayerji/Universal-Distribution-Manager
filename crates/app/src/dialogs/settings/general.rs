//! How the app looks.

use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{AccentChoice, TextScale, ThemeChoice};

use super::choices::choices;
use super::rows::{group, row, toggle};
use super::{change, current};
use crate::store::StoreEvent;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::SkeletonRows;

pub struct GeneralSettings {
    _subscription: Subscription,
}

impl GeneralSettings {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscription = cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::Settings) {
                cx.notify();
            }
        });
        Self { _subscription }
    }
}

impl Render for GeneralSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        let themes =
            [(ThemeChoice::System, "Like Windows"), (ThemeChoice::Light, "Light"), (ThemeChoice::Dark, "Dark")];
        let theme =
            choices("Theme", &themes, settings.theme, |value, _, cx| change(cx, |settings| settings.theme = value));
        let accent = accent_choices(settings.accent, cx);
        let sizes = [(TextScale::Normal, "Normal"), (TextScale::Large, "Large"), (TextScale::Larger, "Larger")];
        let size = choices("Text size", &sizes, settings.text_scale, |value, _, cx| {
            change(cx, |settings| settings.text_scale = value)
        });
        let motion = toggle("Reduce motion", settings.reduce_motion, |on, _, cx| {
            change(cx, |settings| settings.reduce_motion = on);
        });
        let appearance = [
            row("Theme", None, theme, cx).into_any_element(),
            row("Accent colour", None, accent, cx).into_any_element(),
            row("Text size", None, size, cx).into_any_element(),
            row("Reduce motion", None, motion, cx).into_any_element(),
        ];
        group(None, appearance, cx).into_any_element()
    }
}

/// A dot for each accent, the chosen one ringed and named.
fn accent_choices(chosen: AccentChoice, cx: &App) -> Div {
    let t = tokens(cx);
    let accents = crate::theme::accents(cx);
    let name = accents.iter().find(|(choice, ..)| *choice == chosen).map(|(_, name, _)| *name);
    let dots = accents.into_iter().map(|(choice, name, color)| {
        let on = choice == chosen;
        let ring = t.focus_ring_inside();
        div()
            .id(name)
            .role(Role::RadioButton)
            .aria_label(format!("Accent colour: {name}"))
            .aria_selected(on)
            .focusable()
            .tab_stop(true)
            .size(dp(34.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .focus_visible(move |s| s.shadow(ring))
            .on_click(move |_, _, cx| change(cx, |settings| settings.accent = choice))
            .child(
                div()
                    .size(dp(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .when(on, |dot| dot.border_2().border_color(t.fg))
                    .child(div().size(dp(22.0)).rounded_full().bg(color)),
            )
            .test_support()
    });
    div()
        .flex()
        .items_center()
        .gap(dp(2.0))
        .child(div().mr(dp(8.0)).text_support().text_color(t.fg_muted).children(name))
        .children(dots)
}
