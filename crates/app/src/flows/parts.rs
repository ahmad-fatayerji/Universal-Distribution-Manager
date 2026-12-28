//! Small pieces that several flows draw the same way.

use gpui_kit::component::button::Button;
use gpui_kit::{TestSupportExt as _, *};

use crate::nav::{self, ItemTab, Place};
use crate::theme::{TextRole as _, dp, tokens};

/// Body text that a screen reader meets as one piece.
pub fn say(id: &'static str, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div().id(id).role(Role::Label).aria_label(text.clone()).text_body().child(text)
}

/// How something ended, in one big line of a page.
pub fn headline(id: &'static str, text: SharedString) -> impl IntoElement {
    div().id(id).role(Role::Status).aria_label(text.clone()).text_page_title().child(text).test_support()
}

/// What came of it at the left, and what can be done next at the right, or below
/// where there is no room.
pub fn outcome(said: impl IntoElement, buttons: impl IntoIterator<Item = Button>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(dp(16.0))
        .child(div().flex_1().min_w(dp(260.0)).child(said))
        .child(div().flex().flex_none().gap(dp(8.0)).children(buttons))
}

/// Buttons at the end of a page's part, the main one last.
pub fn button_row(buttons: impl IntoIterator<Item = Button>) -> Div {
    div().flex().flex_wrap().justify_end().gap(dp(8.0)).children(buttons)
}

/// A secondary line.
pub fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_support().text_color(tokens(cx).fg_muted).child(text.into())
}

/// Closes the dialog and shows the folder it was about.
pub fn show_folder(id: udm_api::CollectionId, window: &mut Window, cx: &mut App) {
    gpui_kit::component::WindowExt::close_dialog(window, cx);
    nav::go(Place::Folder { id, tab: ItemTab::default() }, window, cx);
}

/// "a.exe", "a.exe and b.exe", "a.exe, b.exe and c.exe"
pub fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [name] => name.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::join_names;

    #[test]
    fn names_are_joined_as_in_a_sentence() {
        let names = ["a.exe", "b.exe", "c.exe"].map(String::from);
        assert_eq!(join_names(&names[..1]), "a.exe");
        assert_eq!(join_names(&names[..2]), "a.exe and b.exe");
        assert_eq!(join_names(&names), "a.exe, b.exe and c.exe");
    }
}
