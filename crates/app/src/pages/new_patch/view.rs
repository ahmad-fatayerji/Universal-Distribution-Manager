//! The *New patch* page as it looks.

use std::path::PathBuf;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Textarea;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{JobOutcome, JobState, PatchSummary, format};

use super::picker::has_versions;
use super::{NewPatchPage, PRESETS, Source, Stage, Which};
use crate::flows::parts::{button_row, headline, muted, outcome, say};
use crate::pages::sides::{Layout, SideCard, page_title, sides};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ButtonExt as _, Disclosure, DropZone, ErrorNotice, FormField, IconButton, Segmented, icon, text_input,
};

fn identical() -> impl IntoElement {
    say("patch-identical", "These are identical. There is nothing to patch.").test_support()
}

impl NewPatchPage {
    fn side_of(&self, which: Which, layout: Layout, cx: &mut Context<Self>) -> AnyElement {
        let (side, id) = match which {
            Which::From => (&self.from, "patch-from"),
            Which::To => (&self.to, "patch-to"),
        };
        let page = cx.entity();
        let dropped = page.clone();
        let on_drop = move |paths: Vec<PathBuf>, window: &mut Window, cx: &mut App| {
            dropped.update(cx, |page, cx| {
                page.take(Some(which), &paths, window, cx);
            });
        };
        if let Some(side) = side {
            let (name, line) = self.words(&side.source, cx);
            let glyph = match side.source {
                Source::List(_) => IconName::FileText,
                _ => IconName::Folder,
            };
            let card = SideCard::new(id, glyph, name, line, layout).problem(side.problem.clone());
            return match self.stage {
                Stage::Form => card
                    .on_drop(on_drop)
                    .on_remove(move |window, cx| page.update(cx, |page, cx| page.remove(which, window, cx)))
                    .into_any_element(),
                _ => card.into_any_element(),
            };
        }
        let (choose, name, focus) = match which {
            Which::From => ("patch-choose-from", "Choose the old folder", &self.choose_from),
            Which::To => ("patch-choose-to", "Choose the new folder", &self.choose_to),
        };
        // From can also be a file, so there is always something to pick there.
        let has_versions = self.library.read(cx).ready().is_some_and(|all| has_versions(all));
        DropZone::new(id, "Drop a folder here", on_drop)
            .height(layout.height())
            .action(
                Button::new(choose)
                    .label("Choose folder")
                    .accessibility_label(name)
                    .sized()
                    .track_focus(focus)
                    .on_click(cx.listener(move |page, _, window, cx| page.browse(which, false, window, cx))),
            )
            .when(has_versions || which == Which::From, |zone| {
                zone.action(self.version_button(which, has_versions, cx))
            })
            .into_any_element()
    }

    fn between(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.entity();
        if matches!(self.stage, Stage::Form) && self.can_swap() && (self.from.is_some() || self.to.is_some()) {
            return IconButton::new("patch-swap", IconName::ArrowLeftRight, "Swap From and To")
                .tooltip("Swap From and To")
                .on_click(move |_, _, cx| page.update(cx, |page, cx| page.swap(cx)))
                .into_any_element();
        }
        icon(IconName::ArrowRight, 16.0, tokens(cx).fg_muted).into_any_element()
    }

    /// Where the patch goes, the one button, and what hardly anybody changes.
    fn form(&mut self, cx: &mut Context<Self>) -> Div {
        let output = match &self.saved_as {
            Some(saved) => saved.file.display().to_string(),
            None => self.output_folder(cx).display().to_string(),
        };
        let output: SharedString = format!("Save to {output}").into();
        let destination = div()
            .flex()
            .flex_1()
            .min_w(dp(200.0))
            .items_center()
            .gap(dp(8.0))
            .child(
                div()
                    .id("patch-output")
                    .role(Role::Label)
                    .aria_label(output.clone())
                    .min_w_0()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_support()
                    .text_color(tokens(cx).fg_muted)
                    .child(output)
                    .test_support(),
            )
            .child(
                Button::new("patch-change-output")
                    .ghost()
                    .slim()
                    .label("Change")
                    .accessibility_label("Change where to save")
                    .on_click(cx.listener(|page, _, window, cx| page.change_output(window, cx))),
            );
        let starting = matches!(self.stage, Stage::Starting);
        let create = Button::new("patch-create")
            .primary()
            .label("Create patch")
            .sized()
            .track_focus(&self.primary)
            .loading(starting)
            .off(!self.ready() || starting, &tokens(cx))
            .on_click(cx.listener(|page, _, window, cx| page.create(window, cx)));
        let options =
            Disclosure::new("patch-options", "Options", self.options).on_toggle(cx.listener(|page, _, _, cx| {
                page.options = !page.options;
                cx.notify();
            }));
        div()
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .child(div().flex().flex_wrap().items_center().gap(dp(12.0)).child(destination).child(create))
            .children(self.saved_as.as_ref().filter(|saved| saved.numbered).map(|_| {
                say("patch-numbered", "That name is taken, and a patch never replaces a file. This one gets a number.")
                    .test_support()
            }))
            .children(self.failure.clone().map(|failure| {
                let page = cx.entity();
                ErrorNotice::new("patch-create-error", failure)
                    .on_retry(move |window, cx| page.update(cx, |page, cx| page.create(window, cx)))
            }))
            .child(div().flex().child(options))
            .children(self.options.then(|| self.option_fields(cx)))
    }

    fn option_fields(&self, cx: &mut Context<Self>) -> Div {
        let page = cx.entity();
        let preset =
            Segmented::new("patch-preset", PRESETS.map(|(_, name)| name), self.preset(cx), move |at, _, cx| {
                page.update(cx, |page, cx| {
                    page.preset = Some(at);
                    cx.notify();
                })
            });
        div()
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .child(FormField::new("Speed or size").child(div().flex().child(preset.name("Speed or size"))))
            .child(FormField::new("Name").child(text_input(&self.name, "Name", cx)))
            .child(FormField::new("Notes").child(Textarea::new(&self.notes).aria_label("Notes").bg(tokens(cx).surface)))
    }

    /// One big line: what the patch weighs, against the whole folder.
    fn result(&self, summary: &PatchSummary, cx: &mut Context<Self>) -> Div {
        let line = format!("{} instead of {}", format::bytes(summary.patch_bytes), format::bytes(summary.full_size));
        let path = summary.path.clone();
        let again = Button::new("patch-again")
            .label("New patch")
            .sized()
            .on_click(cx.listener(|page, _, window, cx| page.start_over(window, cx)));
        let show = Button::new("patch-show")
            .primary()
            .label("Show in Explorer")
            .sized()
            .track_focus(&self.primary)
            .on_click(move |_, _, cx| cx.reveal_path(&path));
        let said = div()
            .flex()
            .flex_col()
            .gap(dp(4.0))
            .child(headline("patch-result", line.into()))
            .child(muted(summary.path.display().to_string(), cx));
        outcome(said, [again, show])
    }

    fn lower(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Stage::Working(run) = &self.stage else {
            // One question at a time: first the two versions, then the rest.
            return match (&self.from, &self.to) {
                (Some(_), Some(_)) if self.identical() => identical().into_any_element(),
                (Some(_), Some(_)) => self.form(cx).into_any_element(),
                _ => Empty.into_any_element(),
            };
        };
        let run = run.clone();
        match run.read(cx).job().map(|job| job.state.clone()) {
            Some(JobState::Completed(JobOutcome::PatchCreated(summary))) => {
                self.result(&summary, cx).into_any_element()
            }
            Some(JobState::Completed(_)) => outcome(identical(), [self.back_button(cx)]).into_any_element(),
            Some(JobState::Cancelled) => outcome(run, [self.back_button(cx)]).into_any_element(),
            Some(JobState::Failed(_)) => {
                let buttons = button_row([self.back_button(cx)]);
                div().flex().flex_col().gap(dp(16.0)).child(run).child(buttons).into_any_element()
            }
            _ => run.into_any_element(),
        }
    }

    fn back_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("patch-back")
            .label("Back")
            .sized()
            .track_focus(&self.primary)
            .on_click(cx.listener(|page, _, window, cx| page.back(window, cx)))
    }
}

impl Render for NewPatchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = Layout::of(self.width, self.from.is_some() && self.to.is_some(), window);
        let help = (self.from.is_none() || self.to.is_none()).then_some("From is the old version, To is the new one.");
        let from = self.side_of(Which::From, layout, cx);
        let between = self.between(cx);
        let to = self.side_of(Which::To, layout, cx);
        let lower = self.lower(cx);
        let page = cx.entity();
        let content = div()
            .flex()
            .flex_col()
            .gap(dp(layout.gap()))
            .child(page_title("New patch", help, self.began_empty, cx))
            .child(
                div()
                    // Measured, as the side panel takes from the window.
                    .on_children_prepainted({
                        let page = page.clone();
                        move |bounds, _, cx| {
                            let Some(width) = bounds.first().map(|bounds| bounds.size.width) else { return };
                            let page = page.clone();
                            if page.read(cx).width != Some(width) {
                                cx.defer(move |cx| {
                                    page.update(cx, |page, cx| {
                                        page.width = Some(width);
                                        cx.notify();
                                    })
                                });
                            }
                        }
                    })
                    .child(sides(("From", from), between, ("To", to), layout, cx)),
            )
            .child(lower);
        div()
            .id("new-patch-page")
            .size_full()
            .track_focus(&self.resting)
            .on_drop(cx.listener(|page, paths: &ExternalPaths, window, cx| {
                if page.take(None, paths.paths(), window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(crate::ui::page_body("new-patch", &self.scroll, content))
    }
}
