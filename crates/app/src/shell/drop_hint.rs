use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};

/// The window is a hover group, so that dragging files over any part of it shows
/// the hint, without a redraw of the page.
pub const GROUP: &str = "window";

/// Covers the window while files are dragged over it and says what dropping does.
pub fn drop_hint(cx: &App) -> impl IntoElement + use<> {
    let t = tokens(cx);
    div()
        .id("drop-hint")
        .absolute()
        .inset_0()
        .p(dp(16.0))
        .bg(t.background.opacity(0.85))
        .invisible()
        .group_drag_over::<ExternalPaths>(GROUP, |style| style.visible())
        .child(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(dp(10.0))
                .border_2()
                .border_dashed()
                .border_color(t.link)
                .child(
                    // Solid, so that the page behind does not shine through the text.
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(dp(8.0))
                        .p(dp(24.0))
                        .rounded(dp(10.0))
                        .bg(t.surface)
                        .border_1()
                        .border_color(t.border)
                        .child(Icon::new(Icons::FolderPlus).size(dp(40.0)).text_color(t.link))
                        .child(div().text_section_title().child("Drop to open"))
                        .child(
                            div().text_body().text_color(t.secondary).child(
                                "A folder is added to your library. Patches and add-ons are shown to you first.",
                            ),
                        ),
                ),
        )
}
