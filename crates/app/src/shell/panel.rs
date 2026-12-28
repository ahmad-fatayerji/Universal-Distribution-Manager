//! The one side panel at the right: a title, a close button and its content.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::*;

use super::Shell;
use crate::motion::slide_in;
use crate::nav::Panel;
use crate::theme::{dp, tokens, window_size};
use crate::ui::IconButton;

const WIDTH: f32 = crate::theme::PANEL_WIDTH;

impl Shell {
    pub(super) fn side_panel(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let panel = self.panel?;
        let content: AnyView = match panel {
            Panel::People => self.people.clone()?.into(),
            Panel::Activity => self.activity.clone()?.into(),
        };
        let t = tokens(cx);
        // Larger text makes it wider, but never more than half the window.
        let width = dp(WIDTH).to_pixels(window.rem_size()).min(px(window_size(window).0 * 0.5));
        let heading = div()
            .id("panel-title")
            .role(Role::Heading)
            .aria_label(panel.title())
            .text_size(dp(16.))
            .line_height(dp(24.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(panel.title());
        Some(slide_in(
            // Comes in again when the other panel takes its place.
            panel.title(),
            div()
                .id("side-panel")
                .role(Role::Complementary)
                .aria_label(panel.title())
                .flex_none()
                .flex()
                .flex_col()
                .w(width)
                .h_full()
                .min_h_0()
                .border_l_1()
                .border_color(t.border)
                .bg(t.bg)
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pl(dp(16.))
                        .pr(dp(8.))
                        .h(dp(48.))
                        .child(heading)
                        .child(
                            IconButton::new("close-panel", IconName::X, format!("Close {}", panel.title()))
                                .small()
                                .on_click(cx.listener(|shell, _, window, cx| shell.close_panel(window, cx))),
                        ),
                )
                .child(div().flex_1().min_h_0().child(content))
                .test_support(),
            24.,
        ))
    }
}
