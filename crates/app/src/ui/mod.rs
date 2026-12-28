//! Components shared by every page. `--page gallery` shows them all.

mod buttons;
mod confirm;
mod data_bar;
mod dialog;
mod form;
mod job;
mod layout;
mod long_page;
mod reveal;
mod states;
mod status;
mod steps;
mod tile;
mod time;
mod version;

pub use buttons::{dialog_footer, explained_footer, main_button, menu_item, show_item};
pub use confirm::{ConfirmSpec, confirm};
pub use data_bar::{DataBar, Segment};
pub use dialog::{answer_footer, dialog_body, dialog_part, hint};
pub use form::{FormField, PathChanged, PathField, PathKind, text_input};
pub use job::{
    JobProgressBar, JobRow, cancelled_words, finished_news, job_title, percent, phase_amounts, phase_label, step_label,
};
pub use layout::{KeyValueList, PageHeader, Section, SettingRow, card, page_body, rows};
pub use long_page::{long_page, reveal_line};
pub use reveal::{fade_when_more, reveal_by};
pub use states::{EmptyState, ErrorNotice, Notice, SkeletonRows};
pub use status::{StatusBadge, Tone};
pub use steps::Steps;
pub use tile::IconTile;
pub use time::{day_at, day_label, local_day, local_offset_seconds, time_at};
pub use version::{VersionArrow, VersionTitle};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, SharedString, Styled as _, Window};
use udm_api::Failure;

use crate::nav::{Dialog, Page};
use crate::theme::dp;

/// A short confirmation that goes away by itself. Only for things that worked.
pub fn toast(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    window.push_notification(Notification::success(text), cx);
}

/// News that needs no answer.
pub fn toast_info(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    window.push_notification(Notification::info(text), cx);
}

/// News with a page to look at. It goes away by itself as well: that page, and the
/// library, go on saying it.
pub fn toast_news(window: &mut Window, cx: &mut App, text: impl Into<SharedString>, page: Page) {
    let note = Notification::info(text).action(move |_, _, cx| {
        Button::new("view").label("View").h(dp(32.0)).on_click(cx.listener(move |note, _, window, cx| {
            note.dismiss(window, cx);
            crate::nav::go(page, window, cx);
        }))
    });
    window.push_notification(note.autohide(true), cx);
}

/// Something that waits to be opened. It stays until it is answered: nothing else
/// says it.
pub fn toast_open(window: &mut Window, cx: &mut App, text: impl Into<SharedString>, dialog: Dialog) {
    let note = Notification::info(text).action(move |_, _, cx| {
        let dialog = dialog.clone();
        Button::new("open").label("Open").h(dp(32.0)).on_click(cx.listener(move |note, _, window, cx| {
            note.dismiss(window, cx);
            crate::nav::open_dialog(dialog.clone(), window, cx);
        }))
    });
    window.push_notification(note, cx);
}

/// Something that finished, but not well.
pub fn toast_warning(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    window.push_notification(dismissible(Notification::warning(text)), cx);
}

/// A failure that stays until the user dismisses it.
pub fn toast_failure(window: &mut Window, cx: &mut App, failure: &Failure) {
    let note = Notification::error(failure.advice.clone()).title(failure.title.clone());
    window.push_notification(dismissible(note), cx);
}

/// With a button of its own: the toast's close button shows only under the mouse.
fn dismissible(note: Notification) -> Notification {
    note.action(|_, _, cx| {
        Button::new("dismiss")
            .label("Dismiss")
            .h(dp(32.0))
            .on_click(cx.listener(|note, _, window, cx| note.dismiss(window, cx)))
    })
}
