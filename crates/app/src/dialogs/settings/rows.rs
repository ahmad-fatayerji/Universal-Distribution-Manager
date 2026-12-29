//! How the settings are laid out: rows with a line between them, and below each
//! other in groups. A row is a name, at most one muted line and a control.

use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::Toggle;

pub fn group(title: Option<&'static str>, rows: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    let t = tokens(cx);
    let rows = rows.into_iter().enumerate().map(|(at, row)| {
        div()
            .flex()
            .flex_col()
            .justify_center()
            .min_h(dp(60.0))
            .py(dp(10.0))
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
            .text_color(t.fg_muted)
            .child(title)
    });
    div().flex().flex_col().children(title).children(rows)
}

/// The control goes below the name where there is no room beside it.
pub fn row(label: impl Into<SharedString>, help: Option<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(dp(12.0))
        .gap_y(dp(8.0))
        .child(
            div()
                // A name alone keeps to its line, and only a longer text gives way.
                .map(|name| if help.is_some() { name.flex_1().min_w(dp(150.0)) } else { name.flex_auto() })
                .flex()
                .flex_col()
                .gap(dp(3.0))
                .child(div().text_item_name().child(label.into()))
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

/// An on/off switch.
pub fn toggle(name: &'static str, on: bool, change: impl Fn(bool, &mut Window, &mut App) + 'static) -> AnyElement {
    Toggle::new(name, on, change).into_any_element()
}
