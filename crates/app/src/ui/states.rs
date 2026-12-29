use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ErrorKind, Failure};

use crate::theme::{FONT_MONO, TextRole as _, Tokens, dp, tokens};
use crate::ui::list::surface;
use crate::ui::{ButtonExt as _, Disclosure, Tone, icon};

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
                    .bg(t.surface_sunken)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(self.icon).size(dp(28.0)).text_color(t.fg_muted)),
            )
            .child(div().text_section_title().child(self.title))
            .child(div().max_w(dp(440.0)).text_body().text_color(t.fg_muted).child(self.text))
            .when(!self.actions.is_empty(), |state| {
                state.child(div().flex().flex_wrap().justify_center().gap(dp(8.0)).pt(dp(12.0)).children(self.actions))
            })
    }
}

/// The frame of a callout: a glyph in its colour on a surface with a breath of
/// the same colour, which is less than Veil's: a warning is not meant to be the
/// brightest thing on a page.
fn callout(id: ElementId, described: String, glyph: Icons, ink: Hsla, body: Div, t: &Tokens) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(described)
        .flex()
        .gap(dp(10.0))
        .py(dp(10.0))
        .px(dp(12.0))
        .rounded(px(8.0))
        .bg(t.surface.blend(ink.opacity(0.04)))
        .border_1()
        .border_color(t.border.blend(ink.opacity(0.2)))
        .child(div().flex_none().h(dp(20.0)).flex().items_center().child(icon(glyph, 16.0, ink)))
        .child(body.flex_1().min_w_0())
}

/// What a callout says, and what can be done about it at the right, or below
/// where there is no room.
fn message(title: SharedString, text: Option<SharedString>, actions: Vec<AnyElement>, t: &Tokens) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(dp(16.0))
        .gap_y(dp(8.0))
        .child(
            div()
                .flex_1()
                .min_w(dp(200.0))
                .child(div().text_item_name().child(title))
                .children(text.map(|text| div().text_support().text_color(t.fg_muted).child(text))),
        )
        .when(!actions.is_empty(), |body| body.child(div().flex().flex_none().gap(dp(8.0)).children(actions)))
}

/// Something worth knowing next to what it is about: a title, at most one
/// sentence, and what can be done about it. Not for errors; see [`ErrorNotice`].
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
        // News is neutral: in the accent colour it would look like a failure
        // whenever the accent is red.
        let ink = if self.tone == Tone::Info { t.fg_muted } else { self.tone.color(&t) };
        let described = match &self.text {
            Some(text) => format!("{}. {text}", self.title),
            None => self.title.to_string(),
        };
        let one_line = self.text.is_none();
        callout(self.id, described, self.icon, ink, message(self.title, self.text, self.actions, &t), &t)
            .when(one_line, |line| line.items_center())
            .test_support()
    }
}

/// What to do about a failure. Where a request was refused, only the engine's own
/// words say why, and nobody can choose something better without them: they are
/// said openly, not only under *Details*.
pub fn advice(failure: &Failure) -> SharedString {
    if failure.kind != ErrorKind::NotPossible {
        return failure.advice.clone().into();
    }
    let mut letters = failure.detail.chars();
    let first = letters.next().map(char::to_uppercase).into_iter().flatten();
    format!("{}.", first.chain(letters).collect::<String>()).into()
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
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let failure = self.failure;
        let retry = self.retry.filter(|_| failure.can_retry).map(|retry| {
            Button::new("retry")
                .caption("Try again")
                .on_click(move |_, window, cx| retry(window, cx))
                .into_any_element()
        });
        let advice = advice(&failure);
        let described = format!("{}. {advice}", failure.title);
        // A refusal has said everything already.
        let details = (failure.kind != ErrorKind::NotPossible).then(|| FailureDetails {
            id: self.id.clone(),
            text: failure.detail.into(),
            about: None,
        });
        let said = message(failure.title.into(), Some(advice), retry.into_iter().collect(), &t);
        let body = div().flex().flex_col().gap(dp(4.0)).child(said).children(details);
        callout(self.id, described, Icons::CircleAlert, t.danger, body, &t).role(Role::Alert).test_support()
    }
}

/// A failure in full, where the page has only room for a line of it.
pub fn failure_dialog(failure: Failure, window: &mut Window, cx: &mut App) {
    window.close_all_dialogs(cx);
    window.open_dialog(cx, move |dialog, window, cx| {
        let t = tokens(cx);
        let detail = (failure.kind != ErrorKind::NotPossible).then(|| {
            div()
                .font_family(FONT_MONO)
                .text_size(dp(13.0))
                .line_height(dp(18.0))
                .text_color(t.fg_muted)
                .child(failure.detail.clone())
        });
        let close = Button::new("close").caption("Close").on_click(|_, window, cx| window.close_dialog(cx));
        super::dialog_frame(dialog, false, window, cx)
            .w(dp(560.0).to_pixels(window.rem_size()))
            .title(super::dialog_title(failure.title.clone()))
            .child(
                super::dialog_body()
                    .pt(dp(8.0))
                    .child(div().text_body().text_color(t.fg_muted).child(advice(&failure)))
                    .children(detail),
            )
            .footer(super::dialog_footer(None, [close]))
    });
}

/// The technical message of a failure, for a person who helps, behind *Details*.
#[derive(IntoElement)]
pub struct FailureDetails {
    id: ElementId,
    text: SharedString,
    about: Option<String>,
}

impl FailureDetails {
    pub fn new(id: impl Into<ElementId>, failure: &Failure) -> Self {
        Self { id: id.into(), text: failure.detail.clone().into(), about: None }
    }

    /// What failed, for assistive technology, in a list of failures.
    pub fn about(mut self, about: impl Into<String>) -> Self {
        self.about = Some(about.into());
        self
    }
}

impl RenderOnce for FailureDetails {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = window.use_keyed_state(self.id, cx, |_, _| false);
        let shown = *open.read(cx);
        let toggle = Disclosure::new("details", "Details", shown)
            .accessible_name(self.about.map_or_else(|| "Details".into(), |about| format!("Details: {about}")))
            .on_toggle(move |_, _, cx| {
                open.update(cx, |shown, cx| {
                    *shown = !*shown;
                    cx.notify();
                })
            });
        let text = shown.then(|| {
            div()
                .w_full()
                .pl(dp(20.0))
                .font_family(FONT_MONO)
                .text_size(dp(12.0))
                .line_height(dp(18.0))
                .text_color(tokens(cx).fg_muted)
                .child(self.text)
        });
        div().flex().flex_col().items_start().child(toggle).children(text)
    }
}

/// Rows of a [`super::List`] that are still to come. They appear only after
/// 200 ms, so a quick load does not flash.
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
        frame.child(surface(cx).children((0..self.count).map(|at| {
            // Uneven widths look like text rather than like bars.
            let width = [164.0, 128.0, 208.0, 148.0][at % 4];
            div()
                .flex()
                .items_center()
                .gap(dp(12.0))
                .h(dp(44.0))
                .px(dp(12.0))
                .child(Skeleton::new().flex_none().size(dp(16.0)).rounded(px(4.0)))
                .child(div().flex_1().min_w_0().child(Skeleton::new().h(dp(12.0)).w(dp(width)).max_w_full()))
                .child(Skeleton::new().flex_none().h(dp(10.0)).w(dp(64.0)))
        })))
    }
}

struct Delay {
    passed: bool,
}
