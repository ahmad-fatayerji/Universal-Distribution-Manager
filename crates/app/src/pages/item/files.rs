//! What is part of the folder's versions, what is left out, and what cannot be
//! tracked at all.

use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, FileScope, FolderSuggestion, format};

use super::{Detail, waiting, words};
use crate::store::{Loaded, StoreEvent, perform};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{FormField, Section, card, rows, text_input};

/// Enough to recognise what a pattern does, without a list nobody reads.
const EXAMPLES: usize = 8;
const UNSUPPORTED: usize = 50;

pub struct FilesTab {
    item: CollectionId,
    detail: Detail,
    scope: Entity<Loaded<Arc<FileScope>>>,
    suggestion: Entity<Loaded<FolderSuggestion>>,
    /// The patterns as edited; `None` while they are as saved.
    draft: Option<Vec<String>>,
    input: Entity<InputState>,
    error: Option<&'static str>,
    _subscriptions: [Subscription; 4],
}

impl FilesTab {
    pub fn new(item: CollectionId, detail: Detail, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let changed = move |event: &StoreEvent| matches!(event, StoreEvent::Item(changed) if *changed == item);
        let scope = Loaded::new(cx, move |backend| backend.file_scope(item).map(Arc::new), changed);
        let suggestion = Loaded::new(
            cx,
            move |backend| backend.item(item).and_then(|detail| backend.inspect_path(&detail.item.path)),
            |_| false,
        );
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("For example: saves/** or *.log"));
        let _subscriptions = [
            cx.observe(&detail, |_, _, cx| cx.notify()),
            cx.observe(&scope, |tab, scope, cx| {
                // Saved: the draft is what is saved now.
                let saved = scope.read(cx).ready().map(|scope| &scope.patterns);
                if saved.is_some() && saved == tab.draft.as_ref() {
                    tab.draft = None;
                }
                cx.notify();
            }),
            cx.observe(&suggestion, |_, _, cx| cx.notify()),
            cx.subscribe_in(&input, window, |tab, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    tab.error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => tab.add_typed(window, cx),
                _ => {}
            }),
        ];
        Self { item, detail, scope, suggestion, draft: None, input, error: None, _subscriptions }
    }

    fn patterns(&self, cx: &App) -> Vec<String> {
        self.draft
            .clone()
            .or_else(|| self.scope.read(cx).ready().map(|scope| scope.patterns.clone()))
            .unwrap_or_default()
    }

    fn set_patterns(&mut self, patterns: Vec<String>, cx: &mut Context<Self>) {
        let saved = self.scope.read(cx).ready().is_some_and(|scope| scope.patterns == patterns);
        self.draft = (!saved).then_some(patterns);
        cx.notify();
    }

    fn add(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let mut patterns = self.patterns(cx);
        match words::check_pattern(text, &patterns) {
            Ok(pattern) => {
                patterns.push(pattern);
                self.error = None;
                self.set_patterns(patterns, cx);
                true
            }
            Err(problem) => {
                self.error = Some(problem);
                cx.notify();
                false
            }
        }
    }

    fn add_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        if self.add(&text, cx) {
            self.input.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(patterns) = self.draft.clone() else { return };
        let id = self.item;
        perform(window, cx, Some("Reading the files again"), move |b| b.set_exclusions(id, patterns));
    }

    fn tracked(&self, scope: &FileScope, cx: &App) -> Section {
        let t = tokens(cx);
        Section::new("Files in this folder").child(
            card(cx)
                .p(dp(16.0))
                .child(div().text_section_title().child(format!(
                    "{} · {}",
                    format::plural(scope.tracked_files, "file", "files"),
                    format::bytes(scope.tracked_bytes)
                )))
                .child(
                    div()
                        .text_support()
                        .text_color(t.secondary)
                        .child("These files are recorded in versions and are what others can receive."),
                ),
        )
    }

    fn exclusions(&self, scope: &FileScope, idle: bool, cx: &mut Context<Self>) -> Section {
        let t = tokens(cx);
        let patterns = self.patterns(cx);
        let edited = self.draft.is_some();
        let list: Vec<AnyElement> = patterns
            .iter()
            .enumerate()
            .map(|(at, pattern)| {
                div()
                    .flex()
                    .items_center()
                    .gap(dp(12.0))
                    .child(Icon::new(Icons::EyeOff).flex_none().size(dp(16.0)).text_color(t.secondary))
                    .child(div().flex_1().min_w_0().truncate().text_body().child(pattern.clone()))
                    .child(
                        Button::new(("remove-pattern", at))
                            .ghost()
                            .flex_none()
                            .icon(Icons::X)
                            .accessibility_label(format!("Include again: {pattern}"))
                            .tooltip("Include these files again")
                            .on_click(cx.listener(move |tab, _, _, cx| {
                                let mut patterns = tab.patterns(cx);
                                if at < patterns.len() {
                                    patterns.remove(at);
                                    tab.set_patterns(patterns, cx);
                                }
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        let suggestions: Vec<String> = self
            .suggestion
            .read(cx)
            .ready()
            .map(|s| s.suggested_exclusions.iter().filter(|p| !patterns.contains(p)).cloned().collect())
            .unwrap_or_default();

        let add_field = card(cx)
            .p(dp(16.0))
            .gap(dp(12.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(dp(8.0))
                    .child(
                        div().flex_1().min_w_0().child(
                            FormField::new("Leave out more files")
                                .help("* stands for any name, ** for any folders below.")
                                .error(self.error)
                                .child(text_input(&self.input, "Pattern to leave out", cx)),
                        ),
                    )
                    .child(
                        div().pt(dp(25.0)).child(
                            Button::new("add-pattern")
                                .label("Add")
                                .accessibility_label("Add pattern")
                                .on_click(cx.listener(|tab, _, window, cx| tab.add_typed(window, cx))),
                        ),
                    ),
            )
            .when(!suggestions.is_empty(), |field| {
                field.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(dp(8.0))
                        .child(div().text_support().text_color(t.secondary).child("Often left out here:"))
                        .children(suggestions.into_iter().enumerate().map(|(at, pattern)| {
                            Button::new(("suggestion", at))
                                .icon(Icons::Plus)
                                .label(pattern.clone())
                                .accessibility_label(format!("Leave out {pattern}"))
                                .on_click(cx.listener(move |tab, _, _, cx| {
                                    tab.add(&pattern, cx);
                                }))
                        })),
                )
            });

        let apply = edited.then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(dp(8.0))
                .child(
                    div()
                        .w_full()
                        .text_support()
                        .text_color(t.warning)
                        .child("Not saved yet. Saving reads the files again; none are deleted."),
                )
                .child(Button::new("discard").label("Discard").on_click(cx.listener(|tab, _, _, cx| {
                    tab.draft = None;
                    tab.error = None;
                    cx.notify();
                })))
                .child(
                    Button::new("save-patterns")
                        .primary()
                        .label("Save and read again")
                        .disabled(!idle)
                        .on_click(cx.listener(|tab, _, window, cx| tab.save(window, cx))),
                )
        });

        let examples = (scope.excluded_files > 0 && !edited).then(|| {
            let shown = scope.excluded_examples.iter().take(EXAMPLES);
            let more = scope.excluded_files.saturating_sub(shown.len() as u64);
            card(cx)
                .p(dp(16.0))
                .gap(dp(4.0))
                .child(div().text_body().font_weight(FontWeight::MEDIUM).child(format!(
                    "{} left out now, for example:",
                    format::plural(scope.excluded_files, "file is", "files are")
                )))
                .children(shown.map(|path| {
                    div().text_support().text_color(t.secondary).truncate().child(path.as_str().to_string())
                }))
                .when(more > 0, |card| {
                    card.child(
                        div().text_support().text_color(t.secondary).child(format!("and {} more", format::count(more))),
                    )
                })
        });

        Section::new("Left out")
            .description("Files matching these patterns are not recorded, not shared and never changed by an update.")
            .when(!list.is_empty(), |section| section.child(rows(list, cx)))
            .when(patterns.is_empty(), |section| {
                section.child(div().text_body().text_color(t.secondary).child("Nothing is left out."))
            })
            .child(add_field)
            .children(apply)
            .children(examples)
    }

    fn unsupported(&self, scope: &FileScope, cx: &App) -> Option<Section> {
        if scope.unsupported.is_empty() {
            return None;
        }
        let t = tokens(cx);
        let list = scope.unsupported.iter().take(UNSUPPORTED).map(|(path, reason)| {
            div()
                .flex()
                .items_center()
                .gap(dp(12.0))
                .child(Icon::new(Icons::FileX).flex_none().size(dp(16.0)).text_color(t.warning))
                .child(
                    div()
                        .min_w_0()
                        .child(div().text_body().truncate().child(path.clone()))
                        .child(div().text_support().text_color(t.secondary).child(reason.clone())),
                )
        });
        let more = scope.unsupported.len().saturating_sub(UNSUPPORTED);
        Some(
            Section::new("Cannot be recorded")
                .description("These stay where they are but are not part of any version.")
                .child(rows(list, cx))
                .when(more > 0, |section| {
                    section.child(div().text_support().text_color(t.secondary).child(format!("and {more} more")))
                }),
        )
    }
}

impl Render for FilesTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(waiting) =
            waiting("files-error", &self.detail, cx).or_else(|| waiting("scope-error", &self.scope, cx))
        {
            return waiting;
        }
        let Some(scope) = self.scope.read(cx).ready().cloned() else { return Empty.into_any_element() };
        let idle = self.detail.read(cx).ready().is_some_and(|d| words::is_idle(&d.item.status));
        div()
            .flex()
            .flex_col()
            .gap(dp(32.0))
            .child(self.tracked(&scope, cx))
            .child(self.exclusions(&scope, idle, cx))
            .children(self.unsupported(&scope, cx))
            .into_any_element()
    }
}
