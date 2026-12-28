use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, Selectable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::nav::{self, Destination};
use crate::theme::{SIDEBAR_WIDTH, TextRole as _, dp, tokens};

fn icon(destination: Destination) -> Icons {
    match destination {
        Destination::Library => Icons::Library,
        Destination::Friends => Icons::Users,
        Destination::Transfers => Icons::ArrowDownUp,
        Destination::Settings => Icons::Settings,
    }
}

/// The four destinations. The selected one is filled, bold and marked at its
/// edge, so selection never rests on colour alone.
pub fn sidebar(selected: Option<Destination>, transfers: usize, cx: &App) -> impl IntoElement + use<> {
    let t = tokens(cx);
    div()
        .id("sidebar")
        .role(Role::Navigation)
        .aria_label("Main")
        .flex()
        .flex_col()
        .flex_none()
        .w(dp(SIDEBAR_WIDTH))
        .h_full()
        .gap(dp(4.0))
        .p(dp(12.0))
        .bg(t.surface)
        .border_r_1()
        .border_color(t.border)
        .children(Destination::ALL.map(|destination| {
            let active = selected == Some(destination);
            let count = (destination == Destination::Transfers && transfers > 0).then_some(transfers);
            let name = match count {
                Some(count) => format!("{}, {count} active", destination.label()),
                None => destination.label().to_string(),
            };
            Button::new(destination.label())
                .ghost()
                .selected(active)
                .aria_selected(active)
                .accessibility_label(name)
                .w_full()
                .h(dp(36.0))
                .px(dp(0.0))
                .child(
                    div()
                        .flex()
                        .w_full()
                        .h_full()
                        .items_center()
                        .gap(dp(10.0))
                        .pr(dp(8.0))
                        .child(div().w(dp(3.0)).h(dp(18.0)).rounded_full().when(active, |mark| mark.bg(t.primary)))
                        .child(Icon::new(icon(destination)).size(dp(18.0)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_body()
                                .when(active, |label| label.font_weight(FontWeight::SEMIBOLD))
                                .child(destination.label()),
                        )
                        .children(count.map(|count| {
                            div()
                                .min_w(dp(20.0))
                                .px(dp(4.0))
                                .rounded_full()
                                .bg(t.primary)
                                .text_color(t.on_primary)
                                .text_badge()
                                .text_center()
                                .child(count.to_string())
                        })),
                )
                .on_click(move |_, window, cx| nav::go(destination.page(), window, cx))
        }))
}
