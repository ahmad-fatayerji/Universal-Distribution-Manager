use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::motion::{self, Hover};
use crate::theme::{dp, tokens};

/// A glyph of `size` design pixels.
pub fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).size(dp(size)).text_color(color)
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Veil's `.icon-btn`: a square, borderless button with one glyph, muted at
/// rest and lifting on a hover that fades in. 32 square, or 28 when small.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    glyph: IconName,
    /// Read by assistive technology and shown as the tooltip.
    name: SharedString,
    tooltip: Option<SharedString>,
    pressed: bool,
    small: bool,
    dot: bool,
    tab_stop: bool,
    /// How far the glyph turns under the pointer, in radians.
    turn: f32,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, glyph: IconName, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            glyph,
            name: name.into(),
            tooltip: None,
            pressed: false,
            small: false,
            dot: false,
            tab_stop: true,
            // Close buttons twist a quarter turn as the pointer arrives.
            turn: if glyph == IconName::X { std::f32::consts::FRAC_PI_2 } else { 0. },
            on_click: None,
        }
    }

    /// A tooltip that says more than the name, e.g. with the shortcut.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Tinted while what it toggles is shown.
    pub fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = pressed;
        self
    }

    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// A small accent dot at the corner: something arrived.
    pub fn dot(mut self, dot: bool) -> Self {
        self.dot = dot;
        self
    }

    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    pub fn turn_on_hover(mut self, radians: f32) -> Self {
        self.turn = radians;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let hover = Hover::of(self.id.clone(), window, cx);
        let spring = motion::toward(hover.hovered(cx));
        let (size, glyph_size) = if self.small { (28., 14.) } else { (32., 16.) };
        let rest = if self.pressed { t.accent } else { t.fg_muted };
        let lifted = if self.pressed { rest } else { t.fg };
        let fill = if self.pressed { t.accent_soft } else { t.accent_soft.opacity(0.) };
        let press = fill.blend(t.hover_fill(1.)).blend(t.fg.opacity(0.06));
        let ring = t.focus_ring_inside();
        let tooltip = self.tooltip.unwrap_or_else(|| self.name.clone());
        let (glyph, turn) = (self.glyph, self.turn);
        let dot = self.dot.then(|| div().absolute().top(dp(5.)).right(dp(5.)).size(dp(7.)).rounded_full().bg(t.accent));
        div()
            .id(self.id.clone())
            .role(Role::Button)
            .aria_label(if self.dot { format!("{}, something new", self.name).into() } else { self.name })
            .focusable()
            .tab_stop(self.tab_stop)
            .relative()
            .flex_none()
            .size(dp(size))
            .flex()
            .items_center()
            .justify_center()
            .rounded(dp(6.))
            .focus_visible(move |s| s.shadow(ring))
            .active(move |s| s.bg(press))
            .on_hover(hover.listener())
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .when_some(self.on_click, |button, handler| {
                button.on_click(move |event, window, cx| {
                    // Not also a click on what the button lies on.
                    cx.stop_propagation();
                    handler(event, window, cx)
                })
            })
            .children(dot)
            .test_support()
            .with_spring(self.id, spring, move |button, at: f32| {
                let glyph = icon(glyph, glyph_size, rest.blend(lifted.opacity(at)));
                button.bg(fill.blend(t.hover_fill(at))).child(if turn == 0. {
                    glyph
                } else {
                    glyph.rotate(Radians(turn * at))
                })
            })
    }
}
