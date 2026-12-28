use gpui_kit::component::button::Button;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::ButtonExt;

/// The button row of a dialog: an optional button on the left (Back), the
/// others on the right with the primary one last.
pub fn dialog_footer(left: Option<Button>, right: impl IntoIterator<Item = Button>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .w_full()
        .items_center()
        .justify_end()
        .gap(dp(8.0))
        .children(left.map(ButtonExt::sized))
        .child(div().flex_1())
        .children(right.into_iter().map(ButtonExt::sized))
        .into_any_element()
}

/// A [`dialog_footer`] that says beside the buttons why the main one, which comes
/// last, cannot be pressed yet. The buttons go below a reason that needs the room.
pub fn explained_footer(
    reason: Option<impl Into<SharedString>>,
    buttons: impl IntoIterator<Item = Button>,
    cx: &App,
) -> AnyElement {
    let reason = reason.map(|reason| {
        let reason: SharedString = reason.into();
        div()
            .id("footer-reason")
            .role(Role::Status)
            .aria_label(reason.clone())
            .text_support()
            .text_color(tokens(cx).fg_muted)
            .child(reason)
    });
    div()
        .flex()
        .flex_wrap()
        .w_full()
        .items_center()
        .justify_end()
        .gap(dp(8.0))
        .child(div().flex_1().min_w(dp(160.0)).children(reason))
        .children(buttons.into_iter().map(ButtonExt::sized))
        .into_any_element()
}

/// A menu entry as high as every other control; the library's own are lower.
/// Add `.on_click(..)`, or `.action(..)` for one that has a shortcut to show.
pub fn menu_item(label: impl Into<SharedString>) -> PopupMenuItem {
    let label = label.into();
    let name = label.clone();
    PopupMenuItem::element(move |_, _| {
        div().h(dp(32.0)).min_w(dp(132.0)).flex().items_center().text_body().child(label.clone())
    })
    .accessibility_label(name)
}
