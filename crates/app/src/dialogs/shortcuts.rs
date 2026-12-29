//! The keyboard shortcuts, opened with F1 or from Settings. The bindings
//! themselves are in `nav.rs`.

use gpui_kit::TestSupportExt as _;
use gpui_kit::*;

use crate::dialogs::DialogView;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::key_hint;

const SHORTCUTS: [(&str, &str); 11] = [
    ("Create a patch", "Ctrl+N"),
    ("Apply a patch", "Ctrl+O"),
    ("Add a folder", "Ctrl+D"),
    ("Search folders", "Ctrl+F"),
    ("Next folder", "Ctrl+Tab"),
    ("Previous folder", "Ctrl+Shift+Tab"),
    ("Home", "Ctrl+W"),
    ("Back", "Esc"),
    ("Activity", "Ctrl+J"),
    ("Settings", "Ctrl+,"),
    ("These shortcuts", "F1"),
];

pub struct ShortcutsDialog;

impl ShortcutsDialog {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self
    }
}

impl DialogView for ShortcutsDialog {
    const HAS_FOOTER: bool = false;

    fn width(&self) -> f32 {
        400.0
    }

    fn title(&self, _cx: &App) -> SharedString {
        "Keyboard shortcuts".into()
    }
}

impl Render for ShortcutsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        div().flex().flex_col().children(SHORTCUTS.map(|(what, keys)| {
            div()
                .id(what)
                .role(Role::Label)
                .aria_label(format!("{what}: {keys}"))
                .flex()
                .items_center()
                .justify_between()
                .gap(dp(16.0))
                .h(dp(36.0))
                .child(div().text_body().child(what))
                .child(key_hint(keys, &t))
                .test_support()
        }))
    }
}
