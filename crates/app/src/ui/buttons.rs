//! The buttons of the design, and the rows and menu entries built from them.

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, icon};

/// 36 high, neutral.
pub fn neutral_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).caption(label)
}

/// The one button in the accent that a view may have.
pub fn main_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    neutral_button(id, label).primary().font_weight(FontWeight::SEMIBOLD)
}

/// Gets a version, in a row that must not shout: the accent as a tint.
pub fn get_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let t = tokens(cx);
    let tint = ButtonCustomVariant::new(cx).foreground(t.on_tint).hover(t.tint_hover).active(t.tint_border);
    // The variant would thin its own colour out to a fifth.
    neutral_button(id, label).custom(tint).bg(t.tint).border_1().border_color(t.tint_border)
}

/// No fill and no outline until the pointer is on it, muted, with a glyph.
pub fn quiet_button(id: impl Into<ElementId>, glyph: Option<IconName>, label: &'static str, cx: &App) -> Button {
    let t = tokens(cx);
    let id = id.into();
    let group = SharedString::from(id.to_string());
    let button = Button::new(id).ghost().rounded(px(10.0)).h(dp(36.0)).px(dp(12.0)).accessibility_label(label);
    button.group(group.clone()).child(
        div()
            .group_hover(group, move |words| words.text_color(t.fg))
            .flex()
            .items_center()
            .gap(dp(8.0))
            .text_body()
            .text_color(t.fg_muted)
            .font_weight(FontWeight::MEDIUM)
            // In the colour of the words.
            .children(glyph.map(|glyph| Icon::new(glyph).size(dp(16.0))))
            .child(label),
    )
}

/// 44 high: the button of a page or a piece.
#[allow(dead_code)] // For the pages that are built on the folder next.
pub fn big(button: Button) -> Button {
    button.h(dp(44.0)).px(dp(28.0))
}

/// A choice among several: 40 high, with a chevron, `name` saying what is chosen
/// ("Compared with: V1.4.0"). Give it to [`crate::ui::menu::menu`].
#[allow(dead_code)] // For the pages and dialogs that are rebuilt next.
pub fn dropdown(id: impl Into<ElementId>, chosen: impl Into<SharedString>, name: String, cx: &App) -> Button {
    let t = tokens(cx);
    Button::new(id).rounded(px(10.0)).h(dp(40.0)).px(dp(14.0)).accessibility_label(name).child(
        div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(dp(12.0))
            .text_body()
            .child(div().min_w_0().truncate().child(chosen.into()))
            .child(icon(IconName::ChevronDown, 12.0, t.fg_muted)),
    )
}

/// The muted line of the foot as a small button, where it can be changed:
/// `strong` in the text colour, `rest` muted.
#[allow(dead_code)] // For the pages that are built on the folder next.
pub fn line_button(id: impl Into<ElementId>, strong: &str, rest: &str, cx: &App) -> Button {
    let t = tokens(cx);
    let name = format!("{strong} {rest}");
    Button::new(id).ghost().h(dp(24.0)).px(dp(4.0)).ml(dp(-4.0)).max_w_full().accessibility_label(name).child(
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(dp(6.0))
            .text_support()
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(strong.to_string())))
            .child(div().min_w_0().truncate().text_color(t.fg_muted).child(SharedString::from(rest.to_string())))
            .child(icon(IconName::ChevronDown, 12.0, t.fg_muted)),
    )
}

/// The buttons of a dialog are at least that wide, so that short words are easy
/// to hit.
fn answer(button: Button) -> Button {
    button.min_w(dp(104.0))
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
        .gap(dp(12.0))
        .children(left.map(answer))
        .child(div().flex_1())
        .children(right.into_iter().map(answer))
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
        .gap(dp(12.0))
        .child(div().flex_1().min_w(dp(120.0)).children(reason))
        .children(buttons.into_iter().map(answer))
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
