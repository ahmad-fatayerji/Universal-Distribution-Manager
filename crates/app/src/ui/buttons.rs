//! The buttons of the design, and the rows and menu entries built from them.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt, icon};

/// 36 high, neutral.
pub fn neutral_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).label(label).rounded(px(10.0)).h(dp(36.0)).px(dp(18.0)).font_weight(FontWeight::MEDIUM)
}

/// The one button in the accent that a view may have.
pub fn main_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    neutral_button(id, label).primary().font_weight(FontWeight::SEMIBOLD)
}

/// No fill and no outline until the pointer is on it, muted, with a glyph.
pub fn quiet_button(id: impl Into<ElementId>, glyph: Option<IconName>, label: &'static str, cx: &App) -> Button {
    let t = tokens(cx);
    let button = Button::new(id).ghost().rounded(px(10.0)).h(dp(36.0)).px(dp(12.0)).accessibility_label(label);
    button.child(
        div()
            .flex()
            .items_center()
            .gap(dp(8.0))
            .text_color(t.fg_muted)
            .font_weight(FontWeight::MEDIUM)
            .children(glyph.map(|glyph| icon(glyph, 16.0, t.fg_muted)))
            .child(label),
    )
}

/// 44 high: the button of a page or a piece.
#[allow(dead_code)] // For the pages that are built on the folder next.
pub fn big(button: Button) -> Button {
    button.h(dp(44.0)).px(dp(28.0))
}

/// The muted line of the foot as a small button, where it can be changed:
/// `strong` in the text colour, `rest` muted.
#[allow(dead_code)] // For the pages that are built on the folder next.
pub fn line_button(id: impl Into<ElementId>, strong: &str, rest: &str, cx: &App) -> Button {
    let t = tokens(cx);
    Button::new(id).ghost().h(dp(24.0)).px(dp(4.0)).ml(dp(-4.0)).accessibility_label(format!("{strong} {rest}")).child(
        div()
            .flex()
            .items_center()
            .gap(dp(6.0))
            .text_support()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(strong.to_string())))
            .child(div().text_color(t.fg_muted).child(SharedString::from(rest.to_string())))
            .child(icon(IconName::ChevronDown, 12.0, t.fg_muted)),
    )
}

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
        div().h(dp(36.0)).min_w(dp(132.0)).flex().items_center().text_body().child(label.clone())
    })
    .accessibility_label(name)
}
