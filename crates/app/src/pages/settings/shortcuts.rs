//! The keyboard shortcuts, opened with F1 or from Settings.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

use crate::dialogs::{DialogView, close_button};
use crate::theme::{TextRole as _, dp, tokens};

const GROUPS: [(&str, &[(&str, &str)]); 4] = [
    (
        "Go to",
        &[
            ("Ctrl+1", "Library"),
            ("Ctrl+2", "Friends & groups"),
            ("Ctrl+3", "Transfers"),
            ("Ctrl+4", "Settings"),
            ("Alt+Left", "Back to the previous page"),
        ],
    ),
    (
        "Actions",
        &[
            ("Ctrl+N", "Add a folder"),
            ("Ctrl+O", "Open a patch"),
            ("Ctrl+F", "Search the library"),
            ("F1", "Show these shortcuts"),
        ],
    ),
    ("Moving around", &[("Tab", "Next control"), ("Shift+Tab", "Previous control"), ("Up, Down", "Along a list")]),
    (
        "Doing something",
        &[("Enter", "Open, or do the main action"), ("Space", "Press the focused button"), ("Esc", "Close the dialog")],
    ),
];

pub struct ShortcutsDialog {
    close: FocusHandle,
}

impl ShortcutsDialog {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { close: cx.focus_handle() }
    }
}

impl DialogView for ShortcutsDialog {
    fn width(&self) -> f32 {
        680.0
    }

    fn title(&self, _cx: &App) -> SharedString {
        "Keyboard shortcuts".into()
    }

    fn footer(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
        let close: Button = close_button("Close").track_focus(&self.close);
        crate::ui::dialog_footer(None, [close])
    }

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        Some(self.close.clone())
    }
}

impl Render for ShortcutsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        // Side by side where there is room, so that nothing has to be scrolled.
        div().flex().flex_wrap().gap_x(dp(32.0)).gap_y(dp(16.0)).pt(dp(4.0)).pb(dp(8.0)).children(GROUPS.map(
            |(group, keys)| {
                div()
                    .id(group)
                    .role(Role::Group)
                    .aria_label(group)
                    .flex_1()
                    .min_w(dp(280.0))
                    .flex()
                    .flex_col()
                    .gap(dp(6.0))
                    .child(div().text_badge().text_color(t.secondary).child(group))
                    .children(keys.iter().map(|(key, what)| {
                        div()
                            .id(*what)
                            .role(Role::Label)
                            .aria_label(format!("{what}: {key}"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(dp(16.0))
                            .child(div().text_body().child(*what))
                            .child(
                                div()
                                    .flex_none()
                                    .px(dp(8.0))
                                    .py(dp(2.0))
                                    .rounded(dp(6.0))
                                    .bg(t.muted)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_badge()
                                    .child(*key),
                            )
                            .test_support()
                    }))
            },
        ))
    }
}
