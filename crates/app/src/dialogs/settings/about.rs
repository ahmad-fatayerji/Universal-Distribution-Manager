//! Which version this is, its updates, and the keyboard shortcuts.

use gpui_kit::component::button::Button;
use gpui_kit::*;

use super::app_update::AppUpdate;
use super::rows::{group, row};
use crate::nav::{self, Dialog};
use crate::theme::dp;
use crate::ui::ButtonExt as _;

pub struct AboutSettings {
    update: Entity<AppUpdate>,
}

impl AboutSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { update: cx.new(|cx| AppUpdate::new(window, cx)) }
    }
}

impl Render for AboutSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shortcuts = Button::new("show-shortcuts")
            .caption("Show shortcuts")
            .on_click(|_, window, cx| nav::open_dialog(Dialog::Shortcuts, window, cx));
        let help = row("Keyboard shortcuts", Some("Or press F1 anywhere.".into()), shortcuts, cx).into_any_element();
        div().flex().flex_col().gap(dp(24.0)).child(self.update.clone()).child(group(None, [help], cx))
    }
}
