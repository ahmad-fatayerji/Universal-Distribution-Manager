use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::*;
use udm_api::{CollectionId, LibraryItem};

use crate::pages::actions::is_single_file;
use crate::theme::{TextRole as _, dp, tokens};

/// The square next to an item's name: initials, or a file glyph for a single
/// file, on a quiet tint that stays the same for the same name.
#[derive(IntoElement)]
pub struct IconTile {
    name: SharedString,
    glyph: Option<Icons>,
}

impl IconTile {
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self { name: name.into(), glyph: None }
    }

    pub fn item(item: &LibraryItem) -> Self {
        let tile = Self::new(item.name.clone());
        if is_single_file(item) { tile.glyph(Icons::File) } else { tile }
    }

    /// For a folder of which only this much is at hand.
    pub fn of(id: CollectionId, name: &str, cx: &App) -> Self {
        crate::app::store(cx).read(cx).item(id).map_or_else(|| Self::new(name.to_string()), Self::item)
    }

    pub fn glyph(mut self, glyph: Icons) -> Self {
        self.glyph = Some(glyph);
        self
    }
}

fn initials(name: &str) -> String {
    let mut words = name.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    let first = words.next().and_then(|word| word.chars().next());
    let second = words.next().and_then(|word| word.chars().next());
    first.into_iter().chain(second).flat_map(char::to_uppercase).collect()
}

impl RenderOnce for IconTile {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let sum = self.name.bytes().fold(0usize, |sum, byte| sum.wrapping_mul(31).wrapping_add(byte.into()));
        let (tint, ink) = tokens(cx).tiles[sum % tokens(cx).tiles.len()];
        let content = match self.glyph {
            Some(glyph) => Icon::new(glyph).size(dp(20.0)).text_color(ink).into_any_element(),
            None => div().child(initials(&self.name)).into_any_element(),
        };
        div()
            .flex_none()
            .size(dp(40.0))
            .rounded(dp(8.0))
            .bg(tint)
            .text_color(ink)
            .flex()
            .items_center()
            .justify_center()
            .text_item_name()
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn initials_take_the_first_two_words() {
        assert_eq!(super::initials("Project Meridian"), "PM");
        assert_eq!(super::initials("final_v7 archive"), "FV");
        assert_eq!(super::initials("x"), "X");
        assert_eq!(super::initials("---"), "");
    }
}
