//! Which version this is and who made it, its updates, and what else is about
//! UDM itself.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::*;

use super::app_update::AppUpdate;
use super::rows::{group, row};
use crate::nav::{self, Dialog, Place};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, link, logo};

/// The one place where a name stands in the program, at its author's wish. The
/// addresses are opened only on a click, and never built from data.
const DEVELOPER: &str = "Ahmad Fatayerji";
const DEVELOPER_PAGE: &str = "https://ahmadfatayerji.com";
const SOURCE: &str = "https://github.com/ahmad-fatayerji/Universal-Distribution-Manager";

pub struct AboutSettings {
    update: Entity<AppUpdate>,
}

impl AboutSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { update: cx.new(|cx| AppUpdate::new(window, cx)) }
    }
}

/// The logo, the name, the version and who made it; the way to the source beside
/// them, or below in a narrow window.
fn identity(cx: &App) -> Div {
    let t = tokens(cx);
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    let developer = div()
        .flex()
        .flex_none()
        .whitespace_nowrap()
        .text_support()
        .text_color(t.fg_muted)
        .child("Developed by\u{a0}")
        .child(div().font_weight(FontWeight::SEMIBOLD).underline().child(link(
            "developer",
            DEVELOPER,
            &t,
            |_, _, cx| cx.open_url(DEVELOPER_PAGE),
        )));
    let words = div()
        .flex()
        .flex_col()
        .child(div().text_item_name().child("UDM"))
        .child(div().text_support().text_color(t.fg_muted).child(version))
        .child(developer);
    let source = Button::new("view-source")
        .icon(IconName::Github)
        .caption("View on GitHub")
        .on_click(|_, _, cx| cx.open_url(SOURCE));
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(dp(16.0))
        .py(dp(8.0))
        .child(div().flex().items_center().gap(dp(16.0)).child(logo(48.0, t.accent_text)).child(words))
        .child(source)
}

impl Render for AboutSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shortcuts = Button::new("show-shortcuts")
            .caption("Show shortcuts")
            .on_click(|_, window, cx| nav::open_dialog(Dialog::Shortcuts, window, cx));
        let activity = Button::new("show-activity")
            .caption("Show activity")
            .on_click(|_, window, cx| nav::go(Place::Activity, window, cx));
        let help = [
            row("Keyboard shortcuts", Some("Or press F1 anywhere.".into()), shortcuts, cx).into_any_element(),
            row("Activity", Some("What UDM is doing and has done. Ctrl+J".into()), activity, cx).into_any_element(),
        ];
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(identity(cx))
            .child(self.update.clone())
            .child(group(None, help, cx))
    }
}
