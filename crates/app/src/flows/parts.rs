//! Small pieces that several flows draw the same way.

use gpui_kit::*;
use udm_api::format;

use crate::nav::{self, ItemTab, Place};
use crate::theme::{TextRole as _, tokens};

/// Body text that a screen reader meets as one piece.
pub fn say(id: &'static str, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div().id(id).role(Role::Label).aria_label(text.clone()).text_body().child(text)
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

/// "212 files replaced" and "70 added": the first number says of what, and what
/// did not happen is left out.
pub fn file_counts(counts: &[(u64, &str)]) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for (count, what) in counts.iter().filter(|(count, _)| *count > 0) {
        let count = if parts.is_empty() { format::plural(*count, "file", "files") } else { format::count(*count) };
        parts.push(format!("{count} {what}"));
    }
    parts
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
