//! A change as it looks: what there is now, how much it takes, at most one thing
//! in the way, and the rest behind *Details*.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ChangeList, ConflictChoice, JobState, UpdatePreview, format};

use super::model::{
    self, Choices, Issue, can_choose_history, needed_space, nothing_to_do, plan, relationship_line, size_change,
    source_line, space_shortage, stays_line, unavailable_advice,
};
use super::{Change, Host, Stage, leaves_room_for_caution};
use crate::flows::file_list::FileList;
use crate::flows::parts::{button_row, join_names, muted, outcome, say};
use crate::nav::{self, Dialog};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ButtonExt as _, DataBar, Disclosure, ErrorNotice, JobProgressBar, Notice, Segmented, SkeletonRows, link,
};

/// The kinds of change, in the order they are shown.
fn change_lists(preview: &UpdatePreview) -> [(&'static str, &ChangeList); 4] {
    [
        ("added", &preview.added),
        ("changed", &preview.modified),
        ("removed", &preview.removed),
        ("moved", &preview.moved),
    ]
}

fn column() -> Div {
    div().flex().flex_col().gap(dp(16.0))
}

impl Render for Change {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = column();
        let on_page = self.host == Host::Page;
        let buttons = if on_page { self.buttons(cx) } else { Vec::new() };
        match &self.stage {
            Stage::Comparing(done) => body
                .child(say("preview-comparing", "Comparing. Your files are only read.").text_color(tokens(cx).fg_muted))
                .map(|body| match done {
                    Some(done) => body.child(JobProgressBar::new("preview-progress", Some(*done))),
                    None => body.child(SkeletonRows::new(2)),
                }),
            Stage::Failed(failure) => {
                let change = cx.entity();
                body.child(
                    ErrorNotice::new("preview-error", failure.clone())
                        .on_retry(move |window, cx| change.update(cx, |change, cx| change.compare_again(window, cx))),
                )
            }
            Stage::Ready(preview) => {
                let preview = preview.clone();
                let refused = on_page.then(|| self.refusal(cx)).flatten();
                body.child(self.ready(&preview, buttons, cx)).children(refused)
            }
            Stage::Running(preview, run) => {
                let switched_off = !preview.dropped_packages.is_empty() && run.read(cx).has_succeeded();
                let folder = run.read(cx).job().and_then(|job| job.collection).filter(|_| switched_off);
                let names = join_names(&preview.dropped_packages);
                let said = div().flex().flex_col().gap(dp(8.0)).child(run.clone());
                let said = said.children(folder.map(|id| {
                    let text = format!("{names} switched off, still stored");
                    let (change, t) = (cx.entity(), tokens(cx));
                    div().flex().flex_wrap().gap(dp(8.0)).child(muted(text, cx)).child(div().text_support().child(
                        link("run-show-addons", "Show add-ons", &t, {
                            move |_, window, cx| change.update(cx, |change, cx| change.show_addons(id, window, cx))
                        }),
                    ))
                }));
                let state = run.read(cx).job().map(|job| &job.state);
                match state {
                    Some(JobState::Completed(_) | JobState::Cancelled) if on_page => body.child(outcome(said, buttons)),
                    _ => body.child(said).children((!buttons.is_empty()).then(|| button_row(buttons))),
                }
            }
        }
    }
}

impl Change {
    fn ready(&mut self, preview: &UpdatePreview, buttons: Vec<Button>, cx: &mut Context<Self>) -> Div {
        let choices = self.choices(preview);
        let page = self.host == Host::Page;
        if nothing_to_do(preview) {
            return column().child(say("preview-same", "Your folder already has exactly these files."));
        }
        let summary = match page {
            true => say("preview-becomes", model::becomes_line(preview)).text_card_title(),
            false => say("preview-now", model::now_line(preview, self.switch.as_ref())).text_color(tokens(cx).fg_muted),
        }
        .test_support();
        column()
            .child(summary)
            .children((!page).then(|| bar(preview)).flatten())
            .children(can_choose_history(preview).then(|| {
                let keep = Checkbox::new("preview-keep")
                    .label(model::keep_label(preview))
                    .checked(choices.keep_previous)
                    .on_click(cx.listener(|change, keep: &bool, _, cx| {
                        change.keep_previous = Some(*keep);
                        cx.notify();
                    }));
                let lost = (!choices.keep_previous).then(|| {
                    let text = model::not_kept_line(preview);
                    say("preview-not-kept", text)
                        .text_support()
                        .text_color(tokens(cx).fg_muted)
                        .pl(dp(24.0))
                        .test_support()
                });
                div().flex().flex_col().gap(dp(4.0)).child(keep).children(lost)
            }))
            .children(self.notice(preview, choices, cx))
            .child(self.details(preview, choices, buttons, cx))
    }

    /// The most urgent thing in the way, with what to do about it.
    fn notice(&self, preview: &UpdatePreview, choices: Choices, cx: &mut Context<Self>) -> Option<AnyElement> {
        let again = |cx: &mut Context<Self>| {
            Button::new("check-again")
                .label("Check again")
                .slim()
                .on_click(cx.listener(|change, _, window, cx| change.compare_again(window, cx)))
        };
        let issue = model::issue(preview, choices);
        if let Some((title, text)) = self.caution.clone().filter(|_| leaves_room_for_caution(issue)) {
            return Some(Notice::warning("preview-caution", title).text(text).into_any_element());
        }
        let issue = issue?;
        let notice = match issue {
            Issue::Programs => {
                let names = join_names(&preview.blocked_by);
                Notice::warning("preview-blocked", format!("Close {names} first"))
                    .text(match preview.blocked_by.len() {
                        1 => "It has files of this folder open.",
                        _ => "They have files of this folder open.",
                    })
                    .action(again(cx))
            }
            Issue::Unavailable => Notice::warning("preview-unavailable", "Some of it is not available")
                .text(unavailable_advice(preview))
                .action(again(cx)),
            Issue::Space => {
                // A dialog is made again afterwards; a page is still there.
                let back_to = (self.host == Host::Dialog).then(|| preview.source.clone());
                let cleanup = Dialog::Cleanup { item: None, back_to };
                Notice::warning("preview-space", "Not enough free space")
                    .text(space_shortage(preview, choices.keep_previous).unwrap_or_default())
                    .action(
                        Button::new("free-space")
                            .label("Free up space…")
                            .slim()
                            .on_click(move |_, window, cx| nav::open_dialog(cleanup.clone(), window, cx)),
                    )
            }
            Issue::Conflicts => return Some(self.conflict_choice(preview, cx)),
            Issue::LosesEdits => Notice::warning("preview-loses", "Your changes will be lost")
                .text("Keep them as a new version first if you need them."),
            Issue::DroppedAddons => {
                let names = join_names(&preview.dropped_packages);
                Notice::info("preview-addons", format!("{names} will be switched off")).text(
                    match preview.dropped_packages.len() {
                        1 => "It does not fit this version and stays stored.",
                        _ => "They do not fit this version and stay stored.",
                    },
                )
            }
        };
        Some(notice.into_any_element())
    }

    fn conflict_choice(&self, preview: &UpdatePreview, cx: &mut Context<Self>) -> AnyElement {
        let count = preview.conflicts.len() as u64;
        let title = match count {
            1 => "1 file of yours is in the way".to_string(),
            _ => format!("{} of yours are in the way", format::plural(count, "file", "files")),
        };
        let names: Vec<_> = preview.conflicts.iter().map(|c| c.path.as_str().to_string()).collect();
        let notice = Notice::warning("preview-conflicts", title).text(if names.len() <= 2 {
            join_names(&names)
        } else {
            "See Details for their names.".into()
        });
        let selected = match self.conflicts {
            ConflictChoice::Stop => 2,
            ConflictChoice::KeepCopies => 0,
            ConflictChoice::Overwrite => 1,
        };
        let change = cx.entity();
        let choice =
            Segmented::new("conflict-choice", ["Keep my copies", "Replace them"], selected, move |at, _, cx| {
                change.update(cx, |change, cx| {
                    change.conflicts = if at == 0 { ConflictChoice::KeepCopies } else { ConflictChoice::Overwrite };
                    cx.notify();
                })
            });
        div()
            .flex()
            .flex_col()
            .gap(dp(8.0))
            .child(notice)
            .child(choice)
            .children(match self.conflicts {
                ConflictChoice::Stop => None,
                ConflictChoice::KeepCopies => Some(muted("Yours stay beside the new ones.", cx)),
                ConflictChoice::Overwrite => Some(muted("Your changes in these files will be lost.", cx)),
            })
            .into_any_element()
    }

    /// The rest, closed at first. `buttons` stand beside it while it is closed, so
    /// that a small window shows them.
    fn details(
        &self,
        preview: &UpdatePreview,
        choices: Choices,
        buttons: Vec<Button>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let toggle =
            Disclosure::new("change-details", "Details", self.details).on_toggle(cx.listener(|change, _, _, cx| {
                change.details = !change.details;
                cx.notify();
            }));
        if !self.details {
            let row = div().flex().flex_wrap().items_start().justify_between().gap(dp(12.0)).child(toggle);
            return row.children((!buttons.is_empty()).then(|| button_row(buttons))).into_any_element();
        }
        let disk = preview.disk;
        let notes = preview.notes.clone().map(|notes| say("preview-notes", notes));
        let space = format!(
            "Needs {} free while it runs, {} is free",
            format::bytes(needed_space(&disk, choices.keep_previous)),
            format::bytes(disk.available)
        );
        let switched_off = (self.caution.is_some() && !preview.dropped_packages.is_empty())
            .then(|| format!("{} will be switched off", join_names(&preview.dropped_packages)));
        let facts = [
            relationship_line(preview),
            stays_line(preview),
            switched_off,
            Some(space),
            Some(format!("Folder afterwards: {}", size_change(disk.final_change))),
            Some(source_line(preview)),
        ];
        let rest = div()
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .pt(dp(8.0))
            .pl(dp(20.0))
            .children(notes)
            .children(self.conflict_list.clone())
            .child(self.changes(preview, cx))
            .child(div().children(facts.into_iter().flatten().map(|fact| muted(fact, cx))));
        column()
            .child(div().flex().flex_col().child(toggle).child(rest))
            .children((!buttons.is_empty()).then(|| button_row(buttons)))
            .into_any_element()
    }

    /// How many files are added, changed, removed and moved, each with their names
    /// behind it.
    fn changes(&self, preview: &UpdatePreview, cx: &mut Context<Self>) -> Div {
        let kinds = change_lists(preview).into_iter().enumerate().filter(|(_, (_, list))| list.count > 0);
        div().flex().flex_col().children(kinds.map(|(at, (verb, list))| {
            let size = if list.bytes > 0 { format!(" · {}", format::bytes(list.bytes)) } else { String::new() };
            let text = format!("{} {verb}{size}", format::plural(list.count, "file", "files"));
            if list.examples.is_empty() {
                return muted(text, cx).h(dp(28.0)).flex().items_center().into_any_element();
            }
            let names = Disclosure::new(verb, text, self.lists[at].is_some())
                .on_toggle(cx.listener(move |change, _, _, cx| change.toggle_list(at, cx)));
            div().flex().flex_col().child(names).children(self.lists[at].clone()).into_any_element()
        }))
    }

    pub(super) fn toggle_list(&mut self, at: usize, cx: &mut Context<Self>) {
        let Stage::Ready(preview) = &self.stage else { return };
        self.lists[at] = match self.lists[at] {
            Some(_) => None,
            None => {
                let (verb, list) = change_lists(preview)[at];
                Some(cx.new(|cx| FileList::of_changes(format!("Files that are {verb}"), list, cx)))
            }
        };
        cx.notify();
    }
}

/// How much is here already and how much is not.
fn bar(preview: &UpdatePreview) -> Option<DataBar> {
    let plan = plan(preview);
    if plan.download == 0 && plan.from_file == 0 {
        return None;
    }
    let bar = DataBar::new("preview-data").here(plan.here).download(plan.download);
    Some(bar.other("From the patch file", plan.from_file))
}
