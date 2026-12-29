//! The small pieces: button measures, links, dots, key hints and section labels.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, Tokens, dp};

/// The measures of the design on gpui-component's `Button`, which keeps its focus
/// ring, keyboard handling and accessibility.
pub trait ButtonExt: Sized {
    /// The words on it, which are also its name, and the usual measures: 36 high
    /// with 18 at the sides. Use this and not the library's `label`, whose text is
    /// smaller than that of the design. Another name and other measures come after it.
    fn caption(self, words: impl Into<SharedString>) -> Self;
    /// A neutral button that cannot be pressed.
    fn off(self, off: bool, t: &Tokens) -> Self;
    /// A main button that cannot be pressed.
    fn main_off(self, off: bool, t: &Tokens) -> Self;
}

/// Of a button that is off.
const OFF: f32 = 0.4;

impl ButtonExt for Button {
    fn caption(self, words: impl Into<SharedString>) -> Self {
        let words: SharedString = words.into();
        self.rounded(px(10.))
            .h(dp(36.))
            .px(dp(18.))
            .font_weight(FontWeight::MEDIUM)
            .accessibility_label(words.clone())
            .child(div().min_w_0().truncate().text_body().child(words))
    }

    fn off(self, off: bool, t: &Tokens) -> Self {
        let (fill, border, ink) = (t.button, t.border, t.fg);
        self.disabled(off).when(off, |button| button.bg(fill).border_color(border).text_color(ink).opacity(OFF))
    }

    fn main_off(self, off: bool, t: &Tokens) -> Self {
        let (fill, ink) = (t.accent, t.on_accent);
        self.disabled(off).when(off, |button| button.bg(fill).border_color(fill).text_color(ink).opacity(OFF))
    }
}

/// A line that a path stands in, alone or behind other words. Where it does not
/// fit it loses its middle, so that the drive and the folder itself stay in view.
pub fn path_line(id: impl Into<ElementId>, line: impl Into<SharedString>) -> Stateful<Div> {
    let line: SharedString = line.into();
    let whole = line.contains(std::path::MAIN_SEPARATOR).then(|| line.clone());
    div()
        .id(id)
        .min_w_0()
        .truncate()
        .text_ellipsis_middle()
        .child(line)
        .when_some(whole, |shown, whole| shown.tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx)))
}

/// A text link, underlined under the pointer. Inside a sentence it needs a line
/// of its own: with Graphite it looks like the text around it.
pub fn link(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    t: &Tokens,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let text: SharedString = text.into();
    let ring = t.focus_ring_inside();
    div()
        .id(id)
        .role(Role::Link)
        .aria_label(text.clone())
        .focusable()
        .tab_stop(true)
        .rounded(px(4.))
        .text_color(t.accent_text)
        .cursor_pointer()
        .hover(|s| s.underline())
        .focus_visible(move |s| s.shadow(ring))
        .on_click(on_click)
        .child(text)
        .test_support()
}

/// The 7 px dot in front of a state that needs attention.
pub fn dot(color: Hsla) -> Div {
    div().flex_none().size(dp(7.)).rounded_full().bg(color)
}

/// A keyboard shortcut.
pub fn key_hint(keys: impl Into<SharedString>, t: &Tokens) -> Div {
    div()
        .flex_none()
        .px(dp(6.))
        .h(dp(22.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .border_1()
        .border_b_2()
        .border_color(t.border_strong)
        .bg(t.surface)
        .text_color(t.fg_muted)
        .text_support()
        .child(keys.into())
}
