//! What is part of the folder's versions, what is left out, and what cannot be
//! tracked at all.

use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, FileScope, FolderSuggestion, format};

use super::{Detail, waiting, words};
use crate::store::{Loaded, StoreEvent, perform};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, Disclosure, FormField, IconButton, surface, text_input};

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
    /// Which files are meant, shown on request.
    open: bool,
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
        Self { item, detail, scope, suggestion, draft: None, input, error: None, open: false, _subscriptions }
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

    fn exclusions(&self, idle: bool, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let patterns = self.patterns(cx);
        let edited = self.draft.is_some();
        let muted = |text: String| div().text_support().text_color(t.fg_muted).child(text);
        let list = patterns.iter().enumerate().map(|(at, pattern)| {
            div()
                .flex()
                .items_center()
                .gap(dp(12.0))
                .h(dp(44.0))
                .pl(dp(12.0))
                .pr(dp(8.0))
                .child(div().flex_1().min_w_0().truncate().text_body().child(pattern.clone()))
                .child(
                    IconButton::new(("remove-pattern", at), Icons::X, format!("Include again: {pattern}"))
                        .small()
                        .tooltip("Include these files again")
                        .on_click(cx.listener(move |tab, _, _, cx| {
                            let mut patterns = tab.patterns(cx);
                            if at < patterns.len() {
                                patterns.remove(at);
                                tab.set_patterns(patterns, cx);
                            }
                        })),
                )
        });
        let suggestions: Vec<String> = self
            .suggestion
            .read(cx)
            .ready()
            .map(|s| s.suggested_exclusions.iter().filter(|p| !patterns.contains(p)).cloned().collect())
            .unwrap_or_default();

        let field = div().flex().items_end().gap(dp(8.0)).child(
            div().flex_1().min_w_0().child(
                FormField::new("Leave out").help("* is any name, ** any folders below.").error(self.error).child(
                    div()
                        .flex()
                        .gap(dp(8.0))
                        .child(div().flex_1().min_w_0().child(text_input(&self.input, "Pattern to leave out", cx)))
                        .child(
                            Button::new("add-pattern")
                                .label("Add")
                                .accessibility_label("Add pattern")
                                .sized()
                                .on_click(cx.listener(|tab, _, window, cx| tab.add_typed(window, cx))),
                        ),
                ),
            ),
        );
        let suggested = (!suggestions.is_empty()).then(|| {
            div().flex().flex_wrap().items_center().gap(dp(8.0)).child(muted("Often left out here:".into())).children(
                suggestions.into_iter().enumerate().map(|(at, pattern)| {
                    Button::new(("suggestion", at))
                        .label(pattern.clone())
                        .accessibility_label(format!("Leave out {pattern}"))
                        .slim()
                        .on_click(cx.listener(move |tab, _, _, cx| {
                            tab.add(&pattern, cx);
                        }))
                }),
            )
        });

        let apply = edited.then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(dp(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(dp(240.0))
                        .child(muted("Saving reads the files again. None are deleted.".into())),
                )
                .child(Button::new("discard").label("Discard").sized().on_click(cx.listener(|tab, _, _, cx| {
                    tab.draft = None;
                    tab.error = None;
                    cx.notify();
                })))
                .child(
                    Button::new("save-patterns")
                        .label("Save and read again")
                        .sized()
                        .off(!idle, &tokens(cx))
                        .on_click(cx.listener(|tab, _, window, cx| tab.save(window, cx))),
                )
        });

        div()
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .when(!patterns.is_empty(), |part| part.child(surface(cx).children(list)))
            .child(field)
            .children(suggested)
            .children(apply)
    }

    /// Which files are left out now and which cannot be recorded, behind one line.
    fn details(&self, scope: &FileScope, cx: &mut Context<Self>) -> Option<Div> {
        let excluded = if self.draft.is_some() { 0 } else { scope.excluded_files };
        if excluded == 0 && scope.unsupported.is_empty() {
            return None;
        }
        let t = tokens(cx);
        let open = self.open;
        let toggle = Disclosure::new("file-details", "Details", open).accessible_name("Details: files").on_toggle(
            cx.listener(|tab, _, _, cx| {
                tab.open = !tab.open;
                cx.notify();
            }),
        );
        let details = div().flex().flex_col().items_start().gap(dp(12.0)).child(toggle);
        if !open {
            return Some(details);
        }
        let muted = |text: String| div().text_support().text_color(t.fg_muted).child(text);
        let examples = (excluded > 0).then(|| {
            let shown = scope.excluded_examples.iter().take(EXAMPLES);
            let more = excluded.saturating_sub(shown.len() as u64);
            div()
                .flex()
                .flex_col()
                .gap(dp(4.0))
                .child(
                    div()
                        .text_body()
                        .child(format!("{} left out now", format::plural(excluded, "file is", "files are"))),
                )
                .children(shown.map(|path| muted(path.as_str().to_string()).truncate()))
                .when(more > 0, |part| part.child(muted(format!("and {} more", format::count(more)))))
        });
        let unsupported = (!scope.unsupported.is_empty()).then(|| {
            let more = scope.unsupported.len().saturating_sub(UNSUPPORTED);
            div()
                .flex()
                .flex_col()
                .gap(dp(4.0))
                .child(div().text_body().child("Cannot be part of a version"))
                .children(
                    scope
                        .unsupported
                        .iter()
                        .take(UNSUPPORTED)
                        .map(|(path, reason)| muted(format!("{path} · {reason}"))),
                )
                .when(more > 0, |part| part.child(muted(format!("and {more} more"))))
        });
        Some(details.children(examples).children(unsupported))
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
        // The size is at the top of the page already.
        let count = format::plural(scope.tracked_files, "file", "files");
        div()
            .flex()
            .flex_col()
            .gap(dp(16.0))
            .child(div().text_support().text_color(tokens(cx).fg_muted).child(count))
            .child(self.exclusions(idle, cx))
            .children(self.details(&scope, cx))
            .into_any_element()
    }
}
