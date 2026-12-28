//! Appearance, notifications and updates of the app itself.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::base::{Radio, RadioGroup};
use gpui_kit::component::Icon;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Settings, TextScale, ThemeChoice};

use super::app_update::AppUpdate;
use super::controls::{choices, ring, toggle};
use super::{change, current};
use crate::nav::{self, Dialog};
use crate::store::StoreEvent;
use crate::theme::{TextRole as _, Tokens, dp, palette, tokens};
use crate::ui::{Section, SettingRow, SkeletonRows, rows};

pub struct GeneralSettings {
    update: Entity<AppUpdate>,
    _subscription: Subscription,
}

impl GeneralSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscription = cx.subscribe(&store, |_, _, event: &StoreEvent, cx| {
            if matches!(event, StoreEvent::Settings) {
                cx.notify();
            }
        });
        Self { update: cx.new(|cx| AppUpdate::new(window, cx)), _subscription }
    }
}

fn appearance(settings: &Settings, cx: &App) -> Section {
    let sizes = [(TextScale::Normal, "Normal"), (TextScale::Large, "Large"), (TextScale::Larger, "Larger")];
    let size = choices(
        "Text size",
        &sizes,
        Some(settings.text_scale),
        |value, _, cx| change(cx, |settings| settings.text_scale = value),
        cx,
    );
    let motion = toggle("Reduce motion", settings.reduce_motion, |on, _, cx| {
        change(cx, |settings| settings.reduce_motion = on);
    });
    let theme = div()
        .flex()
        .flex_col()
        .gap(dp(8.0))
        .pb(dp(4.0))
        .child(div().text_body().font_weight(FontWeight::MEDIUM).child("Theme"))
        .child(themes(settings.theme, cx));
    Section::new("Appearance").child(rows(
        [
            theme.into_any_element(),
            SettingRow::new("Text size", size).help("Also makes buttons and spacing larger.").into_any_element(),
            SettingRow::new("Reduce motion", motion).help("Turns off animations.").into_any_element(),
        ],
        cx,
    ))
}

/// The three themes as pictures. One tab stop; the arrow keys choose.
fn themes(chosen: ThemeChoice, cx: &App) -> impl IntoElement {
    let t = tokens(cx);
    let themes = [(ThemeChoice::System, "Like Windows"), (ThemeChoice::Light, "Light"), (ThemeChoice::Dark, "Dark")];
    RadioGroup::new("Theme").axis(Axis::Horizontal).aria_label("Theme").flex().flex_wrap().gap(dp(12.0)).children(
        themes.into_iter().enumerate().map(|(at, (choice, label))| {
            let on = chosen == choice;
            Radio::new(("theme", at))
                .checked(on)
                .set_position(at + 1, themes.len())
                .accessibility_label(format!("Theme: {label}"))
                .on_change(move |_, _, _, cx| change(cx, |settings| settings.theme = choice))
                .flex()
                .flex_col()
                .items_center()
                .gap(dp(8.0))
                .p(dp(8.0))
                .rounded(dp(10.0))
                .border_1()
                .map(|card| {
                    if on {
                        card.bg(t.muted).border_color(t.control_border)
                    } else {
                        card.border_color(t.border).cursor_pointer().hover(move |style| style.bg(t.row_hover()))
                    }
                })
                .focus_visible(|style| style.shadow(ring(cx)))
                .child(picture(choice, &t))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(6.0))
                        .text_body()
                        .font_weight(FontWeight::MEDIUM)
                        .child(
                            // Like the radio buttons elsewhere.
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(dp(16.0))
                                .rounded_full()
                                .border_1()
                                .border_color(if on { t.primary } else { t.control_border })
                                .when(on, |mark| {
                                    mark.bg(t.primary)
                                        .child(Icon::new(Icons::Check).size(dp(12.0)).text_color(t.on_primary))
                                }),
                        )
                        .child(label),
                )
        }),
    )
}

/// A small window in the colours of one theme, or half in each.
fn picture(choice: ThemeChoice, t: &Tokens) -> Div {
    let half = |p: Tokens| {
        let line = |width: f32, color: Hsla| div().h(dp(5.0)).w(relative(width)).rounded_full().bg(color);
        div()
            .flex()
            .flex_1()
            .h_full()
            .bg(p.background)
            .child(div().w(dp(20.0)).h_full().bg(p.surface).border_r_1().border_color(p.border))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(dp(6.0))
                    .p(dp(8.0))
                    .child(line(0.6, p.foreground))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(dp(4.0))
                            .h(dp(24.0))
                            .px(dp(6.0))
                            .rounded(dp(4.0))
                            .bg(p.surface)
                            .border_1()
                            .border_color(p.border)
                            .child(line(0.8, p.secondary))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(2.0))
                                    .child(line(0.65, p.bar_here))
                                    .child(line(0.25, p.bar_download)),
                            ),
                    )
                    .child(div().h(dp(10.0)).w(dp(32.0)).rounded(dp(3.0)).bg(p.primary)),
            )
    };
    let frame = div()
        .flex()
        .w(dp(152.0))
        .h(dp(80.0))
        .rounded(dp(6.0))
        .overflow_hidden()
        .border_1()
        .border_color(t.control_border);
    match choice {
        ThemeChoice::Light => frame.child(half(palette(false))),
        ThemeChoice::Dark => frame.child(half(palette(true))),
        ThemeChoice::System => frame.child(half(palette(false))).child(half(palette(true))),
    }
}

fn notifications(settings: &Settings, cx: &App) -> Section {
    let versions = toggle("New versions from friends", settings.notify_versions, |on, _, cx| {
        change(cx, |settings| settings.notify_versions = on);
    });
    let row = SettingRow::new("New versions from friends", versions)
        .help("Tells you when someone you follow shares one. What you start yourself is always announced.");
    Section::new("Notifications").child(rows([row], cx))
}

fn help(cx: &App) -> Section {
    let shortcuts = Button::new("show-shortcuts")
        .label("Show shortcuts")
        .on_click(|_, window, cx| nav::open_dialog(Dialog::Shortcuts, window, cx));
    let row = SettingRow::new("Keyboard shortcuts", shortcuts).help("Or press F1 anywhere.");
    Section::new("Help").child(rows([row], cx))
}

impl Render for GeneralSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        div()
            .flex()
            .flex_col()
            .gap(dp(32.0))
            .child(appearance(&settings, cx))
            .child(notifications(&settings, cx))
            .child(self.update.clone())
            .child(help(cx))
            .into_any_element()
    }
}
