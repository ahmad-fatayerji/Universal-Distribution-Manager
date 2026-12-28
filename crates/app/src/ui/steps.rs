use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};

/// Where a multi-step dialog is: "1 Choose folder, 2 Name". Put it first in the
/// body; the steps themselves are a field of the dialog's view.
#[derive(IntoElement)]
pub struct Steps {
    labels: Vec<SharedString>,
    current: usize,
}

impl Steps {
    pub fn new(labels: impl IntoIterator<Item = &'static str>, current: usize) -> Self {
        Self { labels: labels.into_iter().map(SharedString::from).collect(), current }
    }
}

impl RenderOnce for Steps {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let total = self.labels.len();
        let described = self
            .labels
            .get(self.current)
            .map(|label| format!("Step {} of {total}: {label}", self.current + 1))
            .unwrap_or_default();
        div()
            .id("steps")
            .role(Role::Group)
            .aria_label(described)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(dp(8.0))
            .pb(dp(16.0))
            .children(self.labels.into_iter().enumerate().map(|(index, label)| {
                let (done, active) = (index < self.current, index == self.current);
                div()
                    .flex()
                    .items_center()
                    .gap(dp(8.0))
                    .when(index > 0, |step| step.child(div().w(dp(16.0)).h(px(1.0)).bg(t.control_border)))
                    .text_support()
                    .text_color(if active { t.foreground } else { t.secondary })
                    .child(
                        div()
                            .size(dp(20.0))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_badge()
                            .border_1()
                            .border_color(if active { t.primary } else { t.control_border })
                            .when(active, |dot| dot.bg(t.primary).text_color(t.on_primary))
                            .child(if done {
                                Icon::new(Icons::Check).size(dp(12.0)).into_any_element()
                            } else {
                                div().child((index + 1).to_string()).into_any_element()
                            }),
                    )
                    .child(div().when(active, |d| d.font_weight(FontWeight::SEMIBOLD)).child(label))
            }))
    }
}
