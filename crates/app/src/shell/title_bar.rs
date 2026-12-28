//! The title bar: the logo, the name and the window buttons. There are no tabs.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::window_controls::window_controls;
use crate::theme::{TITLE_BAR, TextRole as _, dp, tokens};
use crate::ui::logo;

/// `sample` says that the data is invented.
pub fn title_bar(sample: bool, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let t = tokens(cx);
    div()
        .id("title-bar")
        .flex_none()
        .flex()
        .items_center()
        .h(dp(TITLE_BAR))
        .pl(dp(18.0))
        // What is left of the buttons is where the window is dragged.
        .child(
            div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .gap(dp(12.0))
                .text_support()
                .window_control_area(WindowControlArea::Drag)
                .child(logo(18.0, t.accent_text))
                .child("UDM")
                .when(sample, |bar| bar.child(div().text_color(t.fg_muted).child("Sample data"))),
        )
        .child(window_controls(window, cx))
}
