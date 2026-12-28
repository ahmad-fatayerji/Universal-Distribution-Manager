//! What the sections share about controls.

use gpui_kit::component::input::InputEvent;
use gpui_kit::*;

use crate::ui::Segmented;

/// Enter or leaving a field saves it.
pub fn is_done(event: &InputEvent) -> bool {
    matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
}

/// A few short choices side by side. `name` is what they choose, e.g. "Text
/// size"; screen readers hear "Text size: Large". A saved value that is not
/// among them leaves all of them unchosen.
pub fn choices<T: Copy + PartialEq + 'static>(
    name: &'static str,
    options: &[(T, &'static str)],
    selected: T,
    pick: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Segmented {
    let (values, labels): (Vec<T>, Vec<&'static str>) = options.iter().copied().unzip();
    let at = values.iter().position(|value| *value == selected).unwrap_or(values.len());
    let select = move |at: usize, window: &mut Window, cx: &mut App| {
        if let Some(value) = values.get(at) {
            pick(*value, window, cx);
        }
    };
    Segmented::new(name, labels, at, select).name(name)
}
