//! The body of a preview that is ready.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ChangeList, ConflictChoice, UpdatePreview, UpdateSource, VersionLabel, format};

use super::PreviewDialog;
use super::model::{
    Choices, can_choose_history, loses_edits, needed_space, nothing_to_do, plan, relationship_line, saving_line,
    size_change, source_line, space_shortage, stays_line, unavailable_advice,
};
use crate::flows::file_list::FileList;
use crate::flows::parts::{self, ChangeRow, join_names, say};
use crate::nav::{self, Dialog};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{KeyValueList, Notice, Tone, VersionArrow, VersionTitle, card, dialog_body, dialog_part, hint};

/// Notes longer than this open with a few lines and a button for the rest.
const LONG_NOTES: usize = 280;
const NOTE_LINES: usize = 4;

/// The kinds of change, in the order they are shown.
fn change_lists(preview: &UpdatePreview) -> [(&'static str, Icons, &ChangeList); 4] {
    [
        ("added", Icons::FilePlus, &preview.added),
        ("changed", Icons::FilePen, &preview.modified),
        ("removed", Icons::FileMinus, &preview.removed),
        ("moved", Icons::FolderInput, &preview.moved),
    ]
}

impl PreviewDialog {
    pub(super) fn ready(&self, preview: &UpdatePreview, cx: &mut Context<Self>) -> Div {
        let choices = self.choices(preview);
        if nothing_to_do(preview) {
            return dialog_body()
                .child(parts::headline(Icons::CircleCheck, Tone::Success, "There is nothing to do", cx))
                .child(say("preview-same", "Your folder already has exactly these files."))
                .child(card(cx).p(dp(12.0)).child(VersionTitle::new(preview.to.clone()).wrap()));
        }
        dialog_body()
            .child(self.direction(preview, choices, cx))
            .children(self.problems(preview, choices, cx))
            .children(self.conflicts(preview, cx))
            .children(dropped(preview))
            .child(self.transfer(preview, cx))
            .children(self.notes(preview, cx))
            .child(self.space(preview, choices, cx))
            .child(self.changes(preview, cx))
    }

    fn direction(&self, preview: &UpdatePreview, choices: Choices, cx: &App) -> Div {
        let column = div().flex().flex_col().gap(dp(8.0));
        match (&preview.source, &self.switch) {
            (UpdateSource::Profile { .. }, Some(switch)) => column
                .child(names(switch.from.clone(), switch.to.clone(), cx))
                .child(say("preview-stays", stays_line(&preview.to, &preview.source))),
            (UpdateSource::Restore { .. } | UpdateSource::Profile { .. }, _) => column
                .child(card(cx).p(dp(12.0)).child(VersionTitle::new(preview.to.clone()).wrap()))
                .child(say("preview-stays", stays_line(&preview.to, &preview.source)))
                .when(loses_edits(preview, choices), |column| {
                    column.child(hint("To keep them, cancel and record them as a version first.", cx))
                }),
            _ => match &preview.from {
                Some(from) => column.child(VersionArrow::new(from.clone(), preview.to.clone())).children(
                    relationship_line(preview)
                        .map(|line| say("preview-relationship", line).text_support().text_color(tokens(cx).secondary)),
                ),
                None => column
                    .child(from_empty(preview.to.clone(), cx))
                    .child(say("preview-new", "The folder is empty. It will be filled with this version.")),
            },
        }
    }

    /// What stands in the way, each with what to do about it.
    fn problems(&self, preview: &UpdatePreview, choices: Choices, cx: &mut Context<Self>) -> Vec<Notice> {
        let mut notices = Vec::new();
        let again = |cx: &mut Context<Self>, id: &'static str| {
            Button::new(id)
                .label("Check again")
                .h(dp(32.0))
                .on_click(cx.listener(|dialog, _, window, cx| dialog.compare_again(window, cx)))
        };
        if !preview.blocked_by.is_empty() {
            let has = if preview.blocked_by.len() == 1 { "has" } else { "have" };
            notices.push(
                Notice::warning("preview-blocked", "Close these programs first")
                    .text(format!("{} {has} files of this folder open.", join_names(&preview.blocked_by)))
                    .action(again(cx, "again-blocked")),
            );
        }
        if preview.unavailable_bytes > 0 {
            notices.push(
                Notice::warning("preview-unavailable", "Some data is not available right now")
                    .text(unavailable_advice(preview))
                    .action(again(cx, "again-unavailable")),
            );
        }
        if let Some(text) = space_shortage(preview, choices.keep_previous) {
            let cleanup = Dialog::Cleanup { item: None, back_to: Some(preview.source.clone()) };
            notices.push(
                Notice::warning("preview-space", "Not enough free space")
                    .text(text)
                    .action(
                        Button::new("free-space")
                            .label("Free up space…")
                            .h(dp(32.0))
                            .on_click(move |_, window, cx| nav::open_dialog(cleanup.clone(), window, cx)),
                    )
                    .action(again(cx, "again-space")),
            );
        }
        notices
    }

    fn conflicts(&self, preview: &UpdatePreview, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let files = self.conflict_list.clone()?;
        let t = tokens(cx);
        let count = preview.conflicts.len() as u64;
        let title = format!("{} of yours would be in the way", format::plural(count, "file", "files"));
        let selected = match self.conflicts {
            ConflictChoice::Stop => 0,
            ConflictChoice::KeepCopies => 1,
            ConflictChoice::Overwrite => 2,
        };
        let option = |id: &'static str, label: &'static str, help: &'static str| {
            Radio::new(id).label(label).child(div().text_support().text_color(t.secondary).child(help)).py(dp(6.0))
        };
        Some(
            dialog_part("conflicts", title).child(files).child(
                RadioGroup::vertical("conflict-choice")
                    .gap(dp(4.0))
                    .selected_index(Some(selected))
                    .child(option(
                        "conflict-stop",
                        "Do not install",
                        "Nothing changes until you decide what to do with these files.",
                    ))
                    .child(option(
                        "conflict-keep",
                        "Keep my copies",
                        "The new files are installed and yours are kept beside them under another name.",
                    ))
                    .child(option(
                        "conflict-replace",
                        "Replace my files",
                        "The new files take their place and your changes in them are lost.",
                    ))
                    .on_click(cx.listener(|dialog, at: &usize, _, cx| {
                        dialog.conflicts =
                            [ConflictChoice::Stop, ConflictChoice::KeepCopies, ConflictChoice::Overwrite][(*at).min(2)];
                        cx.notify();
                    })),
            ),
        )
    }

    fn transfer(&self, preview: &UpdatePreview, cx: &App) -> Stateful<Div> {
        dialog_part("transfer", "What it takes")
            .child(plan(preview).bar("preview-data"))
            .child(say("preview-saving", saving_line(preview)))
            .child(hint(source_line(preview), cx))
    }

    fn notes(&self, preview: &UpdatePreview, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let notes = preview.notes.clone()?;
        let long = notes.chars().count() > LONG_NOTES || notes.lines().count() > NOTE_LINES;
        let all = self.all_notes;
        let text = say("preview-notes", notes).when(long && !all, |text| text.line_clamp(NOTE_LINES));
        Some(dialog_part("notes", "What is new").child(text).when(long, |block| {
            let label = if all { "Show less" } else { "Show all" };
            block.child(
                div().flex().child(
                    Button::new("preview-all-notes")
                        .ghost()
                        .ml(dp(-10.0))
                        .h(dp(32.0))
                        .label(label)
                        .accessibility_label(format!("{label}: what is new"))
                        .on_click(cx.listener(|dialog, _, _, cx| {
                            dialog.all_notes = !dialog.all_notes;
                            cx.notify();
                        })),
                ),
            )
        }))
    }

    fn space(&self, preview: &UpdatePreview, choices: Choices, cx: &mut Context<Self>) -> Stateful<Div> {
        let disk = preview.disk;
        let can_keep = can_choose_history(preview);
        // The real amount, beside the choice that it belongs to.
        let cost = match disk.kept_history {
            0 => "no extra space".to_string(),
            bytes => format!("{} more space", format::bytes(bytes)),
        };
        let facts = KeyValueList::new()
            .row(
                "While updating",
                format!(
                    "Needs {} free; {} is free",
                    format::bytes(needed_space(&disk, choices.keep_previous)),
                    format::bytes(disk.available)
                ),
            )
            .row("Folder afterwards", size_change(disk.final_change));
        dialog_part("space", "Space on this PC").child(facts).when(can_keep, |block| {
            block.child(
                Checkbox::new("preview-keep")
                    .label(format!("Keep the previous version to go back to ({cost})"))
                    .checked(choices.keep_previous)
                    .py(dp(6.0))
                    .on_click(cx.listener(|dialog, keep: &bool, _, cx| {
                        dialog.keep_previous = Some(*keep);
                        cx.notify();
                    })),
            )
        })
    }

    fn changes(&self, preview: &UpdatePreview, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut shown = Vec::with_capacity(4);
        let mut rows = Vec::with_capacity(4);
        for (at, (verb, icon, list)) in change_lists(preview).into_iter().enumerate() {
            if list.count == 0 {
                continue;
            }
            let size = if list.bytes > 0 { format!(" · {}", format::bytes(list.bytes)) } else { String::new() };
            shown.push(at);
            rows.push(ChangeRow {
                id: verb,
                icon,
                text: format!("{} {verb}{size}", format::plural(list.count, "file", "files")),
                named: !list.examples.is_empty(),
                files: self.lists[at].clone(),
            });
        }
        let view = cx.entity();
        let toggle = move |row: usize, _: &mut Window, cx: &mut App| {
            if let Some(&at) = shown.get(row) {
                view.update(cx, |dialog, cx| dialog.toggle_list(at, cx));
            }
        };
        dialog_part("changes", "Files that change").child(parts::change_rows(rows, toggle, cx))
    }

    pub(super) fn toggle_list(&mut self, at: usize, cx: &mut Context<Self>) {
        let super::Stage::Ready(preview) = &self.stage else { return };
        self.lists[at] = match self.lists[at] {
            Some(_) => None,
            None => {
                let (verb, _, list) = change_lists(preview)[at];
                Some(cx.new(|cx| FileList::of_changes(format!("Files that are {verb}"), list, cx)))
            }
        };
        cx.notify();
    }
}

/// The add-ons that the new version does not fit.
fn dropped(preview: &UpdatePreview) -> Option<Notice> {
    let names = &preview.dropped_packages;
    if names.is_empty() {
        return None;
    }
    let title = format!("{} will be switched off", format::plural(names.len() as u64, "add-on", "add-ons"));
    let fits = if names.len() == 1 { "does not fit" } else { "do not fit" };
    // Not "the new version": it may well be an older one.
    let version = preview.to.title.as_deref().unwrap_or("the version you chose");
    Some(Notice::info("preview-addons", title).text(format!(
        "{} {fits} {version}. Nothing is deleted: add-ons stay stored in the Profiles tab.",
        join_names(names)
    )))
}

/// One side of a change: what is there now, or what will be.
fn side(caption: &'static str, what: impl IntoElement, cx: &App) -> Div {
    card(cx)
        .flex_1()
        .min_w_0()
        .p(dp(12.0))
        .gap(dp(4.0))
        .child(div().text_badge().text_color(tokens(cx).secondary).child(caption))
        .child(what)
}

/// Both sides with the arrow between them.
fn change(now: Div, after: Div, cx: &App) -> Div {
    let arrow = Icon::new(Icons::ArrowRight).size(dp(20.0)).text_color(tokens(cx).secondary);
    div()
        .flex()
        .items_stretch()
        .gap(dp(8.0))
        .child(now)
        .child(div().flex().flex_none().items_center().child(arrow))
        .child(after)
}

/// A new or empty folder: no version is there, so none is made up.
fn from_empty(to: VersionLabel, cx: &App) -> Div {
    let now = side("Now", div().text_item_name().child("Empty folder"), cx);
    change(now, side("Will become", VersionTitle::new(to).wrap(), cx), cx)
}

/// Two names with an arrow between them, for switching profiles.
fn names(from: String, to: String, cx: &App) -> Div {
    let name = |name: String| div().text_item_name().line_clamp(2).child(name);
    change(side("Now", name(from), cx), side("Will become", name(to), cx), cx)
}
