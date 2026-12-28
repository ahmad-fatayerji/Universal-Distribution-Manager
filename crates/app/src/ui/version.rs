use std::ops::Range;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::VersionLabel;

use crate::theme::{TextRole as _, dp, tokens};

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
                    .when(self.version.title.is_none(), |name| name.text_color(t.secondary))
                    .child(self.version.title().to_string()),
            )
            .child(
                div()
                    .text_support()
                    .text_color(t.secondary)
                    .when(one_line, |date| date.truncate())
                    .child(self.version.date.to_string()),
            )
    }
}

/// Direction made explicit: what is installed on the left, what was chosen on
/// the right, and the same in a sentence.
#[derive(IntoElement)]
pub struct VersionArrow {
    from: VersionLabel,
    to: VersionLabel,
}

impl VersionArrow {
    pub fn new(from: VersionLabel, to: VersionLabel) -> Self {
        Self { from, to }
    }
}

/// How a version is called in the middle of a sentence.
fn in_sentence(version: &VersionLabel) -> &str {
    version.title.as_deref().unwrap_or("an unknown version")
}

/// The sentence, and where the version names are in it.
fn sentence(from: &VersionLabel, to: &VersionLabel) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut names = Vec::new();
    let mut name = |text: &mut String, version: &VersionLabel| {
        let start = text.len();
        text.push_str(in_sentence(version));
        names.push(start..text.len());
    };
    if from.build == to.build {
        text.push_str("Your folder stays at ");
        name(&mut text, from);
    } else {
        text.push_str("Your folder will change from ");
        name(&mut text, from);
        text.push_str(" to ");
        name(&mut text, to);
    }
    text.push('.');
    (text, names)
}

impl RenderOnce for VersionArrow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let side = |caption: &'static str, version: VersionLabel| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(dp(4.0))
                .p(dp(12.0))
                .rounded(dp(10.0))
                .border_1()
                .border_color(t.border)
                .bg(t.surface)
                .child(div().text_badge().text_color(t.secondary).child(caption))
                .child(VersionTitle::new(version).wrap())
        };
        let (text, names) = sentence(&self.from, &self.to);
        let bold = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..HighlightStyle::default() };
        div()
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .child(
                div()
                    .flex()
                    .items_stretch()
                    .gap(dp(8.0))
                    .child(side("Now", self.from))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .child(Icon::new(Icons::ArrowRight).size(dp(20.0)).text_color(t.secondary)),
                    )
                    .child(side("Will become", self.to)),
            )
            .child(
                div()
                    .text_body()
                    .child(StyledText::new(text).with_highlights(names.into_iter().map(move |range| (range, bold)))),
            )
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{BuildId, CalendarDate, DateKind, DateLabel, VersionLabel};

    use super::sentence;

    fn version(build: u8, title: Option<&str>) -> VersionLabel {
        let date = CalendarDate::new(2026, 12, 28).expect("valid");
        VersionLabel {
            build: BuildId([build; 32]),
            title: title.map(Into::into),
            date: DateLabel { kind: DateKind::Released, date, confidence: None },
        }
    }

    #[test]
    fn the_direction_reads_as_a_sentence() {
        let (old, new, unknown) = (version(1, Some("V1.4.1")), version(2, Some("December Update")), version(3, None));
        let (text, names) = sentence(&old, &new);
        assert_eq!(text, "Your folder will change from V1.4.1 to December Update.");
        assert_eq!(names.iter().map(|range| &text[range.clone()]).collect::<Vec<_>>(), ["V1.4.1", "December Update"]);
        assert_eq!(sentence(&old, &unknown).0, "Your folder will change from V1.4.1 to an unknown version.");
        assert_eq!(sentence(&old, &old).0, "Your folder stays at V1.4.1.");
    }
}
