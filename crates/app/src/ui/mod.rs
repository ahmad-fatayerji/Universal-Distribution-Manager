//! Components shared by every page.

mod brand;
mod buttons;
pub mod chain;
mod confirm;
mod controls;
mod data_bar;
mod dialog;
mod disclosure;
mod drop_zone;
// For the folder, create, offer and apply pages, which are built on it next.
#[allow(dead_code)]
pub mod folder;
mod form;
mod icon;
mod job;
mod layout;
mod list;
mod long_page;
pub mod menu;
pub mod page;
// For the folder and offer pages and the dialogs about people, which are built next.
#[allow(dead_code)]
pub mod person;
mod reveal;
pub mod room;
pub mod seam;
mod segmented;
mod states;
mod status;
#[cfg(test)]
mod tests;
mod tile;
mod time;
mod toast;
mod toggle;
mod version;

pub use brand::{Assets, ghost_logo, logo};
// For the folder, create, offer and apply pages, which are built on it next.
#[allow(unused_imports)]
pub use brand::ghost_in_folder;
pub use buttons::{dialog_footer, explained_footer, get_button, main_button, menu_item, neutral_button, quiet_button};
// For the folder, create, offer and apply pages, which are built on it next.
#[allow(unused_imports)]
pub use buttons::{big, dropdown, line_button};
pub use confirm::{ConfirmSpec, confirm};
pub use controls::{ButtonExt, dot, key_hint, link, section_label};
pub use data_bar::{DataBar, Segment};
pub use dialog::{answer_footer, dialog_body, dialog_frame, dialog_part, dialog_title, hint};
pub use disclosure::Disclosure;
pub use drop_zone::DropZone;
pub use form::{FormField, PathChanged, PathField, answer_option, date_field, text_area, text_input};
pub use icon::{IconButton, icon};
pub use job::{
    JobProgressBar, cancelled_words, done_line, finished_news, job_title, moves_kept_versions, percent, phase_amounts,
    step_label, time_left, who_gets,
};
// For the folder, create, offer and apply pages, which are built on it next.
#[allow(unused_imports)]
pub use job::progress_line;
pub use layout::{KeyValueList, page_body};
pub use list::{OpenSelected, SelectNext, SelectPrevious, far_step};
// For the folder, create, offer and apply pages, which are built on it next.
#[allow(unused_imports)]
pub use list::Row;
pub use long_page::{assume_heights, long_page, reveal_line};
pub use reveal::{fade_when_more, reveal_by};
pub use segmented::Segmented;
pub use states::{EmptyState, ErrorNotice, FailureDetails, Notice, SkeletonRows, advice, sentence};
pub use status::Tone;
pub use tile::Tile;
pub use time::{date_words, day_label, local_day, local_offset_seconds, time_at};
pub use toast::{
    toast_done, toast_failed, toast_failure, toast_info, toast_news, toast_open, toast_told, toast_warning,
};
pub use toggle::Toggle;
pub use version::{VersionTitle, channel_name};

use gpui_kit::App;

/// Key bindings of the shared pieces.
pub fn init(cx: &mut App) {
    list::init(cx);
}
