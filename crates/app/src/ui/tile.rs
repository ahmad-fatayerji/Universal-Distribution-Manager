//! The square that carries a glyph before a name.

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{dp, tokens};
use crate::ui::icon;
use crate::ui::room::Room;

#[derive(IntoElement)]
pub struct Tile {
    glyph: IconName,
    size: f32,
    quiet: bool,
    absent: bool,
}

#[allow(dead_code)] // For the pages that are built on the folder next.
impl Tile {
    /// As large as the page has them.
    pub fn new(glyph: IconName, room: &Room) -> Self {
        Self { glyph, size: room.tile, quiet: false, absent: false }
    }

    /// A muted glyph, in a quiet row.
    pub fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    /// An outline of dashes: a folder that is not on this PC.
    pub fn absent(mut self) -> Self {
        (self.absent, self.quiet) = (true, true);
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
            .map(|tile| match self.absent {
                true => tile.border(px(1.5)).border_dashed().border_color(t.fg_faint),
                false => tile.bg(t.tile).border_1().border_color(t.border),
            })
            .child(icon(self.glyph, glyph, if self.quiet { t.fg_muted } else { t.fg }))
    }
}
