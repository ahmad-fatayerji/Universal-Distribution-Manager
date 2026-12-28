use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Channel, VersionLabel};

use super::date_words;
use crate::theme::{TextRole as _, tokens};

/// How finished a version is meant to be, in the words used everywhere.
pub const CHANNELS: [(Channel, &str); 3] =
    [(Channel::Stable, "Stable"), (Channel::Development, "Development"), (Channel::Nightly, "Nightly")];

pub fn channel_name(channel: Channel) -> &'static str {
    CHANNELS.iter().find(|(known, _)| *known == channel).map_or("Another channel", |(_, name)| *name)
}

/// A version's name over its labelled date. An unknown name is secondary text.
/// One line each, cut off with an ellipsis; [`Self::wrap`] where there is room.
#[derive(IntoElement)]
pub struct VersionTitle {
    version: VersionLabel,
    wrap: bool,
}

impl VersionTitle {
    pub fn new(version: VersionLabel) -> Self {
        Self { version, wrap: false }
    }

    /// Shows a long name on up to three lines.
    pub fn wrap(mut self) -> Self {
        self.wrap = true;
        self
    }
}

impl RenderOnce for VersionTitle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let one_line = !self.wrap;
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .text_item_name()
                    .map(|name| if one_line { name.truncate() } else { name.line_clamp(3) })
                    .when(self.version.title.is_none(), |name| name.text_color(t.fg_muted))
                    .child(self.version.title().to_string()),
            )
            .child(
                div()
                    .text_support()
                    .text_color(t.fg_muted)
                    .when(one_line, |date| date.truncate())
                    .child(date_words(&self.version.date)),
            )
    }
}
