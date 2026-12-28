//! How the app looks.

use gpui_kit::*;
use udm_api::{TextScale, ThemeChoice};

use super::choices::choices;
use super::rows::{group, row, toggle};
use super::{change, current};
use crate::store::StoreEvent;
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
        let sizes = [(TextScale::Normal, "Normal"), (TextScale::Large, "Large"), (TextScale::Larger, "Larger")];
        let size = choices("Text size", &sizes, settings.text_scale, |value, _, cx| {
            change(cx, |settings| settings.text_scale = value)
        });
        let motion = toggle("Reduce motion", settings.reduce_motion, |on, _, cx| {
            change(cx, |settings| settings.reduce_motion = on);
        });
        let appearance = [
            row("Theme", None, theme, cx).into_any_element(),
            row("Text size", None, size, cx).into_any_element(),
            row("Reduce motion", None, motion, cx).into_any_element(),
        ];
        group(None, appearance, cx).into_any_element()
    }
}
