//! The steps of the add-on dialog as they look.

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::select::Select;
use gpui_kit::component::{Disableable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::super::parts::say;
use super::after::After;
use super::{ImportAddonDialog, Source, Stage};
use crate::dialogs::{DialogView, close_button};
use crate::nav::{self, ItemTab, Page};
use crate::theme::{dp, tokens};
use crate::ui::{
    ErrorNotice, FormField, Notice, SkeletonRows, answer_footer, dialog_body, dialog_part, hint, text_input,
};

/// What each source is called and what it means, in one sentence.
fn words(source: Source) -> (&'static str, &'static str) {
    match source {
        Source::Folder => (
            "A folder with changed files",
            "Its files are laid over your original files, and only what differs is kept.",
        ),
        Source::Copy => ("A modified copy", "A whole copy that you changed; files missing from it count as removed."),
        Source::Changes => (
            "What is changed in this folder now",
            "The files that differ from the installed version become the add-on.",
        ),
        Source::File => ("An add-on file", "Made by somebody with this app; it is taken as it is."),
    }
}

/// What happens to the folder when its own changes become an add-on.
const CHANGES_STAY: &str = "Your folder is not changed: your changes stay where they are and a copy of them is \
                            stored. To have the original files back afterwards, use Restore files on the Overview tab.";

const NOT_IN_USE: &str = "It is stored but not in use. Nothing is switched on, and your files have not changed.";

impl ImportAddonDialog {
    fn choosing(&self, cx: &mut Context<Self>) -> Div {
        if self.opened.is_some() {
            let empty = crate::app::store(cx).read(cx).library().ready().is_some_and(|items| items.is_empty());
            return dialog_body().child(say("import-what", self.about_file())).child(
                FormField::new("Folder it is for")
                    .help("The one that it was made for. Its files are compared with that folder.")
                    .error(empty.then_some("Your library is empty. Add the folder first, then open this file again."))
                    .child(
                        Select::new(&self.items)
                            .placeholder("Choose a folder")
                            .accessibility_label("Folder it is for")
                            .bg(tokens(cx).surface),
                    ),
            );
        }
        let sources = Source::ALL.map(|source| {
            let (label, help) = words(source);
            Radio::new(label).label(label).py(dp(6.0)).child(hint(help, cx))
        });
        let selected = Source::ALL.iter().position(|source| *source == self.source);
        let radios = RadioGroup::vertical("addon-source")
            .gap(dp(4.0))
            .selected_index(selected)
            .on_change(cx.listener(|dialog, at: &usize, _, cx| {
                dialog.source = Source::ALL[(*at).min(Source::ALL.len() - 1)];
                dialog.failure = None;
                cx.notify();
            }))
            .children(sources);
        let label = words(self.source).0;
        dialog_body()
            .child(dialog_part("source", "Where do its files come from?").child(radios))
            .children(self.path_field().map(|field| FormField::new(label).child(field.clone())))
            .when(self.source == Source::Changes, |body| body.child(say("changes-stay", CHANGES_STAY)))
    }

    fn about_file(&self) -> String {
        let file = self.opened.as_deref().and_then(|file| file.file_name());
        let file = file.map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        format!("{file} is an add-on. Adding it does not change your files.")
    }

    fn review_body(&self, files: &Entity<super::list::Files>, cx: &mut Context<Self>) -> Div {
        let list = files.read(cx);
        if list.len() == 0 {
            return dialog_body().child(
                Notice::info("addon-nothing", "Nothing is different")
                    .text("There are no files here that differ from your folder, so there is no add-on to make."),
            );
        }
        let (total, count, choosable) = (list.total(), list.len(), list.choosable());
        let intro = match (choosable, self.opened.is_some()) {
            (_, true) => self.about_file(),
            (false, false) => "An add-on file is taken as it is. These are the files in it.".into(),
            (true, false) => {
                "These files make up the add-on. Files that look private are left out unless you tick them.".into()
            }
        };
        dialog_body()
            .child(say("addon-intro", intro))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(dp(8.0))
                    .child(files.clone())
                    .child(say("addon-total", total.words(count)).test_support()),
            )
            .child(
                FormField::new("Name")
                    .help("How it is listed among your add-ons.")
                    .child(text_input(&self.name, "Name", cx)),
            )
    }

    fn adding_body(&self, run: &Entity<super::super::run::JobRun>, cx: &mut Context<Self>) -> Div {
        let body = dialog_body().child(run.clone());
        if self.stored(cx).is_none() {
            return body;
        }
        match &self.after {
            After::Added(profile) => body.child(say(
                "import-placed",
                format!(
                    "It is in {profile}, switched off. Switch it on there; you see what changes before it is applied."
                ),
            )),
            After::Choosing { profiles, chosen } => {
                let name = self.name.read(cx).value();
                let new = format!("A new profile called {}", name.trim());
                let radios = RadioGroup::vertical("addon-profile")
                    .gap(dp(0.0))
                    .selected_index(Some(*chosen))
                    .on_change(cx.listener(|dialog, at: &usize, _, cx| {
                        if let After::Choosing { chosen, .. } = &mut dialog.after {
                            *chosen = *at;
                            cx.notify();
                        }
                    }))
                    .children(
                        profiles
                            .iter()
                            .map(|(id, name)| {
                                Radio::new(("profile", id.0.as_u128() as u64)).label(name.clone()).py(dp(8.0))
                            })
                            .chain([Radio::new("profile-new").label(new).py(dp(8.0))]),
                    );
                body.child(say("import-off", NOT_IN_USE))
                    .child(dialog_part("which-profile", "Which profile gets it?").child(radios))
            }
            _ => body.child(say("import-off", NOT_IN_USE)),
        }
    }
}

impl DialogView for ImportAddonDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Add an add-on".into()
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let failure = self.failure.clone().map(|failure| ErrorNotice::new("import-error", failure));
        let back = |cx: &mut Context<Self>| {
            Button::new("import-back").label("Back").on_click(cx.listener(|dialog, _, window, cx| {
                dialog.back(window, cx);
            }))
        };
        let primary = |label: &'static str, focus: &FocusHandle| {
            Button::new("import-next").primary().label(label).track_focus(focus)
        };
        let (reason, buttons) = match &self.stage {
            Stage::Choosing => {
                let reason = self.from(cx).err();
                let go = primary("Review files", &self.primary)
                    .disabled(reason.is_some())
                    .on_click(cx.listener(|dialog, _, window, cx| dialog.review(window, cx)));
                (reason, vec![close_button("Cancel"), go])
            }
            Stage::Reading => (None, vec![close_button("Cancel")]),
            Stage::Failed(_) => {
                let back = self.can_go_back().then(|| back(cx));
                (None, back.into_iter().chain([close_button("Close")]).collect())
            }
            Stage::Review(files) => {
                let files = files.clone();
                let mut buttons: Vec<Button> = self.can_go_back().then(|| back(cx)).into_iter().collect();
                let list = files.read(cx);
                if list.len() == 0 {
                    buttons.push(close_button("Close"));
                    (None, buttons)
                } else {
                    let reason = self.missing(list, cx);
                    let busy = self.request.is_some();
                    buttons.push(close_button("Cancel"));
                    buttons.push(
                        primary("Add add-on", &self.primary)
                            .loading(busy)
                            .disabled(reason.is_some() || busy)
                            .on_click(cx.listener(|dialog, _, window, cx| dialog.add(window, cx))),
                    );
                    (reason, buttons)
                }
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
                                primary("Add it to a profile", &self.primary)
                                    .loading(matches!(self.after, After::Loading))
                                    .on_click(cx.listener(|dialog, _, window, cx| dialog.ask_profile(window, cx))),
                            );
                        }
                        After::Choosing { .. } | After::Saving => {
                            buttons.push(close_button("Done"));
                            buttons.push(
                                primary("Add to profile", &self.primary)
                                    .loading(matches!(self.after, After::Saving))
                                    .on_click(cx.listener(|dialog, _, window, cx| dialog.add_to_profile(window, cx))),
                            );
                        }
                        After::Added(_) => {
                            let item = self.item;
                            buttons.push(close_button("Done").track_focus(&self.primary));
                            buttons.push(Button::new("import-show").primary().label("Show profiles").on_click(
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    if let Some(id) = item {
                                        nav::go(Page::Item { id, tab: ItemTab::Profiles }, window, cx);
                                    }
                                },
                            ));
                        }
                    }
                }
                (None, buttons)
            }
        };
        answer_footer(failure, reason, buttons, cx)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.stage {
            Stage::Choosing => self.review(window, cx),
            Stage::Review(_) => self.add(window, cx),
            _ => {}
        }
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(match &self.stage {
            Stage::Choosing if self.opened.is_some() => self.items.focus_handle(cx),
            Stage::Choosing => self.folder.read(cx).focus_handle(cx),
            _ => self.primary.clone(),
        })
    }

    fn width(&self) -> f32 {
        600.0
    }
}

impl Render for ImportAddonDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.stage {
            Stage::Choosing => self.choosing(cx),
            Stage::Reading => dialog_body()
                .child(say("addon-reading", "Working out what would be in it. Your files are only read."))
                .child(SkeletonRows::new(3)),
            Stage::Failed(failure) => dialog_body().child(ErrorNotice::new("addon-error", failure.clone())),
            Stage::Review(files) => {
                let files = files.clone();
                self.review_body(&files, cx)
            }
            Stage::Adding(_, run) => {
                let run = run.clone();
                self.adding_body(&run, cx)
            }
        }
    }
}
