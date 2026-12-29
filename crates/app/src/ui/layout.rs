use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};

/// Labelled facts, one per line.
#[derive(IntoElement, Default)]
pub struct KeyValueList {
    rows: Vec<(SharedString, SharedString)>,
}

impl KeyValueList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn row(mut self, key: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        self.rows.push((key.into(), value.into()));
        self
    }
}

impl RenderOnce for KeyValueList {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        div().flex().flex_col().gap(dp(8.0)).children(self.rows.into_iter().map(|(key, value)| {
            div()
                .flex()
                .gap(dp(16.0))
                .text_body()
                .child(div().w(dp(152.0)).flex_none().text_color(t.fg_muted).child(key))
                .child(div().flex_1().min_w_0().child(value))
        }))
    }
}
