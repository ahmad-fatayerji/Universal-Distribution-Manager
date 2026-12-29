//! The add-on dialog as it looks.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;

use super::super::parts::{muted, say};
use super::after::After;
use super::{ImportAddonDialog, Source, Stage};
use crate::dialogs::{DialogView, close_button};
use crate::nav::{self, ItemTab, Place};
use crate::theme::{dp, tokens};
use crate::ui::menu::{MenuRow, menu};
use crate::ui::{
    ButtonExt as _, DropZone, ErrorNotice, FormField, SkeletonRows, answer_footer, dialog_body, dropdown, text_input,
};

impl ImportAddonDialog {
    fn choosing(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.ask_folder {
            return self.folders();
        }
        let dialog = cx.entity();
        let drop = DropZone::new("addon-drop", "Drop a folder of changed files here", {
            let dialog = dialog.clone();
            move |paths, window, cx| {
                let Some(path) = paths.into_iter().next() else { return };
                let is_addon = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("udmaddon"));
                let source = if is_addon { Source::File } else { Source::Folder };
                dialog.update(cx, |dialog, cx| dialog.take(source, Some(path), window, cx));
            }
        })
        .action(
            Button::new("addon-folder")
                .caption("Choose folder")
                .track_focus(&self.primary)
                .on_click(cx.listener(|dialog, _, window, cx| dialog.browse(Source::Folder, window, cx))),
        )
        .action({
            let trigger = dropdown("addon-other", "Other ways", "Other ways to add one".into(), cx).h(dp(36.0));
            let entries = move |_: &mut App| {
                let entry = |label: &'static str, second: &'static str, source: Source| {
                    let dialog = dialog.clone();
                    let act = move |window: &mut Window, cx: &mut App| {
                        dialog.update(cx, |dialog, cx| match source {
                            Source::Changes => dialog.take(source, None, window, cx),
                            _ => dialog.browse(source, window, cx),
                        })
                    };
                    MenuRow::new(label, act).second(second).into()
                };
                vec![
                    entry("A modified copy…", "What differs from this folder", Source::Copy),
                    entry("What changed in this folder", "Since its version was read", Source::Changes),
                    entry("An add-on file…", "Exported from UDM", Source::File),
                ]
            };
            menu("addon-ways", trigger, entries, window, cx)
        });
        dialog_body().child(drop).into_any_element()
    }

    /// Which folder an opened file is for, which the file does not say.
    fn folders(&self) -> AnyElement {
        let body = dialog_body();
        let body = match &self.folders {
            None => body.child(SkeletonRows::new(3)),
            Some((_, ids)) if ids.is_empty() => {
                body.child(say("import-none", "Add the folder it was made for first, then open this file again."))
            }
            Some((list, _)) => {
                body.child(say("import-which", "Which folder is it for?").test_support()).child(list.clone())
            }
        };
        body.into_any_element()
    }

    fn review_body(&self, files: &Entity<super::list::Files>, cx: &mut Context<Self>) -> Div {
        let list = files.read(cx);
        if list.len() == 0 {
            let text = "Nothing there differs from your folder, so there is no add-on to make.";
            return dialog_body().child(say("addon-nothing", text).text_color(tokens(cx).fg_muted));
        }
        let (total, count) = (list.total(), list.len());
        let changes = matches!(self.reviewed, Some(udm_api::PackageSource::CurrentChanges));
        let private = list.has_private();
        dialog_body()
            .children(changes.then(|| muted("Your folder stays as it is; a copy of your changes is stored.", cx)))
            .child(files.clone())
            .child(
                div()
                    .child(say("addon-total", total.words(count)).test_support())
                    .children(private.then(|| muted("Private-looking files are left out unless ticked.", cx))),
            )
            .child(FormField::new("Name").child(text_input(&self.name, "Name")))
    }

    fn adding_body(&self, run: &Entity<super::super::run::JobRun>, cx: &mut Context<Self>) -> Div {
        let body = dialog_body().child(run.clone());
        if self.stored(cx).is_none() {
            return body;
        }
        match &self.after {
            After::Added(profile) => body.child(say("import-placed", format!("It is in {profile}, switched off."))),
            After::Choosing { list, .. } => {
                body.child(say("which-profile", "Which profile gets it?")).child(list.clone())
            }
            _ => body.child(say("import-off", "It is not switched on yet.")),
        }
    }
}

impl DialogView for ImportAddonDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Add an add-on".into()
    }

    fn holds_work(&self, _cx: &App) -> bool {
        matches!(self.stage, Stage::Reading | Stage::Review(_))
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let failure = self.failure.clone().map(|failure| ErrorNotice::new("import-error", failure));
        let back = |cx: &mut Context<Self>| {
            Button::new("import-back")
                .caption("Back")
                .on_click(cx.listener(|dialog, _, window, cx| dialog.back(window, cx)))
        };
        let primary = |label: &'static str, focus: &FocusHandle| {
            Button::new("import-next").primary().caption(label).track_focus(focus)
        };
        let mut reason = None;
        let buttons = match &self.stage {
            Stage::Choosing => vec![close_button("Cancel")],
            Stage::Reading => vec![close_button("Cancel").track_focus(&self.primary)],
            Stage::Failed(_) => {
                let back = self.can_go_back().then(|| back(cx));
                back.into_iter().chain([close_button("Close").track_focus(&self.primary)]).collect()
            }
            Stage::Review(files) => {
                let files = files.clone();
                let mut buttons: Vec<Button> = self.can_go_back().then(|| back(cx)).into_iter().collect();
                let list = files.read(cx);
                if list.len() == 0 {
                    buttons.push(close_button("Close").track_focus(&self.primary));
                } else {
                    reason = self.missing(list, cx);
                    let busy = self.request.is_some();
                    buttons.push(close_button("Cancel"));
                    buttons.push(
                        primary("Add add-on", &self.primary)
                            .loading(busy)
                            .main_off(reason.is_some() || busy, &tokens(cx))
                            .on_click(cx.listener(|dialog, _, window, cx| dialog.add(window, cx))),
                    );
                }
                buttons
            }
            Stage::Adding(_, run) => {
                let run = run.read(cx);
                let mut buttons = run.controls();
                if !run.has_succeeded() {
                    buttons.push(close_button(run.leave_label()).track_focus(&self.primary));
                } else {
                    match &self.after {
                        After::NotAsked | After::Loading => {
                            buttons.push(close_button("Done"));
                            buttons.push(
                                primary("Add to a profile", &self.primary)
                                    .loading(matches!(self.after, After::Loading))
                                    .on_click(cx.listener(|dialog, _, window, cx| dialog.ask_profile(window, cx))),
                            );
                        }
                        After::Choosing { .. } | After::Saving => {
                            buttons.push(close_button("Done").track_focus(&self.primary));
                        }
                        After::Added(_) => {
                            let item = self.item;
                            buttons.push(close_button("Done").track_focus(&self.primary));
                            buttons.push(Button::new("import-show").caption("Show add-ons").on_click(
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    if let Some(id) = item {
                                        nav::go(Place::Folder { id, tab: ItemTab::Profiles }, window, cx);
                                    }
                                },
                            ));
                        }
                    }
                }
                buttons
            }
        };
        answer_footer(failure, reason, buttons, cx)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Review(_)) {
            self.add(window, cx);
        }
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.starting_focus(cx))
    }
}

impl Render for ImportAddonDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.stage {
            Stage::Choosing => self.choosing(window, cx),
            Stage::Reading => dialog_body()
                .child(
                    say("addon-reading", "Looking at the files. They are only read.").text_color(tokens(cx).fg_muted),
                )
                .child(SkeletonRows::new(3))
                .into_any_element(),
            Stage::Failed(failure) => {
                dialog_body().child(ErrorNotice::new("addon-error", failure.clone())).into_any_element()
            }
            Stage::Review(files) => {
                let files = files.clone();
                self.review_body(&files, cx).into_any_element()
            }
            Stage::Adding(_, run) => {
                let run = run.clone();
                self.adding_body(&run, cx).into_any_element()
            }
        }
    }
}
