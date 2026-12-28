//! Components shared by every page.

mod brand;
mod buttons;
mod card;
mod confirm;
mod controls;
mod data_bar;
mod dialog;
mod disclosure;
mod drop_zone;
mod form;
mod icon;
mod job;
mod layout;
mod list;
mod long_page;
mod reveal;
mod segmented;
mod states;
mod status;
#[cfg(test)]
mod tests;
mod time;
mod toast;
mod version;

pub use brand::watermark;
pub use buttons::{dialog_footer, explained_footer, menu_item};
pub use card::ActionCard;
pub use confirm::{ConfirmSpec, confirm};
pub use controls::{ButtonExt, dot, key_hint, link, section_label};
pub use data_bar::{DataBar, Segment};
pub use dialog::{answer_footer, dialog_body, dialog_frame, dialog_part, dialog_title, hint};
pub use disclosure::Disclosure;
pub use drop_zone::DropZone;
pub use form::{FormField, PathChanged, PathField, text_input};
pub use icon::{IconButton, icon};
pub use job::{
    JobProgressBar, cancelled_words, finished_news, job_title, moves_kept_versions, percent, phase_amounts,
    phase_label, step_label,
};
pub use layout::{KeyValueList, card, page_body};
pub use list::{OpenSelected, Row, SelectNext, SelectPrevious, surface};
pub use long_page::{assume_heights, long_page, reveal_line};
pub use reveal::{fade_when_more, reveal_by};
pub use segmented::Segmented;
pub use states::{EmptyState, ErrorNotice, FailureDetails, Notice, SkeletonRows, advice};
pub use status::Tone;
pub use time::{date_words, day_label, local_day, local_offset_seconds, time_at};
pub use toast::{toast_failure, toast_info, toast_news, toast_open, toast_warning};
pub use version::{CHANNELS, VersionTitle, channel_name};

use gpui_kit::App;

/// Key bindings of the shared pieces.
pub fn init(cx: &mut App) {
    list::init(cx);
}
