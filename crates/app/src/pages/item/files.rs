//! What is part of the folder's versions, what is left out, and what cannot be
//! tracked at all.

use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, FileScope, FolderSuggestion, format};

use super::{Detail, Part, waiting, words};
use crate::store::{Loaded, StoreEvent, perform};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::page::Foot;
use crate::ui::room::Room;
use crate::ui::{ButtonExt as _, Disclosure, IconButton, neutral_button, text_input};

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

    fn discard(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.error = None;
        cx.notify();
    }

    fn is_idle(&self, cx: &App) -> bool {
        self.detail.read(cx).ready().is_some_and(|d| words::is_idle(&d.item.status))
    }

    /// The patterns, the field for one more and those that are often wanted.
    fn exclusions(&self, room: &Room, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let patterns = self.patterns(cx);
        let muted = |text: &'static str| div().text_support().text_color(t.fg_muted).child(text);
        // Everything begins on the text line.
        let at_text = || div().pl(dp(room.text)).pr(dp(room.pad));
        let list = patterns.iter().enumerate().map(|(at, pattern)| {
            let between = (at > 0).then(|| div().h(px(1.0)).bg(t.border));
            let row = div()
                .flex()
                .items_center()
                .gap(dp(room.gap))
                .h(dp(room.row - 12.0))
                .child(div().flex_1().min_w_0().truncate().text_body().child(pattern.clone()))
                .child(
                    IconButton::new(("remove-pattern", at), Icons::X, format!("Include again: {pattern}"))
                        .tooltip("Include these files again")
                        .on_click(cx.listener(move |tab, _, _, cx| {
                            let mut patterns = tab.patterns(cx);
                            if at < patterns.len() {
                                patterns.remove(at);
                                tab.set_patterns(patterns, cx);
                            }
                        })),
                );
            at_text().children(between).child(row)
        });
        let suggestions: Vec<String> = self
            .suggestion
            .read(cx)
            .ready()
            .map(|s| s.suggested_exclusions.iter().filter(|p| !patterns.contains(p)).cloned().collect())
            .unwrap_or_default();

        let add = neutral_button("add-pattern", "Add")
            .accessibility_label("Add pattern")
            .on_click(cx.listener(|tab, _, window, cx| tab.add_typed(window, cx)));
        let field = div()
            .max_w(dp(520.0))
            .flex()
            .items_center()
            .gap(dp(8.0))
            .child(div().flex_1().min_w_0().child(text_input(&self.input, "Pattern to leave out")))
            .child(add);
        let help = match self.error {
            Some(error) => div().text_support().text_color(t.danger).child(error),
            None => muted("* is any name, ** any folders below."),
        };
        let suggested = (!suggestions.is_empty()).then(|| {
            let buttons = suggestions.into_iter().enumerate().map(|(at, pattern)| {
                Button::new(("suggestion", at))
                    .ghost()
                    .caption(pattern.clone())
                    .px(dp(12.0))
                    .accessibility_label(format!("Leave out {pattern}"))
                    .on_click(cx.listener(move |tab, _, _, cx| {
                        tab.add(&pattern, cx);
                    }))
            });
            at_text()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(dp(8.0))
                .child(muted("Often left out here:"))
                .children(buttons)
        });

        div()
            .flex()
            .flex_col()
            .gap(dp(12.0))
            .child(at_text().text_body().font_weight(FontWeight::SEMIBOLD).child("Leave out"))
            .children((!patterns.is_empty()).then(|| div().children(list)))
            .child(at_text().flex().flex_col().gap(dp(6.0)).child(field).child(help))
            .children(suggested)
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
                    scope.unsupported.iter().take(UNSUPPORTED).map(|(path, reason)| muted(format!("{path}: {reason}"))),
                )
                .when(more > 0, |part| part.child(muted(format!("and {more} more"))))
        });
        Some(details.children(examples).children(unsupported))
    }
}

impl FilesTab {
    fn content(&self, room: &Room, cx: &mut Context<Self>) -> AnyElement {
        let at_text = |part: AnyElement| div().pl(dp(room.text)).pr(dp(room.pad)).child(part);
        if let Some(waiting) =
            waiting("files-error", &self.detail, cx).or_else(|| waiting("scope-error", &self.scope, cx))
        {
            return at_text(waiting).into_any_element();
        }
        let Some(scope) = self.scope.read(cx).ready().cloned() else { return Empty.into_any_element() };
        let count = format::plural(scope.tracked_files, "file", "files");
        let count = format!("{count}, {}", format::bytes(scope.tracked_bytes));
        div()
            .flex()
            .flex_col()
            .gap(dp(room.gap))
            .child(at_text(div().text_support().text_color(tokens(cx).fg_muted).child(count).into_any_element()))
            .child(self.exclusions(room, cx))
            .children(self.details(&scope, cx).map(|details| at_text(details.into_any_element())))
            .into_any_element()
    }

    /// The foot of the folder while the patterns are not saved.
    fn foot(&self, room: &Room, cx: &mut Context<Self>) -> Option<Foot> {
        self.draft.as_ref()?;
        let discard = neutral_button("discard", "Discard").on_click(cx.listener(|tab, _, _, cx| tab.discard(cx)));
        let tab = cx.weak_entity();
        let save = move |window: &mut Window, cx: &mut App| {
            let _ = tab.update(cx, |tab, cx| tab.save(window, cx));
        };
        // What matters most, where both sentences have no room.
        let line = match room.narrow() {
            true => "No file is deleted.",
            false => "Saving reads the files again. None are deleted.",
        };
        Some(Foot::new("Not saved yet").line(line, cx).button(discard).main(
            "Save and read again",
            !self.is_idle(cx),
            save,
            cx,
        ))
    }

    /// The files as a part of the folder's page: what stands in the folder and
    /// what stands below it.
    #[allow(dead_code)] // For the folder page.
    pub(crate) fn part(&mut self, room: &Room, _: &mut Window, cx: &mut Context<Self>) -> Part {
        let body = div()
            .id("files")
            .size_full()
            .overflow_y_scroll()
            .py(dp(room.pad))
            .child(self.content(room, cx))
            .into_any_element();
        Part { body, foot: self.foot(room, cx) }
    }
}

impl Render for FilesTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = Room::of(window);
        // As long as the page is not built on the folder, what the foot will
        // hold stands below the patterns.
        let unsaved = self.draft.is_some().then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(dp(8.0))
                .pl(dp(room.text))
                .pr(dp(room.pad))
                .child(
                    div()
                        .flex_1()
                        .min_w(dp(240.0))
                        .text_support()
                        .text_color(tokens(cx).fg_muted)
                        .child("Saving reads the files again. None are deleted."),
                )
                .child(neutral_button("discard", "Discard").on_click(cx.listener(|tab, _, _, cx| tab.discard(cx))))
                .child(
                    neutral_button("save-patterns", "Save and read again")
                        .off(!self.is_idle(cx), &tokens(cx))
                        .on_click(cx.listener(|tab, _, window, cx| tab.save(window, cx))),
                )
        });
        div().flex().flex_col().gap(dp(room.gap)).child(self.content(&room, cx)).children(unsaved)
    }
}
