//! Home: "Which folder?" A row for each, with its versions as a chain and at
//! most one button.

mod model;
mod rows;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, InterruptedUpdate, JobKind, JobState, LibraryItem, VersionInfo, format};

use crate::motion;
use crate::nav::{self, Dialog, PatchSides, SettingsSection};
use crate::store::{Loadable, Loaded, StoreEvent};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::travel::{self, Homecoming, Rows};
use crate::ui::room::{LIMIT, Room};
use crate::ui::{
    self, ErrorNotice, IconButton, OpenSelected, SelectNext, SelectPrevious, far_step, ghost_logo, main_button,
    neutral_button, quiet_button, text_input,
};

/// From this many folders on a magnifier is there; `Ctrl+F` works always.
const SEARCHABLE: usize = 9;
/// Placeholders only appear if reading takes longer than this.
const PATIENCE: Duration = Duration::from_millis(200);
/// How long Home says how much was freed.
const FREED_STAYS: Duration = Duration::from_secs(60);

/// The versions of a folder, and what redraws the page when they arrive.
type Versions = (Entity<Loaded<Vec<VersionInfo>>>, Subscription);

/// A line of the list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Line {
    /// A position in `items`.
    Folder(usize),
    /// An interrupted update of a folder that is not in UDM, in `interrupted`.
    Interrupted(usize),
}

pub struct HomePage {
    search: Entity<InputState>,
    searching: bool,
    items: Arc<Vec<LibraryItem>>,
    interrupted: Arc<Vec<InterruptedUpdate>>,
    shown: Vec<Line>,
    /// The folder the keyboard is on.
    selected: Option<CollectionId>,
    scroll: UniformListScrollHandle,
    /// The versions of the folders that have been drawn, for their chains.
    versions: HashMap<CollectionId, Versions>,
    /// Reading has taken long enough to show placeholders.
    slow: bool,
    /// Where the rows are, for the folder that grows out of one or goes back.
    rows: Rows,
    homecoming: Option<Homecoming>,
    freed: Option<String>,
    forget_freed: Option<Task<()>>,
    /// The focus of the chosen row: one tab stop for the whole list.
    list_focus: FocusHandle,
    focus: FocusHandle,
    _waiting: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl HomePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search folders").clean_on_escape());
        let store = crate::app::store(cx);
        let _subscriptions = vec![
            cx.subscribe_in(&search, window, |home, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    home.selected = None;
                    home.rebuild(cx);
                }
                InputEvent::PressEnter { .. } => home.open_selected(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&store, window, |home, _, event: &StoreEvent, window, cx| match event {
                StoreEvent::Library | StoreEvent::Jobs => home.rebuild(cx),
                StoreEvent::Job(_) | StoreEvent::Settings | StoreEvent::Sharing => cx.notify(),
                StoreEvent::JobFinished(job) => {
                    if let (JobKind::CleanUp, JobState::Completed(udm_api::JobOutcome::CleanedUp { freed_bytes })) =
                        (job.kind, &job.state)
                    {
                        home.say_freed(format!("Freed {}", format::bytes(*freed_bytes)), window, cx);
                    }
                }
                _ => {}
            }),
        ];
        let _waiting = cx.spawn(async move |home, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = home.update(cx, |home, cx| {
                home.slow = true;
                cx.notify();
            });
        });
        let mut home = Self {
            search,
            searching: false,
            items: Arc::default(),
            interrupted: Arc::default(),
            shown: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            versions: HashMap::new(),
            slow: false,
            rows: Rows::default(),
            homecoming: None,
            freed: None,
            forget_freed: None,
            list_focus: cx.focus_handle().tab_stop(true),
            focus: cx.focus_handle(),
            _waiting,
            _subscriptions,
        };
        home.rebuild(cx);
        home
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    /// One comes to Home, perhaps from the page of a folder.
    pub fn arrive(&mut self, from: Option<CollectionId>, cx: &mut Context<Self>) {
        self.homecoming = from.and_then(|id| Homecoming::new(id, self.rows.clone(), cx));
        travel::forget(cx);
        cx.notify();
    }

    /// Goes to the page of a folder, which grows out of its row.
    fn open(&self, id: CollectionId, window: &mut Window, cx: &mut App) {
        let place = self.rows.borrow().get(&id).copied();
        if let Some(place) = place {
            travel::leave_row(place, window, cx);
        }
        nav::open_folder(id, window, cx);
    }

    /// Ctrl+F, or the magnifier.
    pub fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = true;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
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

    fn say_freed(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.freed = Some(text);
        self.forget_freed = Some(cx.spawn_in(window, async move |home, cx| {
            cx.background_executor().timer(FREED_STAYS).await;
            let _ = home.update(cx, |home, cx| {
                home.freed = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn rebuild(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let store = store.read(cx);
        self.items = store.library().ready().cloned().unwrap_or_default();
        self.interrupted = store.interrupted();
        let query = self.search.read(cx).value();
        let orphan = |update: &InterruptedUpdate| {
            update.item.is_none_or(|id| !self.items.iter().any(|item| item.id == id))
                && update.item_name.to_lowercase().contains(query.trim().to_lowercase().as_str())
        };
        let orphans = self.interrupted.iter().enumerate().filter(|(_, update)| orphan(update));
        let folders = model::order(&self.items, store.recent(), &query).into_iter().map(Line::Folder);
        self.shown = orphans.map(|(at, _)| Line::Interrupted(at)).chain(folders).collect();
        if !self.selected.is_some_and(|id| self.position(id).is_some()) {
            self.selected = None;
        }
        cx.notify();
    }

    fn id_of(&self, line: Line) -> Option<CollectionId> {
        match line {
            Line::Folder(at) => Some(self.items[at].id),
            Line::Interrupted(_) => None,
        }
    }

    fn position(&self, id: CollectionId) -> Option<usize> {
        self.shown.iter().position(|&line| self.id_of(line) == Some(id))
    }

    /// Where the keyboard is: the chosen folder, or the first one.
    fn cursor(&self) -> usize {
        self.selected.and_then(|id| self.position(id)).unwrap_or(0)
    }

    fn select(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.shown.len().checked_sub(1) else { return };
        // The first press of an arrow only shows where the list is.
        let at = match self.list_focus.is_focused(window) || step.unsigned_abs() > 1 {
            true => self.cursor().saturating_add_signed(step).min(last),
            false => self.cursor(),
        };
        self.selected = self.id_of(self.shown[at]);
        self.scroll.scroll_to_item(at, ScrollStrategy::Center);
        self.list_focus.focus(window, cx);
        cx.notify();
    }

    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.shown.get(self.cursor()) {
            Some(&Line::Folder(at)) => self.open(self.items[at].id, window, cx),
            Some(&Line::Interrupted(at)) => {
                nav::open_dialog(Dialog::Recovery(self.interrupted[at].id), window, cx);
            }
            None => {}
        }
    }

    /// Names of the folders listed, in order.
    #[cfg(test)]
    pub fn listed_names(&self) -> Vec<&str> {
        let name = |&line: &Line| match line {
            Line::Folder(at) => self.items[at].name.as_str(),
            Line::Interrupted(at) => self.interrupted[at].item_name.as_str(),
        };
        self.shown.iter().map(name).collect()
    }

    #[cfg(test)]
    pub fn selected_name(&self) -> Option<&str> {
        self.listed_names().get(self.position(self.selected?)?).copied()
    }

    /// The title, how much there is, and the two things one comes for.
    fn header(&mut self, room: &Room, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let total: u64 = self.items.iter().map(|item| item.size).sum();
        let count = format!("{} on this PC, {}", self.items.len(), format::bytes(total));
        let searching = self.searching;
        let search = match searching {
            true => div()
                .flex()
                .items_center()
                .gap(dp(4.0))
                .child(div().w(dp(280.0)).child(text_input(&self.search, "Search folders")))
                .child(
                    IconButton::new("close-search", IconName::X, "Close search")
                        .on_click(cx.listener(|home, _, window, cx| home.close_search(window, cx))),
                )
                .into_any_element(),
            false if self.items.len() >= SEARCHABLE => IconButton::new("search", IconName::Search, "Search folders")
                .tooltip("Search folders (Ctrl+F)")
                .on_click(cx.listener(|home, _, window, cx| home.search(window, cx)))
                .into_any_element(),
            false => Empty.into_any_element(),
        };
        let buttons = (!self.items.is_empty()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(dp(12.0))
                .child(search)
                .child(
                    neutral_button("apply-patch", "Apply a patch")
                        .on_click(|_, window, cx| nav::apply_patch(None, window, cx)),
                )
                .child(
                    main_button("create-patch", "Create patch")
                        .on_click(|_, window, cx| nav::new_patch(PatchSides::default(), window, cx)),
                )
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(dp(room.gap))
            .h(dp(room.tab_row()))
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .id("home-title")
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label("Folders")
                            .text_page_title()
                            .child("Folders")
                            .test_support(),
                    )
                    .when(!self.items.is_empty(), |head| {
                        head.child(div().text_support().text_color(t.fg_muted).child(count))
                    }),
            )
            .children(buttons)
    }

    /// *Add folder* at the left; *Friends*, work without a folder and *Settings*.
    fn lower_edge(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let store = crate::app::store(cx);
        let store = store.read(cx);
        let sharing = store.settings().ready().is_some_and(|settings| settings.sharing_enabled);
        let news = store.friends_news();
        let jobs = store.jobs().ready().map_or(&[][..], Vec::as_slice);
        let free =
            jobs.iter().find(|job| job.collection.is_none() && job.state.is_active() && job.kind != JobKind::Preview);
        let failed = jobs.iter().filter(|job| matches!(job.state, JobState::Failed(_))).count();
        let running = free.map(|job| match &job.state {
            JobState::Running(live) | JobState::Paused(live) => match live.overall {
                Some(done) => format!("{}, {}", ui::job_title(job), ui::percent(done)),
                None => ui::job_title(job),
            },
            _ => ui::job_title(job),
        });
        let told = running.or_else(|| self.freed.clone());
        let work = told
            .clone()
            .or_else(|| (failed > 0).then(|| format!("{} failed", format::plural(failed as u64, "task", "tasks"))));
        let dot = told.is_none() && failed > 0;
        let friends = sharing.then(|| {
            let name = if news { "Friends, something new" } else { "Friends" };
            quiet_button("friends", Some(IconName::Users), "Friends", cx)
                .accessibility_label(name)
                .on_click(|_, window, cx| nav::toggle_panel(nav::Panel::People, window, cx))
        });
        let work = work.map(|text| {
            Button::new("work")
                .ghost()
                .h(dp(36.0))
                .px(dp(12.0))
                .rounded(px(10.0))
                .accessibility_label(text.clone())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(8.0))
                        .text_support()
                        .text_color(t.fg_muted)
                        .children(dot.then(|| ui::dot(t.danger)))
                        .child(text),
                )
                .on_click(|_, window, cx| nav::go(nav::Place::Activity, window, cx))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(dp(36.0))
            // The glyphs of the quiet buttons stand on the edge of the rows.
            .mx(dp(-12.0))
            .child(
                quiet_button("add-folder", Some(IconName::Plus), "Add folder", cx)
                    .on_click(|_, window, cx| nav::open_dialog(Dialog::AddFolder { path: None }, window, cx)),
            )
            .children(friends.map(|friends| {
                div().relative().child(friends).when(news, |holder| {
                    holder.child(div().absolute().top(dp(7.0)).right(dp(6.0)).size(dp(7.0)).rounded_full().bg(t.accent))
                })
            }))
            .child(div().flex_1())
            .children(work)
            .child(
                quiet_button("settings", Some(IconName::Settings), "Settings", cx)
                    .on_click(|_, window, cx| nav::open_settings(SettingsSection::default(), window, cx)),
            )
    }
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let room = Room::of(window);
        let store = crate::app::store(cx);
        let store = store.read(cx);
        let failure = store.library().failure().cloned();
        let loading = matches!(store.library(), Loadable::Loading);
        let empty = !loading && failure.is_none() && self.items.is_empty() && self.shown.is_empty();
        if self.homecoming.as_ref().is_some_and(Homecoming::is_over) {
            self.homecoming = None;
        }
        self.rows.borrow_mut().clear();
        let header = self.header(&room, cx);
        let body = if let Some(failure) = failure {
            ErrorNotice::new("library-error", failure)
                .on_retry(|_, cx| crate::app::store(cx).update(cx, |store, cx| store.reload(cx)))
                .into_any_element()
        } else if loading {
            let rows =
                (0..3).map(|_| div().h(dp(room.row)).rounded(px(14.0)).bg(t.panel).border_1().border_color(t.border));
            div().flex().flex_col().gap(dp(12.0)).when(self.slow, |list| list.children(rows)).into_any_element()
        } else if empty {
            rows::nothing_yet(&room, cx).into_any_element()
        } else if self.shown.is_empty() {
            let query = self.search.read(cx).value();
            let text = format!("No folder is called \u{201c}{query}\u{201d}.");
            div().pl(dp(room.text)).text_color(t.fg_muted).child(text).into_any_element()
        } else {
            self.list(&room, cx).into_any_element()
        };
        let coming = self.homecoming.as_ref().map(|coming| {
            let name = self.items.iter().find(|item| item.id == coming.id).map(|item| item.name.clone());
            (coming.folder(), coming.name(name.unwrap_or_default().into()))
        });
        let (folder, name) = coming.unzip();
        let content = div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(div().flex_1().min_h_0().mt(dp(rows::above(&room))).child(body))
            .child(div().mt(dp(rows::below(&room))).child(self.lower_edge(cx)));
        div()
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
                    // Enter on a button belongs to it.
                    cx.propagate();
                }
            }))
            .on_key_down(cx.listener(|home, event: &KeyDownEvent, window, cx| {
                let on_row = home.list_focus.is_focused(window);
                if event.keystroke.key == "escape" && home.searching {
                    cx.stop_propagation();
                    home.close_search(window, cx);
                } else if event.keystroke.key == "space" && on_row {
                    cx.stop_propagation();
                    home.open_selected(window, cx);
                } else if let Some(step) = far_step(event) {
                    cx.stop_propagation();
                    home.select(step, window, cx);
                }
            }))
            .relative()
            .size_full()
            .child(ghost_logo(cx))
            .children(folder)
            .child(
                div().relative().size_full().flex().justify_center().child(
                    div()
                        .size_full()
                        .max_w(dp(LIMIT + 2.0 * room.edge))
                        .px(dp(room.edge))
                        .pt(dp(room.top()))
                        .pb(dp(room.edge))
                        .child(motion::content_in("content", content)),
                ),
            )
            .children(name)
            .test_support()
    }
}

impl HomePage {
    /// Only the rows in view are drawn.
    fn list(&mut self, room: &Room, cx: &mut Context<Self>) -> impl IntoElement {
        let height = rows::height(room, self.shown.len());
        let list = uniform_list(
            "folders",
            self.shown.len(),
            cx.processor(move |home, range: std::ops::Range<usize>, window, cx| {
                range.map(|place| home.row(place, height, window, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let scroll = self.scroll.0.borrow().base_handle.clone();
        let more = scroll.clone();
        let background = tokens(cx).bg;
        // While there is more below, the lower edge of the list fades.
        let fade = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                if more.max_offset().y + more.offset().y > px(1.0) {
                    let edge = dp(32.0).to_pixels(window.rem_size());
                    let edge = Bounds::new(point(bounds.left(), bounds.bottom() - edge), size(bounds.size.width, edge));
                    let gradient = linear_gradient(
                        180.0,
                        linear_color_stop(background.opacity(0.0), 0.0),
                        linear_color_stop(background, 1.0),
                    );
                    window.paint_quad(fill(edge, gradient));
                }
            },
        );
        div().relative().size_full().child(list).child(fade.absolute().inset_0()).child(Scrollbar::vertical(&scroll))
    }
}
