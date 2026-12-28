//! The games that launchers have installed, to pick one from: one tab stop with
//! arrow keys and Enter, a search once there are many, and only the visible rows
//! drawn.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::{IndexPath, ThemeStyled as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::DiscoveredGame;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{StatusBadge, Tone};

/// From this many on the list has a search field.
const SEARCH_FROM: usize = 7;
/// Rows that are seen at once; half a row more shows that there are others.
const ROWS_SHOWN: f32 = 4.5;
const ROW: f32 = 54.0;
const SEARCH: f32 = 42.0;

/// A game was chosen.
pub struct GameChosen(pub std::path::PathBuf);

struct Row {
    game: DiscoveredGame,
    place: SharedString,
    /// For the search.
    lowercase: String,
}

struct Games {
    rows: Vec<Row>,
    /// Indexes into `rows` that match the search.
    shown: Vec<usize>,
    marked: Option<IndexPath>,
    list: WeakEntity<GameList>,
}

impl Games {
    fn row(&self, at: IndexPath) -> Option<&Row> {
        self.rows.get(*self.shown.get(at.row)?)
    }

    fn search(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        self.shown = (0..self.rows.len()).filter(|&at| self.rows[at].lowercase.contains(&query)).collect();
    }
}

impl ListDelegate for Games {
    type Item = ListItem;

    fn perform_search(&mut self, query: &str, _: &mut Window, _: &mut Context<ListState<Self>>) -> Task<()> {
        self.search(query);
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.shown.len()
    }

    fn item_accessibility_label(&self, at: IndexPath, _: &App) -> Option<SharedString> {
        let row = self.row(at)?;
        Some(match row.game.already_added {
            true => format!("{}, already added", row.game.name).into(),
            false => format!("Choose: {}, {}", row.game.name, row.game.launcher).into(),
        })
    }

    fn is_item_disabled(&self, at: IndexPath, _: &App) -> bool {
        self.row(at).is_none_or(|row| row.game.already_added)
    }

    fn render_item(&mut self, at: IndexPath, _: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<Self::Item> {
        let t = tokens(cx);
        let row = self.row(at)?;
        let added = row.game.already_added;
        let content = div()
            .flex()
            .items_center()
            .gap(dp(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_item_name()
                            .truncate()
                            .when(added, |name| name.text_color(t.secondary))
                            .child(row.game.name.clone()),
                    )
                    .child(
                        div()
                            .text_support()
                            .text_color(t.secondary)
                            .truncate()
                            .text_ellipsis_middle()
                            .child(row.place.clone()),
                    ),
            )
            .child(match added {
                true => StatusBadge::new("Already added", Icons::CircleCheck, Tone::Neutral).into_any_element(),
                false => div()
                    .flex_none()
                    .text_body()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.link)
                    .child("Choose")
                    .into_any_element(),
            });
        Some(
            ListItem::new(("game", at.row))
                .disabled(added)
                .h(dp(ROW))
                .px(dp(12.0))
                .py_0()
                .when(at.row > 0, |item| item.border_t_1().border_color(t.border))
                .child(content),
        )
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<ListState<Self>>) -> impl IntoElement {
        div()
            .p(dp(16.0))
            .text_body()
            .text_color(tokens(cx).secondary)
            .child("No game with this name was found. You can browse for its folder instead.")
    }

    fn set_selected_index(&mut self, at: Option<IndexPath>, _: &mut Window, cx: &mut Context<ListState<Self>>) {
        self.marked = at;
        cx.notify();
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(row) = self.marked.and_then(|at| self.row(at)).filter(|row| !row.game.already_added) else { return };
        let path = row.game.path.clone();
        let list = self.list.clone();
        // The dialog takes this list away as an answer.
        cx.defer_in(window, move |_, _, cx| {
            let _ = list.update(cx, |_, cx| cx.emit(GameChosen(path)));
        });
    }
}

pub struct GameList {
    state: Entity<ListState<Games>>,
    count: usize,
}

impl EventEmitter<GameChosen> for GameList {}

/// Those that can be added come first, each group by name.
fn in_order(mut games: Vec<DiscoveredGame>) -> Vec<DiscoveredGame> {
    games.sort_by_cached_key(|game| (game.already_added, game.name.to_lowercase()));
    games
}

impl GameList {
    pub fn new(games: Vec<DiscoveredGame>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rows: Vec<_> = in_order(games)
            .into_iter()
            .map(|game| Row {
                place: format!("{} · {}", game.launcher, game.path.display()).into(),
                lowercase: format!("{} {}", game.name, game.launcher).to_lowercase(),
                game,
            })
            .collect();
        let count = rows.len();
        let list = cx.entity().downgrade();
        let games = Games { shown: (0..count).collect(), rows, marked: None, list };
        let state = cx.new(|cx| ListState::new(games, window, cx).searchable(count >= SEARCH_FROM));
        // The library's list is reached by clicking only, unless told otherwise.
        let _ = state.focus_handle(cx).tab_stop(true);
        Self { state, count }
    }
}

impl Render for GameList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let searchable = self.count >= SEARCH_FROM;
        let rows = ROW * (self.count as f32).min(ROWS_SHOWN) + if searchable { SEARCH } else { 0.0 };
        let has_focus = self.state.focus_handle(cx).contains_focused(window, cx) && window.last_input_was_keyboard();
        div()
            .id("game-list")
            .role(Role::Group)
            .aria_label("Games found on this PC")
            .h(dp(rows + 2.0))
            .rounded(dp(10.0))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .when(has_focus, |list| list.focus_ring_style(window, cx))
            .child(List::new(&self.state).search_placeholder("Search games"))
    }
}

#[cfg(test)]
mod tests {
    use udm_api::DiscoveredGame;

    use super::in_order;

    #[test]
    fn games_that_can_be_added_come_first() {
        let game = |name: &str, already_added| DiscoveredGame {
            name: name.into(),
            path: name.into(),
            launcher: "Steam".into(),
            launcher_version: None,
            already_added,
        };
        let sorted = in_order(vec![game("Alpha", true), game("tide", false), game("Ember", false)]);
        let names: Vec<_> = sorted.iter().map(|game| game.name.as_str()).collect();
        assert_eq!(names, ["Ember", "tide", "Alpha"]);
    }
}
