//! How earlier versions of new folders are kept, among the general settings.

use std::mem::discriminant;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;
use udm_api::{RetentionPolicy, Settings};

use super::choices::choices;
use super::model;
use super::rows::{checked, row};
use super::{change, current};
use crate::pages::retention::{RETENTION, retention_words};
use crate::store::StoreEvent;
use crate::theme::{TextRole as _, dp};
use crate::ui::menu::{MenuRow, menu};
use crate::ui::{dropdown, text_input};

pub struct KeptVersions {
    budget: Entity<InputState>,
    budget_problem: Option<&'static str>,
    _subscriptions: [Subscription; 2],
}

impl KeptVersions {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let budget = cx.new(|cx| InputState::new(window, cx).placeholder("20"));
        let store = crate::app::store(cx);
        let _subscriptions = [
            cx.subscribe_in(&store, window, |page, _, event: &StoreEvent, window, cx| {
                if matches!(event, StoreEvent::Settings) {
                    page.fill(window, cx);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&budget, window, |page, _, event: &InputEvent, _, cx| match event {
                InputEvent::Blur | InputEvent::PressEnter { .. } => page.save_budget(cx),
                InputEvent::Change if page.budget_problem.take().is_some() => cx.notify(),
                _ => {}
            }),
        ];
        let mut page = Self { budget, budget_problem: None, _subscriptions };
        page.fill(window, cx);
        page
    }

    /// Shows the saved space limit, unless the person is in the middle of typing.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(RetentionPolicy::Budget { max_bytes }) = current(cx).map(|settings| settings.default_retention)
            && !self.budget.focus_handle(cx).is_focused(window)
        {
            let text = model::budget_text(max_bytes);
            if self.budget.read(cx).value() != text {
                self.budget.update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
    }

    fn save_budget(&mut self, cx: &mut Context<Self>) {
        // The field may be left because another policy was chosen.
        let Some(saved @ RetentionPolicy::Budget { .. }) = current(cx).map(|s| s.default_retention) else { return };
        match model::parse_budget(&self.budget.read(cx).value()) {
            Ok(wanted) => {
                self.budget_problem = None;
                if wanted != saved {
                    change(cx, |settings| settings.default_retention = wanted);
                }
            }
            Err(problem) => self.budget_problem = Some(problem),
        }
        cx.notify();
    }

    fn rows(&self, settings: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let policy = settings.default_retention;
        let (name, meaning) = retention_words(policy);
        let named = format!("Keep previous versions: {name}");
        let trigger = dropdown("retention", name.clone(), named, cx);
        let policies = move |_: &mut App| {
            let row = |&(choice, words, _): &(RetentionPolicy, &'static str, &'static str)| {
                // The one in use, whatever its number.
                let same = discriminant(&choice) == discriminant(&policy);
                let words = if same { name.clone() } else { words.to_string() };
                let choose = move |_: &mut Window, cx: &mut App| {
                    if !same {
                        change(cx, |settings| settings.default_retention = choice);
                    }
                };
                MenuRow::new(words, choose).chosen(same).into()
            };
            RETENTION.iter().map(row).collect()
        };
        let choose = menu("policies", trigger, policies, window, cx);
        let mut content =
            vec![row("Kept versions for new folders", Some(meaning.into()), choose, cx).into_any_element()];
        content.extend(match policy {
            RetentionPolicy::KeepLast(count) => {
                let counts = [(2, "2"), (3, "3"), (5, "5"), (10, "10")];
                let pick = |count, _: &mut Window, cx: &mut App| {
                    change(cx, |settings| settings.default_retention = RetentionPolicy::KeepLast(count))
                };
                let counts = choices("Versions to keep", &counts, count, pick);
                Some(row("How many", None, counts, cx).into_any_element())
            }
            RetentionPolicy::Budget { .. } => {
                let field = div()
                    .flex()
                    .items_center()
                    .gap(dp(8.0))
                    .child(div().w(dp(96.0)).child(text_input(&self.budget, "Space limit in GB")))
                    .child(div().text_body().child("GB"));
                Some(checked(row("Space limit per folder", None, field, cx), self.budget_problem, cx))
            }
            _ => None,
        });
        content
    }
}

impl Render for KeptVersions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return Empty.into_any_element() };
        let rows = self.rows(&settings, window, cx);
        super::rows::group(None, rows, cx).into_any_element()
    }
}
