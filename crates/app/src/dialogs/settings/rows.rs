//! Veil's settings layout: a muted title, then rows on one surface. A row is a
//! label, at most one muted line and a control.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};

pub fn group(title: Option<&'static str>, rows: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    let t = tokens(cx);
    let rows = rows.into_iter().enumerate().map(|(at, row)| {
        div()
            .flex()
            .flex_col()
            .justify_center()
            .min_h(dp(60.0))
            .px(dp(16.0))
            .py(dp(12.0))
            .when(at > 0, |line| line.border_t_1().border_color(t.border))
            .child(row)
    });
    let title = title.map(|title| {
        div()
            .id(title)
            .role(Role::Heading)
            .aria_level(3)
            .aria_label(title)
            .text_support()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.fg_muted)
            .child(title)
    });
    let card = div().flex().flex_col().rounded(px(8.0)).border_1().border_color(t.border).bg(t.raised_card());
    div().flex().flex_col().gap(dp(10.0)).children(title).child(card.children(rows))
}

/// The control goes below the label where there is no room beside it.
pub fn row(label: impl Into<SharedString>, help: Option<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(dp(20.0))
        .gap_y(dp(8.0))
        .child(
            div()
                .flex_1()
                .min_w(dp(180.0))
                .flex()
                .flex_col()
                .gap(dp(2.0))
                .child(div().text_body().font_weight(FontWeight::MEDIUM).child(label.into()))
                .children(help.map(|help| div().text_support().text_color(t.fg_muted).child(help))),
        )
        .child(control)
}

/// What is wrong with the value of a row, directly below it.
pub fn checked(row: Div, problem: Option<&'static str>, cx: &App) -> AnyElement {
    let line = problem.map(|text| {
        div()
            .id("problem")
            .role(Role::Alert)
            .aria_label(text)
            .text_support()
            .text_color(tokens(cx).danger)
            .child(text)
            .test_support()
    });
    div().flex().flex_col().gap(dp(4.0)).child(row).children(line).into_any_element()
}

/// An on/off switch. The switch is lower than other controls, so the room
/// around it works too.
pub fn toggle(
    name: &'static str,
    on: bool,
    change: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let beside = change.clone();
    div()
        .id((ElementId::from("area"), name))
        .flex()
        .flex_none()
        .items_center()
        .h(dp(32.0))
        .cursor_pointer()
        .on_click(move |_, window, cx| beside(!on, window, cx))
        .child(Switch::new(name).checked(on).accessibility_label(name).on_change(move |on, window, cx| {
            cx.stop_propagation();
            change(*on, window, cx);
        }))
        .into_any_element()
}
