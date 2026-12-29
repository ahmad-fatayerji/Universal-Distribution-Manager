//! A list in a dialog to choose one thing from: one tab stop with arrow keys and
//! Enter, a search once there are many, and only the visible rows drawn. It has
//! no frame of its own, because the dialog is the surface it lies on.

use gpui_kit::assets::IconName;
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::{IndexPath, ThemeStyled as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::parts::muted;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::icon;

/// From this many on a list has a search field.
pub const SEARCH_FROM: usize = 8;
/// What the rows take at most. Not a multiple of a row, so that a cut one shows
/// that there are more.
const ROWS_HEIGHT: f32 = 254.0;
const ROW: f32 = 40.0;
const ROW_WITH_DETAIL: f32 = 54.0;
const SEARCH: f32 = 42.0;

pub struct Choice {
    pub name: SharedString,
    /// The muted line below the name.
    pub detail: Option<SharedString>,
    /// Why it cannot be chosen, in a word.
    pub off: Option<&'static str>,
    /// At the end of the row, for what is not one of the others.
    pub glyph: Option<IconName>,
}

impl Choice {
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self { name: name.into(), detail: None, off: None, glyph: None }
    }
}

/// Which one was chosen, by its place in the list that was given.
pub struct Chosen(pub usize);

struct Choices {
    all: Vec<Choice>,
    /// For the search.
    lowercase: Vec<String>,
    /// Places in `all` that match the search.
    shown: Vec<usize>,
    marked: Option<IndexPath>,
    row: f32,
    list: WeakEntity<ChoiceList>,
}

impl Choices {
    fn at(&self, at: IndexPath) -> Option<(usize, &Choice)> {
        let place = *self.shown.get(at.row)?;
        Some((place, self.all.get(place)?))
    }
}

impl ListDelegate for Choices {
    type Item = ListItem;

    fn perform_search(&mut self, query: &str, _: &mut Window, _: &mut Context<ListState<Self>>) -> Task<()> {
        let query = query.trim().to_lowercase();
        self.shown = (0..self.all.len()).filter(|&at| self.lowercase[at].contains(&query)).collect();
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.shown.len()
    }

    fn item_accessibility_label(&self, at: IndexPath, _: &App) -> Option<SharedString> {
        let (_, choice) = self.at(at)?;
        let parts = [Some(choice.name.as_ref()), choice.detail.as_deref(), choice.off];
        Some(parts.into_iter().flatten().collect::<Vec<_>>().join(", ").into())
    }

    fn is_item_disabled(&self, at: IndexPath, _: &App) -> bool {
        self.at(at).is_none_or(|(_, choice)| choice.off.is_some())
    }

    fn render_item(&mut self, at: IndexPath, _: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<ListItem> {
        let (_, choice) = self.at(at)?;
        let off = choice.off;
        let t = tokens(cx);
        let name = div()
            .text_item_name()
            .truncate()
            .when(off.is_some(), |name| name.text_color(t.fg_muted))
            .child(choice.name.clone());
        let detail = choice.detail.clone().map(|detail| muted(detail, cx).truncate().text_ellipsis_middle());
        let row = div()
            .flex()
            .items_center()
            .gap(dp(12.0))
            .child(div().flex_1().min_w_0().child(name).children(detail))
            .children(off.map(|off| muted(off, cx).flex_none().text_small()))
            .children(choice.glyph.map(|glyph| icon(glyph, 16.0, t.fg_muted).flex_none()));
        Some(
            ListItem::new(("choice", at.row))
                .disabled(off.is_some())
                .h(dp(self.row))
                .px(dp(8.0))
                .py_0()
                .rounded(px(6.0))
                .child(row),
        )
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<ListState<Self>>) -> impl IntoElement {
        div().p(dp(8.0)).child(muted("Nothing with that name", cx))
    }

    fn set_selected_index(&mut self, at: Option<IndexPath>, _: &mut Window, cx: &mut Context<ListState<Self>>) {
        self.marked = at;
        cx.notify();
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let chosen = self.marked.and_then(|at| self.at(at)).filter(|(_, choice)| choice.off.is_none());
        let Some((place, _)) = chosen else { return };
        let list = self.list.clone();
        // The dialog takes this list away as an answer.
        cx.defer_in(window, move |_, _, cx| {
            let _ = list.update(cx, |_, cx| cx.emit(Chosen(place)));
        });
    }
}

pub struct ChoiceList {
    /// What is chosen from, for assistive technology.
    name: &'static str,
    state: Entity<ListState<Choices>>,
    count: usize,
    row: f32,
}

impl EventEmitter<Chosen> for ChoiceList {}

impl ChoiceList {
    pub fn new(name: &'static str, all: Vec<Choice>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let count = all.len();
        let row = if all.iter().any(|choice| choice.detail.is_some()) { ROW_WITH_DETAIL } else { ROW };
        let words = |choice: &Choice| match &choice.detail {
            Some(detail) => format!("{} {detail}", choice.name).to_lowercase(),
            None => choice.name.to_lowercase(),
        };
        let lowercase = all.iter().map(words).collect();
        let list = cx.entity().downgrade();
        let choices = Choices { all, lowercase, shown: (0..count).collect(), marked: None, row, list };
        let state = cx.new(|cx| ListState::new(choices, window, cx).searchable(count >= SEARCH_FROM));
        // The library's list is reached by clicking only, unless told otherwise.
        let _ = state.focus_handle(cx).tab_stop(true);
        Self { name, state, count, row }
    }

    /// What should have the focus: the search, or the list itself.
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl Render for ChoiceList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search = if self.count >= SEARCH_FROM { SEARCH } else { 0.0 };
        let height = (self.row * self.count as f32).min(ROWS_HEIGHT) + search;
        let has_focus = search == 0.0 && self.state.focus_handle(cx).contains_focused(window, cx);
        div()
            .id("choices")
            .role(Role::Group)
            .aria_label(self.name)
            .h(dp(height))
            // The names of the rows stand where the text above them does.
            .mx(dp(-8.0))
            .rounded(dp(6.0))
            .when(has_focus && window.last_input_was_keyboard(), |list| list.focus_ring_style(window, cx))
            .child(List::new(&self.state).search_placeholder("Search"))
    }
}
