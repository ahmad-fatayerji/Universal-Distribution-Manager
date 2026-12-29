use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::format;

use crate::theme::{TextRole as _, dp, tokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    Here,
    Download,
    /// On this PC as well, but only to go back to.
    Kept,
    Other,
    /// Unused room, drawn as an outlined gap.
    Free,
}

/// How a version splits into what is already on this PC and what has to be
/// downloaded, always with written amounts. Also used for disk space, with other
/// captions.
#[derive(IntoElement)]
pub struct DataBar {
    id: ElementId,
    parts: Vec<(Segment, SharedString, u64)>,
    line: Option<SharedString>,
}

impl DataBar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), parts: Vec::new(), line: None }
    }

    /// Already on this PC.
    pub fn here(self, bytes: u64) -> Self {
        self.part(Segment::Here, "Already on this PC", bytes)
    }

    /// Still to download.
    pub fn download(self, bytes: u64) -> Self {
        self.part(Segment::Download, "To download", bytes)
    }

    /// Anything else, with its own caption.
    pub fn other(self, caption: impl Into<SharedString>, bytes: u64) -> Self {
        self.part(Segment::Other, caption, bytes)
    }

    /// Room that is not used, e.g. free disk space.
    pub fn free(self, caption: impl Into<SharedString>, bytes: u64) -> Self {
        self.part(Segment::Free, caption, bytes)
    }

    /// A segment with a caption of the caller's choice. Nothing at all is not
    /// worth a word: a part without bytes is left out.
    pub fn part(mut self, segment: Segment, caption: impl Into<SharedString>, bytes: u64) -> Self {
        if bytes > 0 {
            self.parts.push((segment, caption.into(), bytes));
        }
        self
    }

    /// One sentence below the bar instead of an amount for each of its parts.
    pub fn line(mut self, line: impl Into<SharedString>) -> Self {
        self.line = Some(line.into());
        self
    }

    fn description(&self) -> String {
        self.parts
            .iter()
            .map(|(_, caption, bytes)| format!("{caption} {}", format::bytes(*bytes)))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl RenderOnce for DataBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let color = |segment| match segment {
            Segment::Download => t.accent,
            Segment::Here => t.thread,
            // Not the accent: nothing is fetched for it.
            Segment::Kept => t.fg,
            Segment::Other => t.border_strong,
            Segment::Free => t.surface_sunken,
        };
        let total: u64 = self.parts.iter().map(|(_, _, bytes)| *bytes).fold(0, u64::saturating_add);
        let description = self.description();

        let last = self.parts.len().saturating_sub(1);
        // Every piece rounds its own outer corners: a container does not clip
        // its children to a round shape.
        let round = |piece: Div, at: usize| {
            piece.when(at == 0, |piece| piece.rounded_l(px(4.0))).when(at == last, |piece| piece.rounded_r(px(4.0)))
        };
        let bar = div().flex().w_full().h(dp(8.0)).gap(px(2.0)).map(|bar| {
            if total == 0 {
                return bar.rounded(px(4.0)).bg(t.surface_sunken);
            }
            bar.children(self.parts.iter().enumerate().map(|(at, (segment, _, bytes))| {
                let share = (*bytes as f64 / total as f64) as f32;
                // Tiny amounts keep a visible sliver.
                let piece = round(div().h_full().flex_basis(relative(share)).flex_shrink_1().min_w(dp(6.0)), at);
                let piece = piece.bg(color(*segment));
                piece.when(*segment == Segment::Free, |piece| piece.border_1().border_color(t.border_strong))
            }))
        });

        let line = self.line.map(|line| div().text_support().text_color(t.fg_muted).child(line).into_any_element());
        let legend = || {
            div().flex().flex_wrap().gap_x(dp(16.0)).gap_y(dp(4.0)).children(self.parts.iter().map(
                |(segment, caption, bytes)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(6.0))
                        .text_support()
                        .child(
                            div()
                                .flex_none()
                                .size(dp(10.0))
                                .rounded(px(2.0))
                                .bg(color(*segment))
                                .when(*segment == Segment::Free, |swatch| {
                                    swatch.border_1().border_color(t.border_strong)
                                }),
                        )
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(format::bytes(*bytes)))
                        .child(div().text_color(t.fg_muted).child(caption.clone()))
                },
            ))
        };

        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(description)
            .flex()
            .flex_col()
            .w_full()
            .gap(dp(8.0))
            .child(bar)
            .child(line.unwrap_or_else(|| legend().into_any_element()))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::DataBar;

    #[test]
    fn the_bar_says_its_amounts_in_words() {
        let bar = DataBar::new("x").here(2048).download(1024);
        assert_eq!(bar.description(), "Already on this PC 2.0 KB, To download 1.0 KB");
        assert_eq!(DataBar::new("x").here(2048).download(0).description(), "Already on this PC 2.0 KB");
    }
}
