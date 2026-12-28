//! The pages that are not rebuilt yet stand under a bar with the way back and
//! their name, and otherwise look as they did in their tab or panel.

use gpui_kit::*;

use super::pages::View;
use crate::nav::Place;
use crate::theme::{CONTENT_WIDTH, dp};
use crate::ui::folder::travel;
use crate::ui::page::{Switcher, tab_head};
use crate::ui::room::Room;

pub fn old_frame(
    place: &Place,
    name: SharedString,
    view: &View,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let room = Room::of(window);
    travel::forget(cx);
    let switcher = match place {
        Place::Folder { id, .. } => Some(Switcher { current: Some(*id) }),
        _ => None,
    };
    let head = tab_head(&room, true, name, None, switcher, window, cx);
    // The former panels were narrow; here they are as wide as a column.
    let narrow = matches!(view, View::Friends(_) | View::Activity(_));
    // Cached, so that the frame around the content never redraws it.
    let content = view.any().cached(StyleRefinement::default().size_full());
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(div().flex_none().flex().h(dp(52.0)).px(dp(room.edge - 14.0)).child(head))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .justify_center()
                .child(div().h_full().w_full().max_w(dp(if narrow { CONTENT_WIDTH } else { 4000.0 })).child(content)),
        )
}
