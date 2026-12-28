//! The library: every registered folder with its version, state and the one
//! thing to do next, plus folders that friends offer.

mod model;
mod rows;

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, InterruptedUpdate, LibraryItem, SharedItem, format};

pub use model::Sort;
use rows::{Density, Row, RowKey};

use crate::nav::{self, Dialog, ItemTab, Page};
use crate::store::{Loadable, StoreEvent};
use crate::theme::{CONTENT_WIDTH, SIDEBAR_WIDTH, TextRole as _, dp, page_padding, tokens, window_size};
use crate::ui::{EmptyState, ErrorNotice, PageHeader, SkeletonRows, main_button, menu_item, text_input};

actions!(library, [SelectPrevious, SelectNext, OpenSelected]);

const CONTEXT: &str = "Library";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("enter", OpenSelected, Some(CONTEXT)),
    ]);
}

pub struct LibraryPage {
    search: Entity<InputState>,
    sort: Sort,
    /// The store's lists, and the rows made of them. Filtered and sorted only
    /// when one of them or the search changes, never while drawing.
    items: Arc<Vec<LibraryItem>>,
    shared: Arc<Vec<SharedItem>>,
    interrupted: Arc<Vec<InterruptedUpdate>>,
    rows: Rc<Vec<Row>>,
    sizes: Rc<Vec<Size<Pixels>>>,
    /// The layout that `sizes` were made for.
    density: Density,
    rem: Pixels,
    padding: f32,
    /// The row that the keyboard acts on, and what it is about, so that it stays
    /// on the same folder when the list changes.
    selected: usize,
    selected_key: Option<RowKey>,
    show_selection: bool,
    scroll: VirtualListScrollHandle,
    /// The page as a whole; arrow keys move on from here to the list.
    focus: FocusHandle,
    list_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl LibraryPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search the library").clean_on_escape());
        let store = crate::app::store(cx);
        let list_focus = cx.focus_handle().tab_stop(true);
        let _subscriptions = vec![
            cx.subscribe_in(&search, window, |page, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    page.selected_key = None;
                    page.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    page.rebuild(cx);
                }
                InputEvent::PressEnter { .. } if page.is_searching(cx) => page.open_selected(window, cx),
                _ => {}
            }),
            // Rows show no live progress, so job ticks do not touch this page.
            cx.subscribe(&store, |page, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Library) {
                    page.rebuild(cx);
                }
            }),
            cx.on_focus(&list_focus, window, |page, window, cx| {
                page.show_selection = window.last_input_was_keyboard();
                cx.notify();
            }),
            cx.on_blur(&list_focus, window, |page, _, cx| {
                page.show_selection = false;
                cx.notify();
            }),
        ];
        let mut page = Self {
            search,
            sort: Sort::default(),
            items: Arc::default(),
            shared: Arc::default(),
            interrupted: Arc::default(),
            rows: Rc::default(),
            sizes: Rc::default(),
            density: Density::Columns,
            rem: px(16.0),
            padding: 24.0,
            selected: 0,
            selected_key: None,
            show_selection: false,
            scroll: VirtualListScrollHandle::new(),
            focus: cx.focus_handle(),
            list_focus,
            _subscriptions,
        };
        page.rebuild(cx);
        page
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.focus_handle(cx).focus(window, cx);
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.set_value("", window, cx));
        self.rebuild(cx);
    }

    pub fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.sort = sort;
        self.rebuild(cx);
    }

    /// Names of the folders currently listed, in order.
    #[cfg(test)]
    pub fn listed_names(&self) -> Vec<&str> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::Item(at) => self.items.get(*at).map(|item| item.name.as_str()),
                _ => None,
            })
            .collect()
    }

    #[cfg(test)]
    pub fn selected_name(&self) -> Option<&str> {
        let Some(RowKey::Item(id)) = self.selected_key else { return None };
        self.items.iter().find(|item| item.id == id).map(|item| item.name.as_str())
    }

    fn is_searching(&self, cx: &App) -> bool {
        !self.search.read(cx).value().trim().is_empty()
    }

    fn key(&self, row: usize) -> Option<RowKey> {
        match *self.rows.get(row)? {
            Row::Interrupted(at) => self.interrupted.get(at).map(|update| RowKey::Interrupted(update.id)),
            Row::Item(at) => self.items.get(at).map(|item| RowKey::Item(item.id)),
            Row::Shared(at) => self.shared.get(at).map(|shared| RowKey::Shared(shared.collection)),
            Row::SharedHeading | Row::NoMatch | Row::End => None,
        }
    }

    pub(crate) fn rebuild(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let store = store.read(cx);
        self.items = store.library().ready().cloned().unwrap_or_default();
        self.shared = store.shared_items();
        self.interrupted = store.interrupted();
        let searching = self.is_searching(cx);
        let query = self.search.read(cx).value().trim().to_lowercase();

        let mut rows: Vec<Row> = Vec::new();
        if !searching {
            rows.extend((0..self.interrupted.len()).map(Row::Interrupted));
        }
        rows.extend(model::visible_items(&self.items, &query, self.sort).into_iter().map(Row::Item));
        let shared: Vec<usize> =
            (0..self.shared.len()).filter(|&at| self.shared[at].name.to_lowercase().contains(&query)).collect();
        if !shared.is_empty() {
            rows.push(Row::SharedHeading);
            rows.extend(shared.into_iter().map(Row::Shared));
        }
        if rows.is_empty() && searching {
            rows.push(Row::NoMatch);
        }
        rows.push(Row::End);
        self.rows = Rc::new(rows);
        self.keep_selection();
        self.measure();
        cx.notify();
    }

    /// Finds the selected folder again; when it is gone, its neighbour is next.
    fn keep_selection(&mut self) {
        let same = self.selected_key.and_then(|key| (0..self.rows.len()).find(|row| self.key(*row) == Some(key)));
        let nearest = || {
            let from = if self.selected_key.is_some() { self.selected } else { 0 };
            let selectable = |row: &usize| self.rows.get(*row).is_some_and(|row| row.is_selectable());
            (from..self.rows.len()).find(selectable).or_else(|| (0..self.rows.len()).rev().find(selectable))
        };
        self.selected = same.or_else(nearest).unwrap_or(0);
        // Until somebody chooses, the first row is selected, whichever it is.
        if self.selected_key.is_some() {
            self.selected_key = self.key(self.selected);
        }
    }

    fn measure(&mut self) {
        let scale = self.rem / px(16.0);
        self.sizes = Rc::new(self.rows.iter().map(|row| size(px(0.0), px(row.height(self.density) * scale))).collect());
    }

    fn select(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.rows.get(self.selected).is_some_and(|row| row.is_selectable()) {
            return;
        }
        // The first key press only shows where the selection is.
        if self.show_selection {
            let mut at = self.selected;
            while let Some(next) = at.checked_add_signed(step).filter(|next| *next < self.rows.len()) {
                at = next;
                if self.rows[at].is_selectable() {
                    self.selected = at;
                    break;
                }
            }
        }
        self.selected_key = self.key(self.selected);
        self.show_selection = true;
        // Also when a row's button had the focus.
        self.list_focus.focus(window, cx);
        self.scroll.scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.rows.get(self.selected) {
            Some(Row::Item(at)) => {
                if let Some(item) = self.items.get(*at) {
                    self.open_item(item.id, window, cx);
                }
            }
            Some(Row::Interrupted(at)) => {
                if let Some(update) = self.interrupted.get(*at) {
                    nav::open_dialog(Dialog::Recovery(update.id), window, cx);
                }
            }
            Some(Row::Shared(at)) => {
                if let Some(shared) = self.shared.get(*at) {
                    self.receive(shared.collection, window, cx);
                }
            }
            _ => {}
        }
    }

    fn open_item(&mut self, id: CollectionId, window: &mut Window, cx: &mut Context<Self>) {
        nav::go(Page::Item { id, tab: ItemTab::Overview }, window, cx);
    }

    fn receive(&mut self, collection: CollectionId, window: &mut Window, cx: &mut Context<Self>) {
        nav::open_dialog(Dialog::LinkItem { collection }, window, cx);
    }

    /// `browsing` while there is a list to search; the empty state offers *Add
    /// folder* itself.
    fn header(&self, browsing: bool, empty: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let total = self.items.iter().fold(0u64, |sum, item| sum.saturating_add(item.size));
        let status = match self.items.len() {
            0 => String::new(),
            count => format!("{} · {}", format::plural(count as u64, "item", "items"), format::bytes(total)),
        };
        let patches =
            Button::new("patches").label("Patches").h(dp(36.0)).dropdown_caret(true).dropdown_menu(|menu, _, _| {
                menu.item(menu_item("Open patch…").action(Box::new(nav::OpenPatch))).item(
                    menu_item("Create patch…").on_click(|_, window, cx| {
                        nav::open_dialog(Dialog::PatchCreate { item: None, file_list: None }, window, cx)
                    }),
                )
            });
        let header = PageHeader::new("Library")
            // Where every line counts, the list is worth more than its summary.
            .when(self.density != Density::Stacked && !empty, |header| header.status(status))
            .action(patches)
            .when(!empty, |header| header.action(add_folder_button()));
        div().w_full().px(dp(self.padding)).pt(dp(self.padding)).pb(dp(16.0)).child(
            div()
                .mx_auto()
                .max_w(dp(CONTENT_WIDTH))
                .flex()
                .flex_col()
                .gap(dp(16.0))
                .child(header)
                .when(browsing, |column| column.child(self.tools(cx))),
        )
    }

    fn tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let current = self.sort;
        let page = cx.weak_entity();
        div()
            .flex()
            .gap(dp(8.0))
            .child(
                div().flex_1().min_w_0().child(
                    text_input(&self.search, "Search the library", cx)
                        .prefix(Icon::new(Icons::Search).size(dp(16.0)).text_color(tokens(cx).secondary))
                        .cleanable(true),
                ),
            )
            .child(Button::new("sort").label(format!("Sort: {}", current.label())).dropdown_caret(true).dropdown_menu(
                move |mut menu, _, _| {
                    for sort in Sort::ALL {
                        let page = page.clone();
                        menu = menu.item(menu_item(sort.label()).checked(sort == current).on_click(move |_, _, cx| {
                            let _ = page.update(cx, |page, cx| page.set_sort(sort, cx));
                        }));
                    }
                    menu
                },
            ))
    }

    /// Introduces the app: one sentence, one way to start, and a place to drop.
    fn welcome(&self, cx: &App) -> impl IntoElement + use<> {
        let t = tokens(cx);
        div().id("library-empty").size_full().overflow_y_scroll().px(dp(self.padding)).pb(dp(self.padding)).child(
            div()
                .mx_auto()
                .max_w(dp(CONTENT_WIDTH))
                .min_h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .rounded(dp(10.0))
                .bg(t.surface)
                .border_1()
                .border_dashed()
                .border_color(t.control_border)
                .child(
                    EmptyState::new(
                        Icons::FolderPlus,
                        "Add your first folder",
                        "Add a folder, share it with a friend, and when it changes, only the difference is sent. \
                         Your files stay where they are.",
                    )
                    .action(add_folder_button())
                    .action(
                        Button::new("accept").label("I have an invitation…").h(dp(36.0)).on_click(|_, window, cx| {
                            nav::open_dialog(Dialog::AcceptInvitation { text: None }, window, cx)
                        }),
                    ),
                )
                .child(
                    div()
                        .pb(dp(32.0))
                        .text_support()
                        .text_color(t.secondary)
                        .child("Or drag a folder here from Explorer."),
                ),
        )
    }
}

fn add_folder_button() -> Button {
    main_button("add-folder", "Add folder")
        .icon(Icons::Plus)
        .on_click(|_, window, cx| nav::open_dialog(Dialog::AddFolder { path: None }, window, cx))
}

/// The "Open patch…" file picker.
pub fn pick_patch(window: &mut Window, cx: &mut App) {
    let dialog = rfd::AsyncFileDialog::new().set_parent(window).add_filter("Patch", &["udmpatch"]);
    window
        .spawn(cx, async move |cx| {
            if let Some(file) = dialog.pick_file().await {
                let path = file.path().to_path_buf();
                let _ = cx.update(|window, cx| nav::open_dialog(Dialog::PatchOpen { file: Some(path) }, window, cx));
            }
        })
        .detach();
}

impl Render for LibraryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let density = Density::for_width(window_size(window).0 - SIDEBAR_WIDTH);
        self.padding = page_padding(window);
        if density != self.density || window.rem_size() != self.rem {
            self.density = density;
            self.rem = window.rem_size();
            self.measure();
        }

        let store = crate::app::store(cx);
        let state = match store.read(cx).library() {
            Loadable::Loading => Loadable::Loading,
            Loadable::Failed(failure) => Loadable::Failed(failure.clone()),
            Loadable::Ready(_) => Loadable::Ready(()),
        };
        let page = |body: AnyElement| {
            div().px(dp(self.padding)).child(div().mx_auto().max_w(dp(CONTENT_WIDTH)).child(body)).into_any_element()
        };
        let ready = matches!(state, Loadable::Ready(()));
        let empty = ready && self.items.is_empty() && self.shared.is_empty() && self.interrupted.is_empty();
        let browsing = !empty && !matches!(state, Loadable::Failed(_));
        let body = match state {
            Loadable::Loading => page(SkeletonRows::new(4).into_any_element()),
            Loadable::Failed(failure) => page(
                ErrorNotice::new("library-error", failure)
                    .on_retry(move |_, cx| store.update(cx, |store, cx| store.reload(cx)))
                    .into_any_element(),
            ),
            Loadable::Ready(()) if empty => self.welcome(cx).into_any_element(),
            Loadable::Ready(()) => div()
                .id("library-list")
                .relative()
                .size_full()
                .track_focus(&self.list_focus)
                .role(Role::List)
                .aria_label("Your library. Arrow keys choose, Enter opens.")
                .child(
                    v_virtual_list(cx.entity(), "library-rows", self.sizes.clone(), |page, range, _, cx| {
                        range.map(|row| page.render_row(row, cx)).collect()
                    })
                    .track_scroll(&self.scroll),
                )
                .child(Scrollbar::vertical(&self.scroll))
                .into_any_element(),
        };
        div()
            // On the whole page, so that an arrow key goes from the search to the list.
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|page, _: &SelectPrevious, window, cx| page.select(-1, window, cx)))
            .on_action(cx.listener(|page, _: &SelectNext, window, cx| page.select(1, window, cx)))
            .on_action(cx.listener(|page, _: &OpenSelected, window, cx| {
                let returned = page.show_selection && page.focus.is_focused(window);
                if returned || page.list_focus.is_focused(window) {
                    page.open_selected(window, cx);
                } else {
                    // Enter on a button belongs to the button.
                    cx.propagate();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .child(self.header(browsing, empty, cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}
