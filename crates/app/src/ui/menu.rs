//! A menu: rows with a glyph, a second line, a muted word or a key, lines
//! between them, and a search field once there are more than eight choices.

use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::Selectable;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::room::Room;
use crate::ui::{OpenSelected, SelectNext, SelectPrevious, fade_ends, far_step, icon, text_input};

/// Choices from which a search field appears.
const SEARCHED: usize = 9;
/// How high a row is in a menu of things to do, and where not all of them would
/// fit into the window: the last one could not be seen.
const LOW: f32 = 40.0;
const LOWEST: f32 = 36.0;
/// What a line between rows takes.
const LINE: f32 = 17.0;
/// What a menu leaves of the window's height: its own padding and 12 on each side.
const AROUND: f32 = 40.0;

type Act = Rc<dyn Fn(&mut Window, &mut App)>;
type Entries = Rc<dyn Fn(&mut App) -> Vec<MenuItem>>;

#[derive(Clone)]
pub struct MenuRow {
    glyph: Option<IconName>,
    name: SharedString,
    second: Option<SharedString>,
    value: Option<SharedString>,
    off: bool,
    chosen: bool,
    act: Act,
    leads: Option<Entries>,
}

impl MenuRow {
    pub fn new(name: impl Into<SharedString>, act: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            glyph: None,
            name: name.into(),
            second: None,
            value: None,
            off: false,
            chosen: false,
            act: Rc::new(act),
            leads: None,
        }
    }

    /// Leads to more entries, which take the place of these.
    pub fn leading(name: impl Into<SharedString>, entries: impl Fn(&mut App) -> Vec<MenuItem> + 'static) -> Self {
        Self { leads: Some(Rc::new(entries)), ..Self::new(name, |_, _| {}) }
    }

    #[cfg(test)]
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn glyph(mut self, glyph: IconName) -> Self {
        self.glyph = Some(glyph);
        self
    }

    pub fn second(mut self, line: impl Into<SharedString>) -> Self {
        self.second = Some(line.into());
        self
    }

    /// The muted word or the key at the right.
    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    /// Every word of a search is in the name or the second line.
    fn matches(&self, query: &str) -> bool {
        let words = [Some(&self.name), self.second.as_ref()].into_iter().flatten().map(|part| part.to_lowercase());
        let words = words.collect::<Vec<_>>().join(" ");
        query.split_whitespace().all(|word| words.contains(word))
    }

    /// The one that holds now.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
        self
    }
}

#[derive(Clone)]
pub enum MenuItem {
    Row(MenuRow),
    Line,
}

impl From<MenuRow> for MenuItem {
    fn from(row: MenuRow) -> Self {
        Self::Row(row)
    }
}

/// The open menu.
struct MenuView {
    items: Vec<MenuItem>,
    /// The rows that led to these entries, with what stood beside them.
    from: Vec<(SharedString, Vec<MenuItem>)>,
    /// Things to do in low rows, not one of several to choose.
    commands: bool,
    search: Option<Entity<InputState>>,
    cursor: usize,
    /// The keyboard has been used, so the cursor is shown.
    keyboard: bool,
    focus: FocusHandle,
    popover: Entity<PopoverState>,
    scroll: ScrollHandle,
    _search: Option<Subscription>,
}

impl MenuView {
    /// Positions of the rows that match the search and can be chosen.
    fn shown(&self, cx: &App) -> Vec<usize> {
        let query = self.search.as_ref().map(|search| search.read(cx).value().to_lowercase()).unwrap_or_default();
        (0..self.items.len())
            .filter(|&at| match &self.items[at] {
                MenuItem::Line => query.is_empty(),
                MenuItem::Row(row) => row.matches(&query),
            })
            .collect()
    }

    fn rows(&self, cx: &App) -> Vec<usize> {
        let choosable = |at: &usize| matches!(&self.items[*at], MenuItem::Row(row) if !row.off);
        self.shown(cx).into_iter().filter(choosable).collect()
    }

    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        if rows.is_empty() {
            return;
        }
        // The first press only shows where the cursor is.
        if self.keyboard {
            self.cursor = self.cursor.saturating_add_signed(step);
        }
        self.keyboard = true;
        self.cursor = self.cursor.min(rows.len() - 1);
        if let Some(line) = self.shown(cx).iter().position(|at| *at == rows[self.cursor]) {
            self.scroll.scroll_to_item(line);
        }
        cx.notify();
    }

    fn marked_leads(&self, cx: &App) -> bool {
        let marked = self.rows(cx).get(self.cursor).copied().filter(|_| self.keyboard);
        marked.is_some_and(|at| matches!(&self.items[at], MenuItem::Row(row) if row.leads.is_some()))
    }

    /// Enter: the row that the cursor is seen on.
    fn choose_marked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.rows(cx).get(self.cursor) {
            Some(&at) if self.keyboard => self.choose(at, window, cx),
            _ => self.step(0, cx),
        }
    }

    fn choose(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(MenuItem::Row(row)) = self.items.get(at) else { return };
        if row.off {
            return;
        }
        if let Some(entries) = row.leads.clone() {
            let name = row.name.clone();
            let items = entries(cx);
            self.from.push((name, std::mem::replace(&mut self.items, items)));
            return self.begin_again(cx);
        }
        let act = row.act.clone();
        self.popover.update(cx, |popover, cx| popover.dismiss(window, cx));
        act(window, cx);
    }

    /// The entries that led to these.
    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some((_, items)) = self.from.pop() {
            self.items = items;
            self.begin_again(cx);
        }
    }

    fn begin_again(&mut self, cx: &mut Context<Self>) {
        self.cursor = first(&self.items);
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    fn back_row(&self, name: SharedString, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .id("menu-back")
            .role(Role::MenuItem)
            .aria_label(format!("Back from {name}"))
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(12.0))
            .h(dp(LOW))
            .mb(dp(4.0))
            .px(dp(14.0))
            .rounded(px(10.0))
            .text_color(t.fg_muted)
            .cursor_pointer()
            .hover(move |s| s.bg(t.hover))
            .on_click(cx.listener(|menu, _, _, cx| menu.go_back(cx)))
            .child(icon(IconName::ArrowLeft, 16.0, t.fg_muted))
            .child(div().truncate().child(name))
            .test_support()
    }

    fn row(&self, at: usize, row: &MenuRow, low: f32, chosen_by_key: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let ink = if row.off { t.fg_faint } else { t.fg };
        let name = [Some(&row.name), row.second.as_ref(), row.value.as_ref()]
            .into_iter()
            .flatten()
            .map(|part| part.as_ref())
            .collect::<Vec<_>>()
            .join(", ");
        let hover = t.hover;
        div()
            .id(("menu-row", at))
            .role(Role::MenuItem)
            .aria_label(name)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(12.0))
            .min_h(dp(match row.second {
                Some(_) => 56.0,
                None if self.commands => low,
                None => 52.0,
            }))
            .px(dp(14.0))
            .rounded(px(10.0))
            .text_color(ink)
            .when(chosen_by_key || row.chosen, |line| line.bg(hover))
            .when(row.chosen, |line| {
                line.child(
                    div().absolute().left_0().top(dp(14.0)).bottom(dp(14.0)).w(dp(3.0)).rounded_full().bg(t.accent),
                )
            })
            .when(!row.off, |line| {
                line.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |menu, _, window, cx| menu.choose(at, window, cx)))
            })
            .children(row.glyph.map(|glyph| icon(glyph, 16.0, if row.off { t.fg_faint } else { t.fg_muted })))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(row.name.clone()))
                    .children(row.second.clone().map(|line| div().text_support().text_color(t.fg_muted).child(line))),
            )
            .children(
                row.value.clone().map(|value| div().flex_none().text_support().text_color(t.fg_muted).child(value)),
            )
            .children(row.leads.is_some().then(|| icon(IconName::ChevronRight, 14.0, t.fg_muted)))
            .test_support()
            .into_any_element()
    }
}

impl Render for MenuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let height = Room::of(window).height;
        let rows = self.rows(cx);
        let cursor = self.keyboard.then(|| rows.get(self.cursor.min(rows.len().saturating_sub(1))).copied()).flatten();
        let above = if !self.from.is_empty() { LOW + 4.0 } else { 0.0 };
        let most = height - AROUND - above;
        let shown = self.shown(cx);
        let high = |at: &usize| if matches!(self.items[*at], MenuItem::Line) { LINE } else { LOW };
        let low = if shown.iter().map(high).sum::<f32>() > most { LOWEST } else { LOW };
        let lines: Vec<AnyElement> = shown
            .into_iter()
            .map(|at| match self.items[at].clone() {
                MenuItem::Line => div().flex_none().my(dp(8.0)).h(px(1.0)).bg(t.border).into_any_element(),
                MenuItem::Row(row) => self.row(at, &row, low, cursor == Some(at), cx),
            })
            .collect();
        let many = self.search.is_some();
        div()
            .id("menu")
            .role(Role::Menu)
            .key_context("List")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .min_w(dp(234.0))
            .max_w(dp(444.0))
            .text_body()
            .on_action(cx.listener(|menu, _: &SelectPrevious, _, cx| menu.step(-1, cx)))
            .on_action(cx.listener(|menu, _: &SelectNext, _, cx| menu.step(1, cx)))
            .on_action(cx.listener(|menu, _: &OpenSelected, window, cx| menu.choose_marked(window, cx)))
            .on_key_down(cx.listener(|menu, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if let Some(step) = far_step(event) {
                    cx.stop_propagation();
                    menu.step(step, cx);
                } else if key == "left" && !menu.from.is_empty() {
                    cx.stop_propagation();
                    menu.go_back(cx);
                } else if key == "right" && menu.marked_leads(cx) {
                    cx.stop_propagation();
                    menu.choose_marked(window, cx);
                }
            }))
            .children(self.from.last().map(|(name, _)| self.back_row(name.clone(), cx)))
            .children(self.search.as_ref().map(|search| div().pb(dp(8.0)).child(text_input(search, "Search"))))
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("menu-rows")
                            .flex()
                            .flex_col()
                            .max_h(dp(if many { 320.0 } else { most }))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(lines),
                    )
                    .child(fade_ends(&self.scroll, t.surface_raised, 32.0)),
            )
            .test_support()
    }
}

/// Where the keyboard begins: at the one that holds now.
fn first(items: &[MenuItem]) -> usize {
    let rows = items.iter().filter_map(|item| match item {
        MenuItem::Row(row) if !row.off => Some(row.chosen),
        _ => None,
    });
    rows.enumerate().find(|(_, chosen)| *chosen).map_or(0, |(at, _)| at)
}

/// What a menu keeps while its trigger is on screen.
struct MenuState {
    view: Option<Entity<MenuView>>,
}

/// A button that opens a menu. The entries are made when it opens.
pub fn menu(
    id: impl Into<ElementId>,
    trigger: Button,
    entries: impl Fn(&mut App) -> Vec<MenuItem> + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Popover {
    popover(id.into(), false, entries, |_, _, _| {}, window, cx).trigger(trigger)
}

/// The same for many things to do with something: its rows are lower, and nobody
/// has to search for one.
pub fn commands(
    id: impl Into<ElementId>,
    trigger: Button,
    entries: impl Fn(&mut App) -> Vec<MenuItem> + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Popover {
    popover(id.into(), true, entries, |_, _, _| {}, window, cx).trigger(trigger)
}

/// What a menu opens below that is no button itself, such as the name in a piece
/// of the folder where the whole piece is the button.
struct Below(AnyElement);

impl IntoElement for Below {
    type Element = AnyElement;

    fn into_element(self) -> AnyElement {
        self.0
    }
}

impl Selectable for Below {
    fn selected(self, _: bool) -> Self {
        self
    }

    fn is_selected(&self) -> bool {
        false
    }
}

/// A menu below `what`, open for as long as `open` says. `changed` is told what a
/// click on it, a choice or Escape made of that.
pub fn menu_below(
    id: impl Into<ElementId>,
    what: impl IntoElement,
    open: bool,
    changed: impl Fn(bool, &mut Window, &mut App) + 'static,
    entries: impl Fn(&mut App) -> Vec<MenuItem> + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Popover {
    popover(id.into(), false, entries, changed, window, cx).trigger(Below(what.into_any_element())).open(open)
}

/// A name in a piece of the folder that can be changed: it has a chevron, and a
/// click or `Enter` on it opens the choices below it. `spoken` says what it names.
pub fn name_menu(
    id: &'static str,
    spoken: impl Into<SharedString>,
    name: impl IntoElement,
    entries: impl Fn(&mut App) -> Vec<MenuItem> + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = tokens(cx);
    let open = window.use_keyed_state(ElementId::from((ElementId::from(id), "open")), cx, |_, _| false);
    let (opened, changed) = (open.clone(), open.clone());
    let set = |open: &Entity<bool>, to: bool, cx: &mut App| {
        open.update(cx, |open, cx| {
            *open = to;
            cx.notify();
        });
    };
    let button = div()
        .id(id)
        .role(Role::Button)
        .aria_label(spoken)
        .tab_index(0)
        .flex()
        .min_w_0()
        .items_center()
        .gap(dp(14.0))
        .px(dp(10.0))
        .ml(dp(-10.0))
        .rounded(px(10.0))
        .cursor_pointer()
        .hover(move |s| s.bg(t.hover))
        .focus_visible(move |s| s.shadow(t.focus_ring_inside()))
        .child(div().min_w_0().child(name))
        .child(icon(IconName::ChevronDown, 14.0, t.fg_muted).flex_none())
        .on_click(move |_, _, cx| set(&opened, true, cx))
        .test_support();
    let changed = move |open: bool, _: &mut Window, cx: &mut App| set(&changed, open, cx);
    let open = *open.read(cx);
    // As wide as the name, not as the piece.
    let button = div().flex().min_w_0().child(button);
    menu_below((ElementId::from(id), "menu"), button, open, changed, entries, window, cx).into_any_element()
}

fn popover(
    id: ElementId,
    commands: bool,
    entries: impl Fn(&mut App) -> Vec<MenuItem> + 'static,
    changed: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Popover {
    let state = window.use_keyed_state(ElementId::from((id.clone(), "state")), cx, |_, _| MenuState { view: None });
    let focus =
        window.use_keyed_state(ElementId::from((id.clone(), "focus")), cx, |_, cx| cx.focus_handle()).read(cx).clone();
    let t = tokens(cx);
    let (opening, shown, handle) = (state.clone(), state, focus.clone());
    Popover::new(id)
        .track_focus(&focus)
        .p(dp(8.0))
        .rounded(px(14.0))
        .bg(t.surface_raised)
        .border_1()
        .border_color(t.border)
        .shadow(t.float_shadow())
        .offset(dp(6.0).to_pixels(window.rem_size()))
        .on_open_change(move |open, window, cx| {
            if !*open {
                opening.update(cx, |state, _| state.view = None);
            }
            changed(*open, window, cx);
        })
        .content(move |_, window, cx| {
            shown.read(cx).view.clone().unwrap_or_else(|| {
                let popover = cx.entity();
                let items = entries(cx);
                let choices = items.iter().filter(|item| matches!(item, MenuItem::Row(_))).count();
                let search = (choices >= SEARCHED && !commands)
                    .then(|| cx.new(|cx| InputState::new(window, cx).placeholder("Search")));
                let focus = handle.clone();
                let view = cx.new(|cx| {
                    let subscription = search.as_ref().map(|search| {
                        cx.subscribe_in(search, window, |menu: &mut MenuView, _, event: &InputEvent, window, cx| {
                            match event {
                                InputEvent::Change => {
                                    (menu.cursor, menu.keyboard) = (0, true);
                                    cx.notify();
                                }
                                InputEvent::PressEnter { .. } => menu.choose_marked(window, cx),
                                _ => {}
                            }
                        })
                    });
                    let cursor = first(&items);
                    MenuView {
                        items,
                        from: Vec::new(),
                        commands,
                        search: search.clone(),
                        cursor,
                        keyboard: false,
                        focus,
                        popover,
                        scroll: ScrollHandle::new(),
                        _search: subscription,
                    }
                });
                if let Some(search) = search {
                    window.defer(cx, move |window, cx| search.focus_handle(cx).focus(window, cx));
                }
                shown.update(cx, |state, _| state.view = Some(view.clone()));
                view
            })
        })
}
