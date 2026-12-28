use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::dialog_footer;

/// A short decision. The button says what happens ("Stop sharing"), never "OK".
pub struct ConfirmSpec {
    pub title: SharedString,
    pub message: SharedString,
    pub action: SharedString,
    /// Removes or overwrites something: the button is red and *Cancel* has the
    /// focus, so that Enter does no harm. Otherwise Enter confirms.
    pub destructive: bool,
}

/// Asks before doing. Replaces any open dialog, as dialogs never stack.
pub fn confirm(
    spec: ConfirmSpec,
    window: &mut Window,
    cx: &mut App,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
) {
    window.close_all_dialogs(cx);
    let on_confirm = Rc::new(on_confirm);
    let (confirm_focus, cancel_focus) = (cx.focus_handle(), cx.focus_handle());
    let first = if spec.destructive { cancel_focus.clone() } else { confirm_focus.clone() };
    window.open_dialog(cx, move |dialog, window, cx| {
        let run = on_confirm.clone();
        let button = Button::new("confirm")
            .track_focus(&confirm_focus)
            .label(spec.action.clone())
            .map(|button| if spec.destructive { button.danger() } else { button.primary() })
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                run(window, cx);
            });
        let cancel = Button::new("cancel")
            .track_focus(&cancel_focus)
            .label("Cancel")
            .on_click(|_, window, cx| window.close_dialog(cx));
        let run = on_confirm.clone();
        let destructive = spec.destructive;
        dialog
            .title(spec.title.clone())
            .bg(tokens(cx).raised)
            .w(dp(440.0).to_pixels(window.rem_size()))
            .overlay_closable(false)
            .close_button(false)
            .child(div().text_body().py(dp(8.0)).child(spec.message.clone()))
            .footer(dialog_footer(None, [cancel, button]))
            .on_ok(move |_, window, cx| {
                if !destructive {
                    run(window, cx);
                }
                !destructive
            })
    });
    first.focus(window, cx);
}
