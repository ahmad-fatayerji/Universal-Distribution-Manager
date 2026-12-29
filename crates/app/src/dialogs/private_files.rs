//! "2 files look private": asked once, before anybody can get a folder. The page
//! that asks makes the view and waits for [`Agreed`].

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{CollectionId, RelPath, format};

use super::{DialogView, close_button};
use crate::flows::file_list::FileList;
use crate::nav::{self, ItemTab, Place};
use crate::theme::{TextRole as _, tokens};
use crate::ui::{ButtonExt as _, dialog_body, dialog_footer};

/// How many are named before *Review files* lists all of them.
const NAMED: usize = 3;

/// They go out with the folder as well.
pub struct Agreed;

impl EventEmitter<Agreed> for PrivateFilesDialog {}

pub struct PrivateFilesDialog {
    item: CollectionId,
    files: Vec<RelPath>,
    /// All of them, in place of the question.
    list: Option<Entity<FileList>>,
    /// The harmless answer: `Enter` must not offer what nobody has looked at.
    first: FocusHandle,
}

impl PrivateFilesDialog {
    pub fn new(item: CollectionId, files: Vec<RelPath>, cx: &mut Context<Self>) -> Self {
        Self { item, files, list: None, first: cx.focus_handle() }
    }

    fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list = Some(cx.new(|cx| FileList::of_paths("Files that look private", &self.files, cx)));
        self.first.focus(window, cx);
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list = None;
        self.first.focus(window, cx);
        cx.notify();
    }
}

/// `saves/slot1.sav, logs/crash.log and 4 others`
fn named(files: &[RelPath]) -> String {
    let shown: Vec<&str> = files.iter().take(NAMED).map(RelPath::as_str).collect();
    match (files.len() - shown.len(), shown.split_last()) {
        (0, Some((last, before))) if !before.is_empty() => format!("{} and {last}", before.join(", ")),
        (0, _) => shown.concat(),
        (more, _) => format!("{} and {}", shown.join(", "), format::plural(more as u64, "other", "others")),
    }
}

impl DialogView for PrivateFilesDialog {
    fn title(&self, _: &App) -> SharedString {
        match self.files.len() {
            1 => "1 file looks private".into(),
            several => format!("{} files look private", format::count(several as u64)).into(),
        }
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.list.is_some() {
            let item = self.item;
            let files = Button::new("open-files").caption("Leave files out…").on_click(move |_, window, cx| {
                nav::go(Place::Folder { id: item, tab: ItemTab::Files }, window, cx);
            });
            let back = Button::new("back-to-question")
                .primary()
                .caption("Back")
                .track_focus(&self.first)
                .on_click(cx.listener(|dialog, _, window, cx| dialog.back(window, cx)));
            return dialog_footer(None, [files, back]);
        }
        let review = Button::new("review-files")
            .caption("Review files")
            .track_focus(&self.first)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.review(window, cx)));
        let offer =
            Button::new("offer-anyway").primary().caption("Offer anyway").on_click(cx.listener(|_, _, window, cx| {
                window.close_dialog(cx);
                cx.emit(Agreed);
            }));
        dialog_footer(Some(review), [close_button("Cancel"), offer])
    }

    fn initial_focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.first.clone())
    }

    fn width(&self) -> f32 {
        560.0
    }
}

impl Render for PrivateFilesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = match &self.list {
            Some(_) => "They are part of the folder. What you leave out stays on this PC and is not part of a version."
                .to_string(),
            None if self.files.len() == 1 => {
                format!("{}. It is offered too, unless you leave it out.", named(&self.files))
            }
            None => format!("{}. They are offered too, unless you leave them out.", named(&self.files)),
        };
        let words = div().text_body().text_color(tokens(cx).fg_muted).child(words);
        dialog_body().child(words).children(self.list.clone())
    }
}

#[cfg(test)]
mod tests {
    use udm_api::RelPath;

    use super::named;

    #[test]
    fn a_few_files_are_named_and_the_others_counted() {
        let files: Vec<RelPath> =
            ["a.sav", "b.log", "c.txt", "d.ini", "e.ini"].map(|path| RelPath::parse(path).expect("a path")).to_vec();
        assert_eq!(named(&files[..1]), "a.sav");
        assert_eq!(named(&files[..2]), "a.sav and b.log");
        assert_eq!(named(&files[..3]), "a.sav, b.log and c.txt");
        assert_eq!(named(&files[..4]), "a.sav, b.log, c.txt and 1 other");
        assert_eq!(named(&files), "a.sav, b.log, c.txt and 2 others");
    }
}
