//! Pieces that several flows draw the same way.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::select::{SearchableVec, SelectItem, SelectState};
use gpui_kit::component::{Disableable as _, Icon, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, Failure};

use super::file_list::FileList;
use crate::nav::{self, ItemTab, Page};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{Tone, card};

/// One entry of a drop-down.
#[derive(Clone)]
pub struct Choice<V: Clone> {
    pub value: V,
    pub title: SharedString,
}

impl<V: Clone + PartialEq> SelectItem for Choice<V> {
    type Value = V;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &V {
        &self.value
    }
}

pub type Choices<V> = Entity<SelectState<SearchableVec<Choice<V>>>>;

/// The folders of the library to choose from, once they are known.
pub fn library_choices(cx: &App) -> Option<Vec<Choice<CollectionId>>> {
    let store = crate::app::store(cx).read(cx);
    let items = store.library().ready()?;
    Some(items.iter().map(|item| Choice { value: item.id, title: item.name.clone().into() }).collect())
}

/// Body text that a screen reader meets as one piece.
pub fn say(id: &'static str, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div().id(id).role(Role::Label).aria_label(text.clone()).text_body().child(text)
}

/// An icon beside a sentence, for good news and for states.
pub fn headline(icon: Icons, tone: Tone, title: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let title = title.into();
    let t = tokens(cx);
    div()
        .id("headline")
        .role(Role::Status)
        .aria_label(title.clone())
        .flex()
        .items_center()
        .gap(dp(12.0))
        .child(Icon::new(icon).flex_none().size(dp(28.0)).text_color(tone.color(&t)))
        .child(div().min_w_0().text_section_title().child(title))
        .test_support()
}

/// A button that shows or hides something below it.
pub fn disclosure(id: impl Into<ElementId>, label: impl Into<SharedString>, open: bool) -> Button {
    let label: SharedString = label.into();
    let name = format!("{} {label}", if open { "Hide" } else { "Show" });
    Button::new(id)
        .ghost()
        .label(label)
        .icon(if open { Icons::ChevronDown } else { Icons::ChevronRight })
        .accessibility_label(name)
        .h(dp(32.0))
}

/// Closes the dialog and shows the item it was about.
pub fn view_folder(id: CollectionId) -> Button {
    Button::new("view-folder").label("View folder").on_click(move |_, window, cx| show_item(id, window, cx))
}

pub fn show_item(id: CollectionId, window: &mut Window, cx: &mut App) {
    window.close_dialog(cx);
    nav::go(Page::Item { id, tab: ItemTab::Overview }, window, cx);
}

/// One line of a list of changes: a summary that opens to show file names.
pub struct ChangeRow {
    pub id: &'static str,
    pub icon: Icons,
    pub text: String,
    /// Whether any file names are known.
    pub named: bool,
    pub files: Option<Entity<FileList>>,
}

/// Summaries on one surface, each with a button for its file names.
pub fn change_rows(
    rows: Vec<ChangeRow>,
    on_toggle: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Div {
    let t = tokens(cx);
    card(cx).children(rows.into_iter().enumerate().map(|(at, row)| {
        let toggle = on_toggle.clone();
        let open = row.files.is_some();
        let name = format!("{} files: {}", if open { "Hide" } else { "Show" }, row.text);
        div()
            .flex()
            .flex_col()
            .gap(dp(8.0))
            .px(dp(12.0))
            .py(dp(6.0))
            .when(at > 0, |frame| frame.border_t_1().border_color(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(dp(12.0))
                    .child(Icon::new(row.icon).flex_none().size(dp(16.0)).text_color(t.secondary))
                    .child(div().flex_1().min_w_0().text_body().child(row.text))
                    .child(
                        Button::new(row.id)
                            .ghost()
                            .label(if open { "Hide" } else { "Files" })
                            .icon(if open { Icons::ChevronUp } else { Icons::ChevronDown })
                            .accessibility_label(name)
                            .disabled(!row.named)
                            .h(dp(32.0))
                            .on_click(move |_, window, cx| toggle(at, window, cx)),
                    ),
            )
            .children(row.files.map(|files| div().pb(dp(6.0)).child(files)))
    }))
}

/// Tells typing from pasting, dropping and picking, so that a path is looked at
/// once it is complete instead of at every letter.
#[derive(Default)]
pub struct Typing {
    last: Option<PathBuf>,
}

impl Typing {
    /// How long to wait for more before looking at `path`. `None` when it is the
    /// one from last time: a field may announce the same change twice.
    pub fn pause(&mut self, path: Option<&Path>) -> Option<Duration> {
        if self.last.as_deref() == path {
            return None;
        }
        let length = |path: Option<&Path>| path.map_or(0, |path| path.as_os_str().len());
        let one_letter = length(path).abs_diff(length(self.last.as_deref())) <= 1;
        self.last = path.map(Path::to_path_buf);
        Some(if path.is_some() && one_letter { Duration::from_millis(300) } else { Duration::ZERO })
    }
}

/// What a path field says when nothing is where the text points. The general
/// advice for a missing file is about one that was there before.
pub const NOTHING_THERE: &str = "There is nothing at this location. Check the spelling.";

pub fn nothing_there(failure: &Failure) -> Option<&'static str> {
    (failure.kind == udm_api::ErrorKind::NotFound).then_some(NOTHING_THERE)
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
    use std::path::Path;
    use std::time::Duration;

    use super::{Typing, join_names};

    #[test]
    fn only_typing_waits_for_more() {
        let mut typing = Typing::default();
        let mut pause = |text: &str| typing.pause((!text.is_empty()).then(|| Path::new(text)));
        assert_eq!(pause("D:/Games/Tidewater"), Some(Duration::ZERO), "picked or dropped");
        assert_eq!(pause("D:/Games/Tidewater"), None, "said twice");
        assert_eq!(pause("D:/Games/Tidewate"), Some(Duration::from_millis(300)), "one letter removed");
        assert_eq!(pause("D:/Games/Tidewave"), Some(Duration::from_millis(300)), "one letter replaced");
        assert_eq!(pause(""), Some(Duration::ZERO), "emptied");
    }

    #[test]
    fn names_are_joined_as_in_a_sentence() {
        let names = ["a.exe", "b.exe", "c.exe"].map(String::from);
        assert_eq!(join_names(&names[..1]), "a.exe");
        assert_eq!(join_names(&names[..2]), "a.exe and b.exe");
        assert_eq!(join_names(&names), "a.exe, b.exe and c.exe");
    }
}
