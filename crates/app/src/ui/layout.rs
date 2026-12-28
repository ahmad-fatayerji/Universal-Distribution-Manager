use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::*;

use crate::theme::{CONTENT_WIDTH, TextRole as _, dp, page_padding, tokens};

/// A bordered surface for a group of related content.
pub fn card(cx: &App) -> Div {
    let t = tokens(cx);
    div().flex().flex_col().bg(t.surface).border_1().border_color(t.border).rounded(px(8.0))
}

/// The scrolling body of a page: padding, and a centred column. Keep the handle
/// in the page so that going back restores the position.
pub fn page_body(id: &'static str, scroll: &ScrollHandle, content: impl IntoElement) -> impl IntoElement {
    PageBody { id, scroll: scroll.clone(), content: content.into_any_element() }
}

#[derive(IntoElement)]
struct PageBody {
    id: &'static str,
    scroll: ScrollHandle,
    content: AnyElement,
}

impl RenderOnce for PageBody {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let padding = page_padding(window);
        div()
            .relative()
            .size_full()
            .child(div().id(self.id).size_full().overflow_y_scroll().track_scroll(&self.scroll).child(
                div().w_full().max_w(dp(CONTENT_WIDTH + 2.0 * padding)).mx_auto().p(dp(padding)).child(self.content),
            ))
            // Also scrolls to what the keyboard moves to.
            .vertical_scrollbar(&self.scroll)
    }
}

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
