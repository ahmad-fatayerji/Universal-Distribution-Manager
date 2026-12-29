use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::lines::said;
use crate::ui::{ButtonExt as _, dialog_footer, dialog_frame, dialog_title};

/// A short decision. The button says what happens ("Stop sharing"), never "OK".
#[derive(Clone)]
pub struct ConfirmSpec {
    pub title: SharedString,
    pub message: SharedString,
    pub action: SharedString,
    /// Removes or overwrites something: the button is red and *Cancel* has the
    /// focus, so that Enter does no harm. Otherwise Enter confirms.
    pub destructive: bool,
}

/// Asks before doing. Replaces any open dialog, as dialogs never stack. A click
/// beside it is a no.
pub fn confirm(
    spec: ConfirmSpec,
    window: &mut Window,
    cx: &mut App,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
) {
    crate::nav::keep_settings(window, cx);
    window.close_all_dialogs(cx);
    let on_confirm = Rc::new(on_confirm);
    let (confirm_focus, cancel_focus) = (cx.focus_handle(), cx.focus_handle());
    let first = if spec.destructive { cancel_focus.clone() } else { confirm_focus.clone() };
    window.open_dialog(cx, move |dialog, window, cx| {
        let run = on_confirm.clone();
        let button = Button::new("confirm")
            .track_focus(&confirm_focus)
            .caption(spec.action.clone())
            .map(|button| if spec.destructive { button.danger() } else { button.primary() })
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                run(window, cx);
            });
        let cancel = Button::new("cancel")
            .track_focus(&cancel_focus)
            .caption("Cancel")
            .on_click(|_, window, cx| window.close_dialog(cx));
        let run = on_confirm.clone();
        let destructive = spec.destructive;
        dialog_frame(dialog, false, window, cx)
            .title(dialog_title(spec.title.clone()))
            .w(dp(460.0).to_pixels(window.rem_size()))
            .child(div().pt(dp(8.0)).text_body().text_color(tokens(cx).fg_muted).child(said(spec.message.clone())))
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
