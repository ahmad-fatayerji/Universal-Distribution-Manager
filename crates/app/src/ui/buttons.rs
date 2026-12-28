use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::*;
use udm_api::CollectionId;

use crate::nav::{self, ItemTab, Page};
use crate::theme::{TextRole as _, dp, tokens};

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
        .children(left.map(|button| button.h(dp(36.0))))
        .child(div().flex_1())
        .children(right.into_iter().map(|button| button.h(dp(36.0))))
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
            .text_color(tokens(cx).secondary)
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
        .children(buttons.into_iter().map(|button| button.h(dp(36.0))))
        .into_any_element()
}

/// The one main action of a page, for [`super::PageHeader::action`].
pub fn main_button(id: &'static str, label: &'static str) -> Button {
    Button::new(id).primary().label(label).h(dp(36.0))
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

/// The quiet arrow at the end of a row or card on another page, which leads to
/// the folder it is about. `name` is the folder's.
pub fn show_item(id: impl Into<ElementId>, item: CollectionId, tab: ItemTab, name: &str) -> Button {
    Button::new(id)
        .ghost()
        .icon(Icons::ChevronRight)
        .accessibility_label(format!("Show in library: {name}"))
        .tooltip("Show in library")
        .on_click(move |_, window, cx| nav::go(Page::Item { id: item, tab }, window, cx))
}
