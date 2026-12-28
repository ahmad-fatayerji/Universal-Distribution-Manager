//! The square that carries a glyph before a name.

use gpui_kit::assets::IconName;
use gpui_kit::*;

use crate::theme::{dp, tokens};
use crate::ui::icon;

#[derive(IntoElement)]
pub struct Tile {
    glyph: IconName,
    size: f32,
    quiet: bool,
}

#[allow(dead_code)] // For the pages that are built on the folder next.
impl Tile {
    /// 44 square.
    pub fn new(glyph: IconName) -> Self {
        Self { glyph, size: 44.0, quiet: false }
    }

    /// On the create and send pages: 56, or 48 when tight.
    pub fn large(mut self, tight: bool) -> Self {
        self.size = if tight { 48.0 } else { 56.0 };
        self
    }

    /// In narrow windows: 40.
    pub fn narrow(mut self, narrow: bool) -> Self {
        if narrow {
            self.size = 40.0;
        }
        self
    }

    /// A muted glyph, in a quiet row.
    pub fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }
}

impl RenderOnce for Tile {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let (corner, glyph) = match self.size {
            56.0 => (14.0, 24.0),
            48.0 => (14.0, 20.0),
            _ => (10.0, 18.0),
        };
        div()
            .flex_none()
            .size(dp(self.size))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(corner))
            .bg(t.tile)
            .border_1()
            .border_color(t.border)
            .child(icon(self.glyph, glyph, if self.quiet { t.fg_muted } else { t.fg }))
    }
}
