//! Veil's small pieces: button sizes, links, dots, key hints and section labels.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, Tokens, dp};

/// Veil's `.btn` on gpui-component's `Button`, which keeps its focus ring,
/// keyboard handling and accessibility.
pub trait ButtonExt: Sized {
    /// 32 high with 14 at the sides.
    fn sized(self) -> Self;
    /// 28 high with 10 at the sides.
    fn slim(self) -> Self;
    /// Disables a button so that it turns a quiet neutral rather than a muddy
    /// tint of its colour.
    fn off(self, disabled: bool, t: &Tokens) -> Self;
}

impl ButtonExt for Button {
    fn sized(self) -> Self {
        self.rounded(px(6.)).h(dp(32.)).px(dp(14.)).font_weight(FontWeight::MEDIUM)
    }

    fn slim(self) -> Self {
        self.small().rounded(px(6.)).h(dp(28.)).px(dp(10.)).font_weight(FontWeight::MEDIUM)
    }

    fn off(self, disabled: bool, t: &Tokens) -> Self {
        let (fill, border, ink) =
            (t.fg.opacity(if t.dark { 0.06 } else { 0.05 }), t.border.opacity(0.6), t.fg.opacity(0.38));
        self.disabled(disabled).when(disabled, |button| button.bg(fill).border_color(border).text_color(ink))
    }
}

/// An inline text link: accent, underlined under the pointer.
pub fn link(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    t: &Tokens,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let text: SharedString = text.into();
    let (hover, ring) = (t.accent_hover, t.focus_ring_inside());
    div()
        .id(id)
        .role(Role::Link)
        .aria_label(text.clone())
        .focusable()
        .tab_stop(true)
        .rounded(px(4.))
        .text_color(t.accent)
        .cursor_pointer()
        .hover(move |s| s.text_color(hover).underline())
        .focus_visible(move |s| s.shadow(ring))
        .on_click(on_click)
        .child(text)
        .test_support()
}

/// The 7 px dot in front of a state that needs attention.
pub fn dot(color: Hsla) -> Div {
    div().flex_none().size(dp(7.)).rounded_full().bg(color)
}

/// A keyboard shortcut, as on Veil's cards.
pub fn key_hint(keys: impl Into<SharedString>, t: &Tokens) -> Div {
    div()
        .flex_none()
        .px(dp(6.))
        .h(dp(20.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .border_1()
        .border_b_2()
        .border_color(t.border_strong)
        .bg(t.surface)
        .text_color(t.fg_muted)
        .text_size(dp(11.))
        .font_weight(FontWeight::MEDIUM)
        .child(keys.into())
}

/// The label above a part of a page: "Folders".
pub fn section_label(text: impl Into<SharedString>) -> impl IntoElement {
    let text: SharedString = text.into();
    div().id(text.clone()).role(Role::Heading).aria_level(2).aria_label(text.clone()).text_section_title().child(text)
}
