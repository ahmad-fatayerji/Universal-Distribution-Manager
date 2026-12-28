//! What every dialog is made of, so that the flows and the dialogs about people
//! and versions look alike.

use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ErrorNotice, dialog_footer, explained_footer};

/// The box of every dialog, as Veil's: in the middle of the window, 24 around
/// what is in it. It closes with its own buttons and Escape, never by a click
/// beside it, which would throw away what was typed.
pub fn dialog_frame(dialog: Dialog, cx: &App) -> Dialog {
    dialog
        .centered()
        .overlay_closable(false)
        .close_button(false)
        .rounded(px(12.0))
        .bg(tokens(cx).surface_raised)
        .px(dp(24.0))
        .pt(dp(20.0))
        .pb(dp(24.0))
}

/// "Add folder", "Go back to V1.4.0"
pub fn dialog_title(title: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().text_page_title().child(title.into())
}

/// The column of a dialog's body.
pub fn dialog_body() -> Div {
    div().flex().flex_col().gap(dp(16.0))
}

/// A question or a titled part of a dialog, with its answers below. Smaller than
/// the title of the dialog, which is the size of a page's `Section`.
pub fn dialog_part(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Stateful<Div> {
    let title = title.into();
    div().id(id).flex().flex_col().gap(dp(8.0)).child(
        div()
            .id("part-title")
            .role(Role::Heading)
            .aria_level(2)
            .aria_label(title.clone())
            .text_body()
            .font_weight(FontWeight::SEMIBOLD)
            .child(title),
    )
}

/// Supporting text below what it explains.
pub fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_support().text_color(tokens(cx).fg_muted).child(text.into())
}

/// The buttons of a dialog. What went wrong is said right above them, where it
/// is seen wherever the body is scrolled to. `reason` is why the main button,
/// which comes last, cannot be pressed yet.
pub fn answer_footer(
    refused: Option<ErrorNotice>,
    reason: Option<&'static str>,
    buttons: impl IntoIterator<Item = Button>,
    cx: &App,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(dp(12.0))
        .children(refused)
        .child(match reason {
            Some(reason) => explained_footer(Some(reason), buttons, cx),
            None => dialog_footer(None, buttons),
        })
        .into_any_element()
}
