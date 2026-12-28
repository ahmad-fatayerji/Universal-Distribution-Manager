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

/// The signature element: how a version splits into what is already on this PC
/// and what has to be downloaded, always with written amounts. Also used for
/// disk space, with other captions.
#[derive(IntoElement)]
pub struct DataBar {
    id: ElementId,
    parts: Vec<(Segment, SharedString, u64)>,
    progress: Option<f32>,
}

impl DataBar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), parts: Vec::new(), progress: None }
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

    /// A segment with a caption of the caller's choice.
    pub fn part(mut self, segment: Segment, caption: impl Into<SharedString>, bytes: u64) -> Self {
        self.parts.push((segment, caption.into(), bytes));
        self
    }

    /// While downloading: the fraction of the download segment already done.
    pub fn progress(mut self, fraction: Option<f32>) -> Self {
        self.progress = fraction.map(|f| f.clamp(0.0, 1.0));
        self
    }

    fn description(&self) -> String {
        let mut text = self
            .parts
            .iter()
            .map(|(_, caption, bytes)| format!("{caption} {}", format::bytes(*bytes)))
            .collect::<Vec<_>>()
            .join(", ");
        if let Some(done) = self.progress {
            text.push_str(&format!(", {} percent downloaded", (done * 100.0) as u32));
        }
        text
    }
}

impl RenderOnce for DataBar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let color = |segment| match segment {
            Segment::Here => t.bar_here,
            Segment::Download => t.bar_download,
            Segment::Kept => t.bar_kept,
            Segment::Other => t.bar_other,
            Segment::Free => t.muted,
        };
        let total: u64 = self.parts.iter().map(|(_, _, bytes)| *bytes).fold(0, u64::saturating_add);
        let description = self.description();
        let progress = self.progress;

        let shown: Vec<_> = self.parts.iter().filter(|(_, _, bytes)| *bytes > 0).collect();
        let last = shown.len().saturating_sub(1);
        // Every piece rounds its own outer corners: a container does not clip
        // its children to a round shape.
        let round = |piece: Div, at: usize| {
            piece.when(at == 0, |piece| piece.rounded_l_full()).when(at == last, |piece| piece.rounded_r_full())
        };
        let bar = div().flex().w_full().h(dp(10.0)).gap(px(2.0)).map(|bar| {
            if total == 0 {
                return bar.rounded_full().bg(t.muted);
            }
            bar.children(shown.iter().enumerate().map(|(at, (segment, _, bytes))| {
                let share = (*bytes as f64 / total as f64) as f32;
                // Tiny amounts keep a visible sliver.
                let piece = round(div().h_full().flex_basis(relative(share)).flex_shrink_1().min_w(dp(6.0)), at);
                match (segment, progress) {
                    (Segment::Download, Some(done)) => piece
                        .bg(color(*segment).opacity(0.35))
                        .child(round(div().h_full().w(relative(done)).bg(color(*segment)), at)),
                    (Segment::Free, _) => piece.bg(color(*segment)).border_1().border_color(t.control_border),
                    _ => piece.bg(color(*segment)),
                }
            }))
        });

        let legend = div().flex().flex_wrap().gap_x(dp(16.0)).gap_y(dp(4.0)).children(self.parts.iter().map(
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
                            .when(*segment == Segment::Free, |swatch| swatch.border_1().border_color(t.control_border)),
                    )
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format::bytes(*bytes)))
                    .child(div().text_color(t.secondary).child(caption.clone()))
            },
        ));

        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(description)
            .flex()
            .flex_col()
            .w_full()
            .gap(dp(8.0))
            .child(bar)
            .child(legend)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::DataBar;

    #[test]
    fn the_bar_says_its_amounts_in_words() {
        let bar = DataBar::new("x").here(2048).download(1024).progress(Some(0.5));
        assert_eq!(bar.description(), "Already on this PC 2.0 KB, To download 1.0 KB, 50 percent downloaded");
    }
}
