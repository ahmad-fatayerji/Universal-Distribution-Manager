//! Controls shared by the settings sections. Each one is at least 32 px high,
//! reachable with Tab, and shows its state with more than colour.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::base::{Radio as BaseRadio, RadioGroup as BaseRadioGroup};
use gpui_kit::component::Icon;
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens, window_size};
use crate::ui::SettingRow;

/// Enter or leaving a field saves it.
pub fn is_done(event: &InputEvent) -> bool {
    matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
}

/// The focus ring of a control drawn here: around it, so that it takes no room.
pub fn ring(cx: &App) -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.0), px(0.0), tokens(cx).link).spread_radius(px(2.0))]
}

/// A few short choices side by side, all as wide in every state, so that
/// choosing moves nothing. One tab stop; the arrow keys choose. `name` is what
/// they choose, e.g. "Text size"; screen readers hear "Text size: Large".
pub fn choices<T: Copy + PartialEq + 'static>(
    name: &'static str,
    options: &[(T, &'static str)],
    selected: Option<T>,
    pick: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let t = tokens(cx);
    let count = options.len();
    let choices = options.iter().enumerate().map(|(at, (value, label))| {
        let (value, label) = (*value, *label);
        let on = selected == Some(value);
        let pick = pick.clone();
        BaseRadio::new((name, at))
            .checked(on)
            .set_position(at + 1, count)
            .accessibility_label(format!("{name}: {label}"))
            .on_change(move |_, _, window, cx| pick(value, window, cx))
            .flex()
            .items_center()
            .justify_center()
            .h(dp(32.0))
            .min_w(dp(56.0))
            .px(dp(12.0))
            .rounded(dp(6.0))
            .border_1()
            .border_color(t.border.opacity(0.0))
            .text_body()
            .font_weight(FontWeight::MEDIUM)
            .map(|choice| {
                if on {
                    choice.bg(t.muted).border_color(t.control_border).text_color(t.foreground)
                } else {
                    choice.text_color(t.secondary).cursor_pointer().hover(move |style| style.text_color(t.foreground))
                }
            })
            .focus_visible(|style| style.shadow(ring(cx)))
            .child(label)
    });
    BaseRadioGroup::new(name)
        .axis(Axis::Horizontal)
        .aria_label(name)
        .flex()
        .flex_none()
        .rounded(dp(6.0))
        .bg(t.background)
        .border_1()
        .border_color(t.border)
        .children(choices)
        .into_any_element()
}

/// An on/off switch with its state in words. The switch itself is lower than
/// other controls, so the room around it and its word work too.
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
        .gap(dp(8.0))
        .h(dp(32.0))
        .text_body()
        .cursor_pointer()
        .on_click(move |_, window, cx| beside(!on, window, cx))
        .child(if on { "On" } else { "Off" })
        .child(Switch::new(name).checked(on).accessibility_label(name).on_change(move |on, window, cx| {
            cx.stop_propagation();
            change(*on, window, cx);
        }))
        .into_any_element()
}

/// Choices that need a sentence each, one below the other.
pub fn options<T: Copy + PartialEq + 'static>(
    name: &'static str,
    options: &[(T, &'static str, &'static str)],
    selected: T,
    pick: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = tokens(cx);
    let values: Vec<T> = options.iter().map(|(value, ..)| *value).collect();
    let chosen = values.iter().position(|value| *value == selected);
    let radios = options.iter().enumerate().map(|(at, (_, label, help))| {
        Radio::new((name, at))
            .label(*label)
            .accessibility_label(format!("{name}: {label}"))
            .child(div().text_support().text_color(t.secondary).child(*help))
            .min_h(dp(40.0))
    });
    let group = RadioGroup::vertical(name).selected_index(chosen).children(radios).on_change(move |at, window, cx| {
        if let Some(value) = values.get(*at) {
            pick(*value, window, cx);
        }
    });
    div().id((ElementId::from("area"), name)).role(Role::Group).aria_label(name).child(group).into_any_element()
}

/// A setting whose value can be wrong. The reason shows directly below the
/// control, on a line of its own, so that the field stays where it is.
pub fn checked(row: SettingRow, problem: Option<&'static str>, window: &Window, cx: &App) -> AnyElement {
    let t = tokens(cx);
    // Where there is no room beside the label, the control starts at the left.
    let beside = window_size(window).0 >= 800.0;
    let line = problem.map(|text| {
        div()
            .id("problem")
            .role(Role::Alert)
            .aria_label(text)
            .flex()
            .when(beside, |line| line.justify_end())
            .items_center()
            .gap(dp(4.0))
            .text_support()
            .text_color(t.danger)
            .child(Icon::new(Icons::CircleAlert).flex_none().size(dp(14.0)).text_color(t.danger))
            .child(text)
            .test_support()
    });
    div().flex().flex_col().gap(dp(4.0)).child(row).children(line).into_any_element()
}
