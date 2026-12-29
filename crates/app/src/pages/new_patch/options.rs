//! *Options for this patch*: what hardly anybody changes. The fields are those of
//! the page, so there is nothing to confirm.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

use super::{NewPatchPage, PRESETS};
use crate::theme::dp;
use crate::ui::{
    ButtonExt as _, FormField, Segmented, dialog_body, dialog_footer, dialog_frame, dialog_title, text_area, text_input,
};

pub fn open(page: Entity<NewPatchPage>, window: &mut Window, cx: &mut App) {
    window.close_all_dialogs(cx);
    let (name, notes) = {
        let page = page.read(cx);
        (page.name.clone(), page.notes.clone())
    };
    let first = name.read(cx).focus_handle(cx);
    window.open_dialog(cx, move |dialog, window, cx| {
        let chosen = page.read(cx).preset(cx);
        let changed = page.clone();
        let preset = Segmented::new("patch-preset", PRESETS.map(|(_, name)| name), chosen, move |at, _, cx| {
            changed.update(cx, |page, cx| {
                page.preset = Some(at);
                page.settled(cx);
            });
        });
        let done = Button::new("options-done").caption("Done").on_click(|_, window, cx| window.close_dialog(cx));
        dialog_frame(dialog, false, window, cx)
            .w(dp(560.0).to_pixels(window.rem_size()))
            .title(dialog_title("Options for this patch"))
            .child(
                dialog_body()
                    .pt(dp(8.0))
                    .child(FormField::new("Speed or size").child(div().flex().child(preset.name("Speed or size"))))
                    .child(FormField::new("Name").child(text_input(&name, "Name")))
                    .child(FormField::new("Notes").child(text_area(&notes, "Notes"))),
            )
            .footer(dialog_footer(None, [done]))
    });
    first.focus(window, cx);
}
