//! The surface that rows lie on, and the keys of a list: the arrows move, Enter
//! opens.

use gpui_kit::*;

use crate::theme::{dp, tokens};

actions!(list, [SelectPrevious, SelectNext, OpenSelected]);

const CONTEXT: &str = "List";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("enter", OpenSelected, Some(CONTEXT)),
    ]);
}

/// How far the keys of a long way go in a list: `Home` and `End` to its ends,
/// `Page up` and `Page down` over eight rows. The step is to be cut to the list.
pub fn far_step(event: &KeyDownEvent) -> Option<isize> {
    const PAGE: isize = 8;
    if event.keystroke.modifiers.modified() {
        return None;
    }
    match event.keystroke.key.as_str() {
        "home" => Some(isize::MIN),
        "end" => Some(isize::MAX),
        "pageup" => Some(-PAGE),
        "pagedown" => Some(PAGE),
        _ => None,
    }
}

/// The surface that rows lie on: one box, 4 of padding, no lines between.
pub fn surface(cx: &App) -> Div {
    let t = tokens(cx);
    div().flex().flex_col().p(dp(4.)).rounded(px(14.)).border_1().border_color(t.border).bg(t.surface)
}
