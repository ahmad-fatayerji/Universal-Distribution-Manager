//! What a long list needs, of which only the visible lines exist.

use gpui_kit::*;

use super::reveal::reveal_by;

/// Assumes the height of a row for every line of `list` that was not drawn yet.
/// Without it a list knows only what was drawn: the scrollbar is too large, and a
/// fast scroll stops far from the end. The list forgets it with every new line and
/// every new width, so call it after either.
pub fn assume_heights(list: &ListState) {
    let _same_list = list.clone().with_uniform_item_height(px(44.0));
}

/// Laid over a line of a long list, which must be `relative`: scrolls once
/// so that the line is seen, then calls `done`.
pub fn reveal_line(list: &ListState, done: impl FnOnce(&mut App) + 'static) -> impl IntoElement {
    let list = list.clone();
    canvas(
        move |bounds, window, cx| {
            // The list is being laid out and cannot be asked; what clips the
            // line is exactly what can be seen of the page.
            let by = reveal_by(bounds, window.content_mask().bounds, window);
            // This frame is already placed; the next one shows it.
            window.defer(cx, move |window, cx| {
                list.scroll_by(-by);
                window.refresh();
                done(cx);
            });
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full()
}
