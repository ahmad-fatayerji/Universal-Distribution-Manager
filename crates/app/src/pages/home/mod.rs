//! Home: "What do you want to do?" Three cards, then the folders.

mod model;

use std::sync::Arc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, InterruptedUpdate, JobState, LibraryItem, format};

use crate::flows::recovery::{first_to_mention, way_in};
use crate::nav::{self, Dialog, PatchSides};
use crate::pages::actions::is_single_file;
use crate::store::{Loadable, StoreEvent};
use crate::theme::{CONTENT_WIDTH, STATUS_BAR, TITLE_BAR, TextRole as _, dp, page_padding, tokens, window_size};
use crate::ui::{
    ActionCard, ButtonExt as _, ErrorNotice, IconButton, Notice, OpenSelected, Row, SelectNext, SelectPrevious,
    SkeletonRows, assume_heights, section_label, text_input, watermark,
};

pub struct HomePage {
    search: Entity<InputState>,
    searching: bool,
    items: Arc<Vec<LibraryItem>>,
    interrupted: Arc<Vec<InterruptedUpdate>>,
    /// Positions in `items`, in the order shown.
    shown: Vec<usize>,
    /// The folder the keyboard is on.
    selected: Option<CollectionId>,
    lines: ListState,
    rem: Pixels,
    /// Of the page, which the side panel makes narrower. Known once it is drawn.
    width: Option<Pixels>,
    /// The focus of the chosen row: one tab stop for the whole list.
    list_focus: FocusHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// What stands above the folders.
const ABOVE: usize = 1;

impl HomePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search folders").clean_on_escape());
        let store = crate::app::store(cx);
        let list_focus = cx.focus_handle().tab_stop(true);
        let _subscriptions = vec![
            cx.subscribe_in(&search, window, |home, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    home.selected = None;
                    home.rebuild(cx);
                }
                InputEvent::PressEnter { .. } => home.open_selected(window, cx),
                _ => {}
            }),
            cx.subscribe(&store, |home, store, event: &StoreEvent, cx| match event {
                StoreEvent::Library => home.rebuild(cx),
                // Only the percentage of a busy folder changes.
                StoreEvent::Job(id) => {
                    let ours = store.read(cx).job(*id).and_then(|job| job.collection);
                    if ours.is_some() {
                        cx.notify();
                    }
                }
                _ => {}
            }),
        ];
        let mut home = Self {
            search,
            searching: false,
            items: Arc::default(),
            interrupted: Arc::default(),
            shown: Vec::new(),
            selected: None,
            lines: ListState::new(ABOVE, ListAlignment::Top, px(400.)),
            rem: window.rem_size(),
            width: None,
            list_focus,
            focus: cx.focus_handle(),
            _subscriptions,
        };
        home.rebuild(cx);
        home
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    /// Ctrl+F, or the magnifier.
    pub fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = true;
        self.lines.remeasure();
        self.lines.scroll_to_reveal_item(0);
        self.search.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = false;
        self.search.update(cx, |search, cx| search.set_value("", window, cx));
        self.selected = None;
        self.rebuild(cx);
        self.focus(window, cx);
    }

    pub(crate) fn rebuild(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let store = store.read(cx);
        self.items = store.library().ready().cloned().unwrap_or_default();
        self.interrupted = store.interrupted();
        let query = self.search.read(cx).value();
        self.shown = model::order(&self.items, store.recent(), &query);
        if !self.selected.is_some_and(|id| self.position(id).is_some()) {
            self.selected = None;
        }
        let count = ABOVE + self.shown.len();
        if self.lines.item_count() != count {
            self.lines.splice(0..self.lines.item_count(), count);
        } else {
            self.lines.remeasure();
        }
        assume_heights(&self.lines);
        cx.notify();
    }

    fn position(&self, id: CollectionId) -> Option<usize> {
        self.shown.iter().position(|&at| self.items[at].id == id)
    }

    /// Where the keyboard is: the chosen folder, or the first one.
    fn cursor(&self) -> usize {
        self.selected.and_then(|id| self.position(id)).unwrap_or(0)
    }

    fn select(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.shown.len().checked_sub(1) else { return };
        let at = if self.list_focus.is_focused(window) {
            self.cursor().saturating_add_signed(step).min(last)
        } else {
            // The first press only shows where the list is.
            self.cursor()
        };
        self.selected = Some(self.items[self.shown[at]].id);
        self.lines.scroll_to_reveal_item(ABOVE + at);
        self.list_focus.focus(window, cx);
        cx.notify();
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(&at) = self.shown.get(self.cursor()) {
            nav::open_folder(self.items[at].id, window, cx);
        }
    }

    /// Names of the folders listed, in order.
    #[cfg(test)]
    pub fn listed_names(&self) -> Vec<&str> {
        self.shown.iter().map(|&at| self.items[at].name.as_str()).collect()
    }

    #[cfg(test)]
    pub fn selected_name(&self) -> Option<&str> {
        let at = self.position(self.selected?)?;
        Some(self.items[self.shown[at]].name.as_str())
    }

    fn column(&self, padding: f32, content: impl IntoElement) -> Div {
        div().w_full().px(dp(padding)).child(div().w_full().max_w(dp(CONTENT_WIDTH)).mx_auto().child(content))
    }

    /// The title, the cards, the notice and the head of the list.
    fn above(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let (window_width, height) = window_size(window);
        let width = self.width.map_or(window_width, |width| width / dp(1.).to_pixels(window.rem_size()));
        let padding = page_padding(window);
        let store = crate::app::store(cx);
        let store = store.read(cx);
        let failure = store.library().failure().cloned();
        let loading = matches!(store.library(), Loadable::Loading);
        let stacked = width < 640.;
        // In the middle like Veil's start page while there is room for it. All
        // folders count, not only those a search leaves, so that nothing moves
        // under somebody who types.
        let list = if self.items.is_empty() { 0. } else { 82. + self.items.len() as f32 * 44. };
        let cards = if stacked { 302. } else { 248. };
        let notice = if self.interrupted.is_empty() { 0. } else { 78. };
        let room = height - TITLE_BAR - STATUS_BAR;
        let top = if loading { padding } else { ((room - cards - list - notice) / 2.).max(padding) };
        let cards = [
            ActionCard::new(
                "create-patch",
                IconName::FilePlusCorner,
                "Create a patch",
                "From two versions on this PC",
                "Ctrl+N",
                |_, window, cx| nav::new_patch(PatchSides::default(), window, cx),
            ),
            ActionCard::new(
                "apply-patch",
                IconName::PackageOpen,
                "Apply a patch",
                "Update a folder with a file",
                "Ctrl+O",
                |_, window, cx| nav::apply_patch(None, window, cx),
            ),
            ActionCard::new(
                "add-folder",
                IconName::FolderPlus,
                "Add a folder",
                "Keep its versions and go back",
                "Ctrl+D",
                |_, window, cx| nav::open_dialog(Dialog::AddFolder { path: None }, window, cx),
            ),
        ];
        let notice = first_to_mention(&self.interrupted).map(|update| {
            let id = update.id;
            Notice::warning("interrupted", format!("Updating {} was interrupted", update.item_name)).action(
                Button::new("recover")
                    .label(way_in(update))
                    .slim()
                    .on_click(move |_, window, cx| nav::open_dialog(Dialog::Recovery(id), window, cx)),
            )
        });
        let head = (!self.items.is_empty()).then(|| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(dp(12.))
                .h(dp(32.))
                .mt(dp(32.))
                .mb(dp(8.))
                .child(section_label("Folders"))
                .map(|head| match self.searching {
                    true => head.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(4.))
                            .child(div().w(dp(240.)).child(text_input(&self.search, "Search folders", cx)))
                            .child(
                                IconButton::new("close-search", IconName::X, "Close search")
                                    .small()
                                    .on_click(cx.listener(|home, _, window, cx| home.close_search(window, cx))),
                            ),
                    ),
                    false => head.child(
                        IconButton::new("search", IconName::Search, "Search folders")
                            .tooltip("Search folders (Ctrl+F)")
                            .on_click(cx.listener(|home, _, window, cx| home.search(window, cx))),
                    ),
                })
        });
        let nothing = (self.shown.is_empty() && !self.items.is_empty())
            .then(|| div().py(dp(16.)).text_support().text_color(t.fg_muted).child("No folder matches"));

        let content = div()
            .flex()
            .flex_col()
            .pt(dp(top))
            .child(
                div()
                    .id("home-title")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label("UDM")
                    .text_home_title()
                    .child("UDM"),
            )
            .child(div().mt(dp(4.)).mb(dp(24.)).text_color(t.fg_muted).child("Small patches for big folders."))
            .child(
                div()
                    .flex()
                    .map(|row| if stacked { row.flex_col().gap(dp(8.)) } else { row.gap(dp(16.)) })
                    .children(cards.into_iter().enumerate().map(|(place, card)| card.rise(place).flat(stacked))),
            )
            .children(notice.map(|notice| div().mt(dp(24.)).child(notice)))
            .children(failure.map(|failure| {
                div().mt(dp(24.)).child(ErrorNotice::new("library-error", failure).on_retry(|_, cx| {
                    crate::app::store(cx).update(cx, |store, cx| store.reload(cx));
                }))
            }))
            // Where the rows will be, below the head of the list.
            .children(loading.then(|| div().mt(dp(72.)).child(SkeletonRows::new(3))))
            .children(head)
            .children(nothing);
        self.column(padding, content)
    }

    /// A folder's row, as its part of the one surface under all of them.
    fn folder(&mut self, place: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(&at) = self.shown.get(place) else { return div() };
        let item = &self.items[at];
        let t = tokens(cx);
        let id = item.id;
        let percent = item.active_job.and_then(|job| match &crate::app::store(cx).read(cx).job(job)?.state {
            JobState::Running(live) | JobState::Paused(live) => live.overall.map(|done| (done * 100.0) as u8),
            _ => None,
        });
        let (value, attention) = model::value(item, percent);
        let cursor = place == self.cursor();
        let selected = cursor && self.list_focus.is_focused(window) && window.last_input_was_keyboard();
        let glyph = if is_single_file(item) { IconName::File } else { IconName::Folder };
        let row = Row::new(("folder", at), item.name.clone())
            .glyph(glyph)
            .value(value)
            .attention(attention)
            .tooltip(format!("{} · {}", item.path.display(), format::bytes(item.size)))
            .selected(selected)
            .on_open(move |window, cx| nav::open_folder(id, window, cx));
        let (first, last) = (place == 0, place + 1 == self.shown.len());
        let part = div()
            .px(dp(4.))
            .bg(t.surface)
            .border_color(t.border)
            .border_l_1()
            .border_r_1()
            .when(first, |part| part.pt(dp(4.)).border_t_1().rounded_t(px(8.)))
            .when(last, |part| part.pb(dp(4.)).border_b_1().rounded_b(px(8.)))
            .child(
                div()
                    .id(("folder-focus", at))
                    .rounded(px(6.))
                    .when(cursor, |div| div.track_focus(&self.list_focus))
                    .child(row),
            );
        let padding = page_padding(window);
        self.column(padding, part).when(last, |line| line.pb(dp(padding)))
    }
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.rem_size() != self.rem {
            self.rem = window.rem_size();
            self.lines.remeasure();
        }
        // The head depends on the window and the store, so it is measured again.
        self.lines.remeasure_items(0..ABOVE);
        let lines = list(
            self.lines.clone(),
            cx.processor(|home, at: usize, window, cx| match at {
                0 => home.above(window, cx).into_any_element(),
                _ => home.folder(at - ABOVE, window, cx).into_any_element(),
            }),
        )
        .size_full();
        let (home, known) = (cx.weak_entity(), self.width);
        div()
            .on_children_prepainted(move |children, _, cx| {
                let now = children.first().map(|page| page.size.width);
                if now != known {
                    let home = home.clone();
                    // Nothing can be redrawn while it is being drawn.
                    cx.defer(move |cx| {
                        let _ = home.update(cx, |home, cx| {
                            home.width = now;
                            assume_heights(&home.lines);
                            cx.notify();
                        });
                    });
                }
            })
            .id("home")
            // On the whole page, so that an arrow key goes from the search to the list.
            .key_context("List")
            .track_focus(&self.focus)
            .on_action(cx.listener(|home, _: &SelectPrevious, window, cx| home.select(-1, window, cx)))
            .on_action(cx.listener(|home, _: &SelectNext, window, cx| home.select(1, window, cx)))
            .on_action(cx.listener(|home, _: &OpenSelected, window, cx| {
                if home.list_focus.is_focused(window) {
                    home.open_selected(window, cx);
                } else {
                    // Enter on a card or button belongs to it.
                    cx.propagate();
                }
            }))
            .relative()
            .size_full()
            .child(watermark())
            .child(lines)
            .child(Scrollbar::vertical(&self.lines))
            .test_support()
    }
}
