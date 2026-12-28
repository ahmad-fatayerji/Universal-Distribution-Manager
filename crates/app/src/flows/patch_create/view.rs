//! The body of each step, and the finished patch.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Textarea;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::select::Select;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{PatchSummary, Preset, format};

use super::{Base, PatchCreateDialog};
use crate::flows::parts::{self, NOTHING_THERE, headline, say};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    DataBar, ErrorNotice, FormField, Notice, PathField, Segment, Tone, card, dialog_body, hint, text_input,
};

impl PatchCreateDialog {
    pub(super) fn new_version(&self, cx: &App) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(
                FormField::new("Folder with the new version")
                    .help("The patch brings an older copy up to what is in here.")
                    .error(self.missing_folder(&self.new_folder, cx))
                    .child(self.new_folder.clone()),
            )
            .when(self.answered, |column| {
                column.child(
                    Notice::info("patch-list-given", "Their file list is filled in")
                        .text("It says exactly which files the other person has. Choose the version they should get."),
                )
            })
    }

    /// The error of a folder field when nothing is there.
    fn missing_folder(&self, field: &Entity<PathField>, cx: &App) -> Option<&'static str> {
        let path = self.not_there.as_ref()?;
        (field.read(cx).path(cx).as_ref() == Some(path)).then_some(NOTHING_THERE)
    }

    pub(super) fn their_version(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let option = |id: &'static str, label: &'static str, help: &'static str| {
            Radio::new(id).label(label).child(div().text_support().text_color(t.secondary).child(help)).py(dp(6.0))
        };
        let selected = Base::ALL.iter().position(|base| *base == self.base);
        let column = div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(say("patch-which", "Which version does the other person have now?"))
            .child(
                RadioGroup::vertical("patch-base")
                    .gap(dp(4.0))
                    .selected_index(selected)
                    .child(option(
                        "base-known",
                        "A version this app knows",
                        "Picked from the versions of a folder in your library.",
                    ))
                    .child(option("base-folder", "A folder with that version", "A copy of it on this PC or a drive."))
                    .child(option(
                        "base-list",
                        "A file list they sent you",
                        "They export it from their app. The old files are not needed.",
                    ))
                    .on_click(cx.listener(|dialog, at: &usize, _, cx| {
                        dialog.base = Base::ALL[(*at).min(Base::ALL.len() - 1)];
                        cx.notify();
                    })),
            );
        match self.base {
            Base::Folder => column.child(
                FormField::new("Folder with the old version")
                    .error(self.missing_folder(&self.old_folder, cx))
                    .child(self.old_folder.clone()),
            ),
            Base::FileList => column.child(FormField::new("File list").child(self.file_list.clone())),
            Base::Known => column
                .child(FormField::new("Folder in your library").child(
                    Select::new(&self.items).placeholder("Choose a folder").accessibility_label("Folder").bg(t.surface),
                ))
                .when(self.item.is_some(), |column| {
                    column.child(
                        FormField::new("Their version").error(self.no_choice).child(
                            Select::new(&self.versions)
                                .placeholder("Choose a version")
                                .accessibility_label("Their version")
                                .bg(t.surface),
                        ),
                    )
                })
                .children(self.version_failure.clone().map(|f| ErrorNotice::new("patch-versions-error", f))),
        }
    }

    pub(super) fn file_step(&self, cx: &mut Context<Self>) -> Div {
        let presets = [
            (Preset::Balanced, "Balanced", "A good size in a reasonable time."),
            (Preset::Fast, "Faster", "Ready sooner; the patch is a bit bigger."),
            (Preset::MaximumSavings, "Smallest download", "Takes much longer to make."),
        ];
        let t = tokens(cx);
        let chosen = presets.iter().position(|(preset, ..)| *preset == self.preset).unwrap_or(0);
        let summary = format!("How to pack it: {}", presets[chosen].1);
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(
                FormField::new("Version name (optional)")
                    .help("Shown to the person who opens the patch.")
                    .child(text_input(&self.label, "Version name", cx)),
            )
            .child(
                FormField::new("Notes (optional)")
                    .child(Textarea::new(&self.notes).aria_label("Notes").bg(tokens(cx).surface)),
            )
            .child(FormField::new("Save the patch as").child(self.output.clone()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(dp(8.0))
                    .child(parts::disclosure("patch-preset-toggle", summary, self.show_preset).ml(dp(-10.0)).on_click(
                        cx.listener(|dialog, _, _, cx| {
                            dialog.show_preset = !dialog.show_preset;
                            cx.notify();
                        }),
                    ))
                    .when(self.show_preset, |column| {
                        let mut group = RadioGroup::vertical("patch-preset").gap(dp(4.0)).selected_index(Some(chosen));
                        for (at, (_, name, help)) in presets.into_iter().enumerate() {
                            group = group.child(
                                Radio::new(("preset", at))
                                    .label(name)
                                    .child(div().text_support().text_color(t.secondary).child(help))
                                    .py(dp(6.0)),
                            );
                        }
                        column.child(group.on_click(cx.listener(move |dialog, at: &usize, _, cx| {
                            dialog.preset = presets[(*at).min(2)].0;
                            cx.notify();
                        })))
                    }),
            )
    }

    pub(super) fn result(&self, summary: &PatchSummary, cx: &mut Context<Self>) -> Div {
        let smaller = format::saved_percent(summary.patch_bytes, summary.full_size)
            .map(|percent| format!(", {percent}% less"))
            .unwrap_or_default();
        let path = summary.path.display().to_string();
        let (copied, shown) = (path.clone(), summary.path.clone());
        let saved = summary.full_size.saturating_sub(summary.patch_bytes);
        dialog_body()
            .child(headline(Icons::CircleCheck, Tone::Success, "Your patch is ready", cx))
            .child(say(
                "patch-size",
                format!(
                    "It is {} instead of the full {}{smaller}. It changes {}.",
                    format::bytes(summary.patch_bytes),
                    format::bytes(summary.full_size),
                    format::plural(summary.changed_files, "file", "files")
                ),
            ))
            .child(
                DataBar::new("patch-bar")
                    .part(Segment::Here, "They already have", saved)
                    .other("In the patch file", summary.patch_bytes),
            )
            .child(
                card(cx)
                    .p(dp(16.0))
                    .gap(dp(12.0))
                    .child(
                        div()
                            .child(div().text_item_name().child("Send them this one file"))
                            .child(hint("For example on a USB drive. They open it with Open patch.", cx)),
                    )
                    .child(div().w_full().text_support().truncate().text_ellipsis_middle().child(path))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(dp(8.0))
                            .child(
                                Button::new("patch-show")
                                    .label("Show in Explorer")
                                    .icon(Icons::FolderOpen)
                                    .on_click(move |_, _, cx| cx.reveal_path(&shown)),
                            )
                            .child(Button::new("patch-copy").label("Copy location").icon(Icons::Copy).on_click(
                                move |_, window, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                                    crate::ui::toast(window, cx, "Location copied");
                                },
                            )),
                    ),
            )
    }
}
