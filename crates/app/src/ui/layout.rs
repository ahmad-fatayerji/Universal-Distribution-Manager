use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{CONTENT_WIDTH, TextRole as _, dp, page_padding, tokens};

/// A bordered surface for a group of related content.
pub fn card(cx: &App) -> Div {
    let t = tokens(cx);
    div().flex().flex_col().bg(t.surface).border_1().border_color(t.border).rounded(dp(10.0))
}

/// A short list on one surface with a hairline between its rows. For lists that
/// can grow long use a virtual list instead, like the library does.
pub fn rows<E: IntoElement>(rows: impl IntoIterator<Item = E>, cx: &App) -> Div {
    let t = tokens(cx);
    card(cx).children(rows.into_iter().enumerate().map(|(at, row)| {
        let frame = div().px(dp(16.0)).py(dp(12.0)).child(row);
        if at == 0 { frame } else { frame.border_t_1().border_color(t.border) }
    }))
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

/// Title, a short status line, and at most one primary button among the actions,
/// which comes last. Where there is no room beside the title they go below it.
#[derive(IntoElement)]
pub struct PageHeader {
    title: SharedString,
    status: Option<SharedString>,
    actions: Vec<AnyElement>,
}

impl PageHeader {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: title.into(), status: None, actions: Vec::new() }
    }

    /// Give it an empty text while it is loading, so that nothing moves later.
    pub fn status(mut self, status: impl Into<SharedString>) -> Self {
        self.status = Some(status.into());
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl RenderOnce for PageHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(dp(16.0))
            .gap_y(dp(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w(dp(208.0))
                    .child(
                        div()
                            .id("page-title")
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label(self.title.clone())
                            .text_page_title()
                            .truncate()
                            .child(self.title),
                    )
                    .children(self.status.map(|status| {
                        div().min_h(dp(19.0)).text_support().text_color(t.secondary).truncate().child(status)
                    })),
            )
            .when(!self.actions.is_empty(), |header| {
                header.child(div().flex().flex_none().items_center().gap(dp(8.0)).children(self.actions))
            })
    }
}

/// A titled part of a page.
#[derive(IntoElement)]
pub struct Section {
    title: SharedString,
    description: Option<SharedString>,
    action: Option<AnyElement>,
    children: Vec<AnyElement>,
}

impl Section {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: title.into(), description: None, action: None, children: Vec::new() }
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// A control at the right end of the title, e.g. "Add…".
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl ParentElement for Section {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Section {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(dp(16.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id(self.title.clone())
                                    .role(Role::Heading)
                                    .aria_level(2)
                                    .aria_label(self.title.clone())
                                    .text_section_title()
                                    .child(self.title),
                            )
                            .children(
                                self.description.map(|text| div().text_support().text_color(t.secondary).child(text)),
                            ),
                    )
                    .children(self.action),
            )
            .children(self.children)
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
                .child(div().w(dp(152.0)).flex_none().text_color(t.secondary).child(key))
                .child(div().flex_1().min_w_0().child(value))
        }))
    }
}

/// One setting: what it does on the left, its control on the right. The control
/// moves below the text when there is no room beside it.
#[derive(IntoElement)]
pub struct SettingRow {
    label: SharedString,
    help: Option<SharedString>,
    control: AnyElement,
}

impl SettingRow {
    pub fn new(label: impl Into<SharedString>, control: impl IntoElement) -> Self {
        Self { label: label.into(), help: None, control: control.into_any_element() }
    }

    pub fn help(mut self, help: impl Into<SharedString>) -> Self {
        self.help = Some(help.into());
        self
    }
}

impl RenderOnce for SettingRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(dp(24.0))
            .gap_y(dp(8.0))
            .min_h(dp(40.0))
            .child(
                div()
                    .flex_1()
                    .min_w(dp(240.0))
                    .child(div().text_body().font_weight(FontWeight::MEDIUM).child(self.label))
                    .children(self.help.map(|help| div().text_support().text_color(t.secondary).child(help))),
            )
            .child(div().flex().flex_none().items_center().min_h(dp(32.0)).child(self.control))
    }
}
