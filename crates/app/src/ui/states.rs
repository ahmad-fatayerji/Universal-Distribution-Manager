use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::button::Button;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::Failure;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{Tone, rows};

/// What will be here, in one sentence, and the way to get there.
#[derive(IntoElement)]
pub struct EmptyState {
    icon: Icons,
    title: SharedString,
    text: SharedString,
    actions: Vec<AnyElement>,
}

impl EmptyState {
    pub fn new(icon: Icons, title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self { icon, title: title.into(), text: text.into(), actions: Vec::new() }
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .flex()
            .flex_col()
            .items_center()
            .text_center()
            .gap(dp(8.0))
            .py(dp(48.0))
            .px(dp(24.0))
            .child(
                div()
                    .size(dp(56.0))
                    .mb(dp(8.0))
                    .rounded_full()
                    .bg(t.muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(self.icon).size(dp(28.0)).text_color(t.secondary)),
            )
            .child(div().text_section_title().child(self.title))
            .child(div().max_w(dp(440.0)).text_body().text_color(t.secondary).child(self.text))
            .when(!self.actions.is_empty(), |state| {
                state.child(div().flex().flex_wrap().justify_center().gap(dp(8.0)).pt(dp(12.0)).children(self.actions))
            })
    }
}

/// Something worth knowing next to what it is about: an icon, a title, one or
/// two sentences, and what can be done about it. Not for errors; see
/// [`ErrorNotice`].
#[derive(IntoElement)]
pub struct Notice {
    id: ElementId,
    icon: Icons,
    tone: Tone,
    title: SharedString,
    text: Option<SharedString>,
    actions: Vec<AnyElement>,
}

impl Notice {
    /// Needs attention soon.
    pub fn warning(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self::new(id, Icons::TriangleAlert, Tone::Warning, title)
    }

    /// Good to know.
    pub fn info(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self::new(id, Icons::Info, Tone::Info, title)
    }

    /// Something has worked.
    pub fn success(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self::new(id, Icons::CircleCheck, Tone::Success, title)
    }

    fn new(id: impl Into<ElementId>, icon: Icons, tone: Tone, title: impl Into<SharedString>) -> Self {
        Self { id: id.into(), icon, tone, title: title.into(), text: None, actions: Vec::new() }
    }

    pub fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.text = Some(text.into());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl RenderOnce for Notice {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let ink = self.tone.color(&t);
        // Only what needs attention is framed in its colour.
        let edge = if self.tone == Tone::Warning { ink } else { t.border };
        let described = match &self.text {
            Some(text) => format!("{}. {text}", self.title),
            None => self.title.to_string(),
        };
        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(described)
            .flex()
            .gap(dp(12.0))
            .py(dp(12.0))
            .px(dp(16.0))
            .rounded(dp(10.0))
            .bg(t.surface)
            .border_1()
            .border_color(edge)
            .child(
                div()
                    .flex_none()
                    .h(dp(22.0))
                    .flex()
                    .items_center()
                    .child(Icon::new(self.icon).size(dp(20.0)).text_color(ink)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(dp(16.0))
                    .gap_y(dp(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(dp(240.0))
                            .child(div().text_item_name().child(self.title))
                            .children(self.text.map(|text| div().text_support().text_color(t.secondary).child(text))),
                    )
                    .when(!self.actions.is_empty(), |body| {
                        body.child(div().flex().flex_none().gap(dp(8.0)).children(self.actions))
                    }),
            )
            .test_support()
    }
}

type Retry = Box<dyn Fn(&mut Window, &mut App)>;

/// A failure next to what caused it: title, advice, *Try again* when that can
/// help, and the technical text behind *Details*.
#[derive(IntoElement)]
pub struct ErrorNotice {
    id: ElementId,
    failure: Failure,
    retry: Option<Retry>,
}

impl ErrorNotice {
    pub fn new(id: impl Into<ElementId>, failure: Failure) -> Self {
        Self { id: id.into(), failure, retry: None }
    }

    /// Shown only for failures where trying again can help.
    pub fn on_retry(mut self, retry: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.retry = Some(Box::new(retry));
        self
    }
}

impl RenderOnce for ErrorNotice {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let open = window.use_keyed_state(self.id.clone(), cx, |_, _| false);
        let shown = *open.read(cx);
        let retry = self.retry.filter(|_| self.failure.can_retry);
        div()
            .id(self.id)
            .role(Role::Alert)
            .aria_label(format!("{}. {}", self.failure.title, self.failure.advice))
            .flex()
            .gap(dp(12.0))
            .p(dp(16.0))
            .rounded(dp(10.0))
            .bg(t.surface)
            .border_1()
            .border_color(t.danger)
            .child(
                div()
                    .flex_none()
                    .h(dp(22.0))
                    .flex()
                    .items_center()
                    .child(Icon::new(Icons::CircleAlert).size(dp(20.0)).text_color(t.danger)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(dp(12.0))
                    .child(
                        div()
                            .child(div().text_item_name().child(self.failure.title.clone()))
                            .child(div().text_body().text_color(t.secondary).child(self.failure.advice.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(dp(8.0))
                            .children(retry.map(|retry| {
                                Button::new("retry").label("Try again").on_click(move |_, window, cx| retry(window, cx))
                            }))
                            .child(details_button(shown).on_click(move |_, _, cx| {
                                open.update(cx, |shown, cx| {
                                    *shown = !*shown;
                                    cx.notify();
                                })
                            })),
                    )
                    .when(shown, |this| this.child(details_text(&self.failure, cx))),
            )
    }
}

pub(super) fn details_button(shown: bool) -> Button {
    Button::new("details").label(if shown { "Hide details" } else { "Details" }).icon(if shown {
        Icons::ChevronUp
    } else {
        Icons::ChevronDown
    })
}

/// The technical message, for a person who helps.
pub(super) fn details_text(failure: &Failure, cx: &App) -> Div {
    div().p(dp(12.0)).rounded(dp(6.0)).bg(tokens(cx).muted).text_support().child(failure.detail.clone())
}

/// Placeholder rows that keep the layout while data loads. They appear only
/// after 200 ms, so a quick load does not flash.
#[derive(IntoElement)]
pub struct SkeletonRows {
    count: usize,
}

impl SkeletonRows {
    pub fn new(count: usize) -> Self {
        Self { count }
    }
}

impl RenderOnce for SkeletonRows {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let due = window.use_keyed_state("skeleton-delay", cx, |_, cx| {
            cx.spawn(async move |due, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                let _ = due.update(cx, |due: &mut Delay, cx| {
                    due.passed = true;
                    cx.notify();
                });
            })
            .detach();
            Delay { passed: false }
        });
        let frame = div().id("loading").role(Role::Status).aria_label("Loading");
        if !due.read(cx).passed {
            return frame;
        }
        frame.child(rows(
            (0..self.count).map(|at| {
                // Uneven widths look like text rather than like bars.
                let width = [220.0, 164.0, 252.0, 190.0][at % 4];
                div()
                    .flex()
                    .items_center()
                    .gap(dp(12.0))
                    .h(dp(48.0))
                    .child(Skeleton::new().flex_none().size(dp(40.0)).rounded(dp(8.0)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(dp(8.0))
                            .child(Skeleton::new().h(dp(14.0)).w(dp(width)).max_w_full())
                            .child(Skeleton::new().h(dp(12.0)).w(dp(width * 1.4)).max_w_full()),
                    )
                    .child(Skeleton::new().flex_none().h(dp(32.0)).w(dp(112.0)))
            }),
            cx,
        ))
    }
}

struct Delay {
    passed: bool,
}
