//! Veil's start card: an accent tile with a glyph, a title, one muted line and
//! the shortcut, rising into place one after another.

use std::time::Duration;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::motion::{self, Hover};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{icon, key_hint};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct ActionCard {
    id: &'static str,
    glyph: IconName,
    title: SharedString,
    line: SharedString,
    keys: SharedString,
    /// Its place among the cards, which decides when it rises.
    rise: Option<usize>,
    flat: bool,
    on_click: Click,
}

impl ActionCard {
    pub fn new(
        id: &'static str,
        glyph: IconName,
        title: impl Into<SharedString>,
        line: impl Into<SharedString>,
        keys: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id,
            glyph,
            title: title.into(),
            line: line.into(),
            keys: keys.into(),
            rise: None,
            flat: false,
            on_click: Box::new(on_click),
        }
    }

    pub fn rise(mut self, place: usize) -> Self {
        self.rise = Some(place);
        self
    }

    /// Everything in one line, for cards below each other.
    pub fn flat(mut self, flat: bool) -> Self {
        self.flat = flat;
        self
    }
}

impl RenderOnce for ActionCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let id = self.id;
        let hover = Hover::of(id, window, cx);
        let hovered = hover.hovered(cx);
        let glyph = self.glyph;
        let tile = div().size(dp(40.)).flex().items_center().justify_center().rounded(px(8.)).with_spring(
            SharedString::from(format!("{id}-tile")),
            motion::toward(hovered),
            move |tile, at: f32| {
                tile.bg(t.accent_soft.blend(t.accent.opacity(at))).child(icon(
                    glyph,
                    20.,
                    t.accent.blend(t.on_accent.opacity(at)),
                ))
            },
        );
        let ring = t.focus_ring();
        // A press settles the card into the page.
        let pressed = t.surface.blend(t.accent.opacity(0.1));
        let on_click = self.on_click;
        let surface = div()
            .id(id)
            .role(Role::Button)
            .aria_label(format!("{}. {}. {}", self.title, self.line, self.keys))
            .focusable()
            .tab_stop(true)
            .size_full()
            .flex()
            .map(|card| match self.flat {
                true => card.items_center().gap(dp(16.)).py(dp(12.)),
                false => card.flex_col().gap(dp(12.)).py(dp(16.)),
            })
            .px(dp(16.))
            .rounded(px(8.))
            .border_1()
            .cursor_pointer()
            .on_hover(hover.listener())
            .focus_visible(move |s| s.shadow(ring))
            .active(move |s| s.bg(pressed))
            .on_click(move |event, window, cx| on_click(event, window, cx))
            .child(tile)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(dp(2.))
                    .child(div().text_card_title().child(self.title))
                    .child(div().text_support().text_color(t.fg_muted).child(self.line)),
            )
            .child(div().flex().flex_none().justify_end().child(key_hint(self.keys, &t)))
            .test_support()
            .with_spring(SharedString::from(format!("{id}-surface")), motion::toward(hovered), move |card, at: f32| {
                card.border_color(t.border.blend(t.accent.opacity(0.45 * at)))
                    .bg(t.surface.blend(t.accent.opacity(0.05 * at)))
                    .when(at > 0.01, |card| card.shadow(t.shadow(4. * at)))
            });
        let slot = div().flex_1().min_w_0().child(surface);
        match self.rise {
            Some(place) => motion::rise_in(("card", place), slot, 10., Duration::from_millis(40 * (place as u64 + 1)))
                .into_any_element(),
            None => slot.into_any_element(),
        }
    }
}
