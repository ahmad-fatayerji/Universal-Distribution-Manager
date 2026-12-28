//! How the app looks, what becomes of its window, and whether Windows starts it.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{AccentChoice, Settings, TextScale, ThemeChoice, WhenClosed, WhenMinimized};

use super::choices::choices;
use super::rows::{group, row, toggle};
use super::{change, current};
use crate::desktop::{self, StartState};
use crate::store::StoreEvent;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::SkeletonRows;

pub struct GeneralSettings {
    /// Asked of the taskbar when the section is first shown, not for every frame.
    has_tray: bool,
    /// What Windows starts; `None` until it has said so.
    start: Option<udm_api::Result<StartState>>,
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
        let has_tray = desktop::get(cx).tray.is_there();
        Self::ask_start(None, window, cx);
        Self { has_tray, start: None, _subscription }
    }

    /// Lets Windows start UDM or not, if that is asked for, and looks how it is.
    /// The change is made even if the settings are closed at once.
    fn ask_start(change: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(autostart) = desktop::get(cx).autostart else { return };
        let asked = cx.background_spawn(async move {
            let changed = change.map_or(Ok(()), |on| autostart.set(on));
            (changed, autostart.state())
        });
        cx.spawn_in(window, async move |general, cx| {
            let (changed, state) = asked.await;
            let _ = general.update_in(cx, |general, window, cx| {
                if let Err(error) = changed {
                    crate::ui::toast_failure(window, cx, &udm_api::explain::failure(&error));
                }
                general.start = Some(state);
                cx.notify();
            });
        })
        .detach();
    }

    /// What closing and minimising do, and whether UDM starts with Windows.
    fn window_rows(&self, settings: &Settings, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let has_tray = self.has_tray;
        let muted = |text: &'static str, cx: &App| div().text_support().text_color(tokens(cx).fg_muted).child(text);
        let (close, close_help) = if has_tray {
            let ways = [(WhenClosed::Tray, "Keep running in the tray"), (WhenClosed::Quit, "Quit UDM")];
            let pick = choices("When I close the window", &ways, settings.when_closed, |value, _, cx| {
                change(cx, |settings| settings.when_closed = value)
            });
            (pick.into_any_element(), None)
        } else {
            let why = "There is no tray here, so closing quits.";
            (muted("Quit UDM", cx).into_any_element(), Some(why.into()))
        };
        let minimize = if has_tray {
            let ways = [(WhenMinimized::Taskbar, "To the taskbar"), (WhenMinimized::Tray, "To the tray")];
            choices("When I minimise the window", &ways, settings.when_minimized, |value, _, cx| {
                change(cx, |settings| settings.when_minimized = value)
            })
            .into_any_element()
        } else {
            muted("To the taskbar", cx).into_any_element()
        };
        let mut rows = vec![
            row("When I close the window", close_help, close, cx).into_any_element(),
            row("When I minimise the window", None, minimize, cx).into_any_element(),
        ];
        // Not where it cannot be started as it runs now.
        if desktop::get(cx).autostart.is_some() {
            let (control, help) = match &self.start {
                None => (div().into_any_element(), None),
                Some(Ok(state @ (StartState::Off | StartState::On))) => {
                    let this = cx.weak_entity();
                    let switch = toggle("Start with Windows", *state == StartState::On, move |on, window, cx| {
                        let _ = this.update(cx, |_, cx| Self::ask_start(Some(on), window, cx));
                    });
                    (switch, has_tray.then_some("Starts quietly in the tray."))
                }
                Some(Ok(StartState::Other)) => {
                    (muted("Off", cx).into_any_element(), Some("Windows starts another copy of UDM."))
                }
                Some(Err(_)) => (muted("Unknown", cx).into_any_element(), Some("Windows did not say what it starts.")),
            };
            rows.push(row("Start with Windows", help.map(Into::into), control, cx).into_any_element());
        }
        rows
    }
}

impl Render for GeneralSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        let themes =
            [(ThemeChoice::System, "Like Windows"), (ThemeChoice::Light, "Light"), (ThemeChoice::Dark, "Dark")];
        let theme =
            choices("Theme", &themes, settings.theme, |value, _, cx| change(cx, |settings| settings.theme = value));
        let accents = crate::theme::accents(cx);
        let accent_name = accents.iter().find(|(choice, ..)| *choice == settings.accent).map(|(choice, name, _)| {
            // That one says its name in the row.
            if *choice == AccentChoice::Windows { "Your Windows colour" } else { *name }
        });
        let accent = accent_choices(accents, settings.accent, cx);
        let sizes = [(TextScale::Normal, "Normal"), (TextScale::Large, "Large"), (TextScale::Larger, "Larger")];
        let size = choices("Text size", &sizes, settings.text_scale, |value, _, cx| {
            change(cx, |settings| settings.text_scale = value)
        });
        let motion = toggle("Reduce motion", settings.reduce_motion, |on, _, cx| {
            change(cx, |settings| settings.reduce_motion = on);
        });
        let appearance = [
            row("Theme", None, theme, cx).into_any_element(),
            row("Accent colour", accent_name.map(Into::into), accent, cx).into_any_element(),
            row("Text size", None, size, cx).into_any_element(),
            row("Reduce motion", None, motion, cx).into_any_element(),
        ];
        let behaviour = self.window_rows(&settings, cx);
        div()
            .flex()
            .flex_col()
            .gap(dp(24.0))
            .child(group(None, appearance, cx))
            .child(group(Some("Window"), behaviour, cx))
            .into_any_element()
    }
}

/// *Like Windows* by name with its colour, then a dot for each accent of the
/// app's own; the chosen one is ringed.
fn accent_choices(accents: Vec<(AccentChoice, &'static str, Hsla)>, chosen: AccentChoice, cx: &App) -> Div {
    let t = tokens(cx);
    let choices = accents.into_iter().map(|(choice, name, color)| {
        let on = choice == chosen;
        let ring = t.focus_ring_inside();
        let button = div()
            .id(name)
            .role(Role::RadioButton)
            .aria_label(format!("Accent colour: {name}"))
            .aria_selected(on)
            .focusable()
            .tab_stop(true)
            .h(dp(34.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .focus_visible(move |s| s.shadow(ring))
            .on_click(move |_, _, cx| change(cx, |settings| settings.accent = choice));
        let dot = div().flex_none().rounded_full().bg(color);
        if choice == AccentChoice::Windows {
            return button
                .gap(dp(8.0))
                .px(dp(12.0))
                .mr(dp(6.0))
                .border_2()
                .border_color(if on { t.fg } else { t.border })
                .text_support()
                .child(dot.size(dp(16.0)))
                .child(name)
                .test_support();
        }
        button
            .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
            .size(dp(34.0))
            .child(
                div()
                    .size(dp(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .when(on, |ringed| ringed.border_2().border_color(t.fg))
                    .child(dot.size(dp(22.0))),
            )
            .test_support()
    });
    div().flex().items_center().gap(dp(2.0)).children(choices)
}
