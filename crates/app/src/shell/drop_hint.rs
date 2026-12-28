use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};

/// The window is a hover group, so that dragging files over any part of it shows
/// the hint, without a redraw of the page.
pub const GROUP: &str = "window";

/// After a key was pressed, nothing counts as being under the pointer until the
/// mouse moves in the window, and Windows does not report that while files are
/// dragged in from elsewhere: the drop would land nowhere. So it is said here.
pub fn take_the_pointer(drag: &DragMoveEvent<ExternalPaths>, window: &mut Window, cx: &mut App) {
    if window.last_input_was_keyboard() {
        let moved = PlatformInput::MouseMove(drag.event.clone());
        window.defer(cx, move |window, cx| {
            window.dispatch_event(moved, cx);
        });
    }
}

/// Covers the window while files are dragged over it and says what dropping does.
pub fn drop_hint(cx: &App) -> impl IntoElement + use<> {
    let t = tokens(cx);
    div()
        .id("drop-hint")
        .absolute()
        .inset_0()
        .p(dp(16.0))
        .bg(t.bg.opacity(0.85))
        .invisible()
        .group_drag_over::<ExternalPaths>(GROUP, |style| style.visible())
        .child(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .border_2()
                .border_dashed()
                .border_color(t.accent)
                .child(
                    // Solid, so that the page behind does not shine through the text.
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(dp(8.0))
                        .p(dp(24.0))
                        .rounded(px(8.0))
                        .bg(t.surface)
                        .border_1()
                        .border_color(t.border)
                        .child(Icon::new(Icons::FolderPlus).size(dp(32.0)).text_color(t.accent))
                        .child(div().text_section_title().child("Drop to open"))
                        .child(
                            div()
                                .text_support()
                                .text_color(t.fg_muted)
                                .child("A folder, a patch or an add-on. Two folders make a patch."),
                        ),
                ),
        )
}
