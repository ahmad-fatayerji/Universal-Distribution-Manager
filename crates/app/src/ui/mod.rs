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
pub mod folder;
mod form;
mod icon;
mod job;
mod layout;
mod list;
mod long_page;
pub mod menu;
pub mod page;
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

pub use brand::{Assets, ghost_in_folder, ghost_logo, logo};
pub use buttons::{
    big, dialog_footer, dropdown, explained_footer, get_button, line_button, main_button, neutral_button, quiet_button,
};
pub use confirm::{ConfirmSpec, confirm};
pub use controls::{ButtonExt, dot, key_hint, link, path_line};
pub use data_bar::{DataBar, Segment};
pub use dialog::{answer_footer, dialog_body, dialog_frame, dialog_part, dialog_title, hint};
pub use disclosure::Disclosure;
pub use drop_zone::DropZone;
pub use form::{FormField, answer_option, date_field, text_area, text_input};
pub use icon::{IconButton, icon};
pub use job::{
    cancelled_words, done_line, finished_news, job_title, moves_kept_versions, percent, phase_amounts, progress_line,
    step_label, time_left, who_gets,
};
pub use layout::KeyValueList;
pub use list::{OpenSelected, SelectNext, SelectPrevious, far_step};
pub use long_page::{assume_heights, reveal_line};
pub use reveal::{fade_ends, fade_when_more, reveal_by};
pub use segmented::Segmented;
pub use states::{EmptyState, ErrorNotice, FailureDetails, Notice, SkeletonRows, advice, failure_dialog, sentence};
pub use status::Tone;
pub use tile::Tile;
pub use time::{date_words, day_label, local_day, local_offset_seconds, time_at};
pub use toast::{
    end_offer, place_toasts, toast_done, toast_failed, toast_failure, toast_info, toast_news, toast_offer, toast_open,
    toast_told, toast_undo, toast_warning,
};
pub use toggle::Toggle;

use gpui_kit::App;

/// Key bindings of the shared pieces.
pub fn init(cx: &mut App) {
    list::init(cx);
}
