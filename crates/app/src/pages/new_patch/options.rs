//! *Options for this patch*: what hardly anybody changes. The fields are those of
//! the page, so there is nothing to confirm.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;

use super::{NewPatchPage, PRESETS, Which, preset_words};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::lines::said;
use crate::ui::{
    ButtonExt as _, FormField, Segmented, dialog_body, dialog_footer, dialog_frame, dialog_title, text_area, text_input,
};

/// The name of the new version, not of the file.
const NAME: &str = "Name of the new version";
const NEWS: &str = "What\u{2019}s new";

/// The name the new version has, if it has one; otherwise what one looks like.
pub(super) fn name_hint(page: &NewPatchPage, cx: &App) -> String {
    let named = page.version_of(Which::New, cx).and_then(|(_, version)| version.title.clone());
    named.unwrap_or_else(|| "For example: December Update".into())
}

pub fn open(page: Entity<NewPatchPage>, window: &mut Window, cx: &mut App) {
    window.close_all_dialogs(cx);
    let (name, notes) = {
        let page = page.read(cx);
        (page.name.clone(), page.notes.clone())
    };
    // The name the version has already stands in the field, which may stay empty then.
    let hint = name_hint(page.read(cx), cx);
    name.update(cx, |name, cx| name.set_placeholder(hint, window, cx));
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
        let done =
            Button::new("options-done").primary().caption("Done").on_click(|_, window, cx| window.close_dialog(cx));
        let means = div().id("preset-means").text_body().text_color(tokens(cx).fg_muted);
        let means = means.child(said(preset_words(PRESETS[chosen].0)));
        dialog_frame(dialog, false, window, cx)
            .w(dp(520.0).to_pixels(window.rem_size()))
            .title(dialog_title("Options for this patch"))
            .child(
                dialog_body()
                    .pt(dp(8.0))
                    .gap(dp(22.0))
                    .child(FormField::new("Speed or size").child(preset.name("Speed or size").wide()).child(means))
                    .child(FormField::new(NAME).child(text_input(&name, NAME)))
                    .child(FormField::new(NEWS).child(text_area(&notes, NEWS))),
            )
            .footer(dialog_footer(None, [done]))
    });
    first.focus(window, cx);
}
