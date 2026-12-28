//! The files of an add-on: searched, grouped and ticked. Only the visible lines
//! exist, and the list is one stop for the keyboard: arrows move, Space ticks.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ThemeStyled as _, VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ImportChange, ImportFile, format};

use super::model::{self, File, Group, Line, Shown, Total};
use crate::flows::choose::SEARCH_FROM;
use crate::flows::parts::muted;
use crate::theme::{TextRole as _, dp, tokens, window_size};
use crate::ui::{dot, text_input};

/// Design pixels.
const HEADING: f32 = 34.0;
const ONE_LINE: f32 = 34.0;
const TWO_LINES: f32 = 50.0;

pub struct Files {
    files: Arc<Vec<File>>,
    ticked: Vec<bool>,
    total: Total,
    /// An add-on file is taken as it is: its list is only there to be read.
    choosable: bool,
    shown: Arc<Shown>,
    /// How many of each shown group are ticked.
    ticked_shown: [usize; 4],
    /// The line that Space acts on.
    cursor: usize,
    /// What all lines take, before anything was searched for.
    all_lines: f32,
    /// One size per line, for the text size they were made for.
    sizes: Option<(Pixels, Rc<Vec<Size<Pixels>>>)>,
    pub search: Entity<InputState>,
    scroll: VirtualListScrollHandle,
    focus: FocusHandle,
    _filtering: Option<Task<()>>,
    _search: Subscription,
}

/// What a list is made of, prepared away from the screen.
pub struct Prepared {
    files: Vec<File>,
    shown: Shown,
}

pub fn prepare(found: Vec<ImportFile>) -> Prepared {
    let files = model::files(found);
    let shown = model::shown(&files, "");
    Prepared { files, shown }
}

impl Files {
    pub fn new(prepared: Prepared, choosable: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search these files"));
        let _search = cx.subscribe_in(&search, window, |list, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                list.filter(window, cx);
            }
        });
        // What looks private is only included when somebody says so.
        let ticked: Vec<bool> = prepared.files.iter().map(|file| !choosable || file.private.is_none()).collect();
        let total = Total::of(&prepared.files, &ticked);
        let mut list = Self {
            files: Arc::new(prepared.files),
            ticked,
            total,
            choosable,
            shown: Arc::default(),
            ticked_shown: [0; 4],
            cursor: 0,
            all_lines: 0.0,
            sizes: None,
            search,
            scroll: VirtualListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _filtering: None,
            _search,
        };
        list.show(prepared.shown, cx);
        list.all_lines = list.shown.lines.iter().map(|line| list.height_of(*line)).sum();
        list
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether something was left out because it looks private.
    pub fn has_private(&self) -> bool {
        self.choosable && self.files.iter().any(|file| file.private.is_some())
    }

    pub fn total(&self) -> Total {
        self.total
    }

    /// The files that are not wanted, as the engine names them.
    pub fn left_out(&self) -> Vec<udm_api::RelPath> {
        let out = self.files.iter().zip(&self.ticked).filter(|(_, ticked)| !**ticked);
        out.filter_map(|(file, _)| udm_api::RelPath::parse(&file.name).ok()).collect()
    }

    fn filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (files, search) = (self.files.clone(), self.search.read(cx).value().to_string());
        self._filtering = Some(cx.spawn_in(window, async move |list, cx| {
            let shown = cx.background_spawn(async move { model::shown(&files, &search) }).await;
            let _ = list.update(cx, |list, cx| {
                list.show(shown, cx);
                list.scroll.scroll_to_item(0, ScrollStrategy::Top);
            });
        }));
    }

    fn show(&mut self, shown: Shown, cx: &mut Context<Self>) {
        self.shown = Arc::new(shown);
        self.sizes = None;
        self.cursor = 0;
        self.count_shown();
        cx.notify();
    }

    fn count_shown(&mut self) {
        for (at, members) in self.shown.groups.iter().enumerate() {
            self.ticked_shown[at] = members.iter().filter(|&&file| self.ticked[file]).count();
        }
    }

    /// Ticks or unticks what a line stands for: one file, or the shown files of
    /// a group.
    pub fn toggle(&mut self, line: usize, cx: &mut Context<Self>) {
        if !self.choosable {
            return;
        }
        let shown = self.shown.clone();
        match shown.lines.get(line) {
            Some(&Line::File(file)) => self.ticked[file] = !self.ticked[file],
            Some(&Line::Heading(group)) => {
                let members = &shown.groups[group.index()];
                let on = self.ticked_shown[group.index()] < members.len();
                for &file in members {
                    self.ticked[file] = on;
                }
            }
            None => return,
        }
        self.cursor = line;
        self.count_shown();
        self.total = Total::of(&self.files, &self.ticked);
        cx.notify();
    }

    fn height_of(&self, line: Line) -> f32 {
        match line {
            Line::Heading(_) => HEADING,
            Line::File(at) if self.files[at].private.is_some() => TWO_LINES,
            Line::File(_) => ONE_LINE,
        }
    }

    fn sizes(&mut self, window: &Window) -> Rc<Vec<Size<Pixels>>> {
        let rem = window.rem_size();
        if let Some((made_for, sizes)) = &self.sizes
            && *made_for == rem
        {
            return sizes.clone();
        }
        let of = |line: &Line| size(px(0.0), dp(self.height_of(*line)).to_pixels(rem));
        let sizes = Rc::new(self.shown.lines.iter().map(of).collect::<Vec<_>>());
        self.sizes = Some((rem, sizes.clone()));
        sizes
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let last = self.shown.lines.len().saturating_sub(1);
        let to = match event.keystroke.key.as_str() {
            "up" => self.cursor.saturating_sub(1),
            "down" => (self.cursor + 1).min(last),
            "pageup" => self.cursor.saturating_sub(6),
            "pagedown" => (self.cursor + 6).min(last),
            "home" => 0,
            "end" => last,
            "space" => {
                self.toggle(self.cursor, cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        self.cursor = to;
        self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        cx.stop_propagation();
        cx.notify();
    }

    fn line(&self, at: usize, marked: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let line = *self.shown.lines.get(at)?;
        let (label, content, ticked, mixed) = match line {
            Line::Heading(group) => {
                let count = self.shown.groups[group.index()].len();
                let ticked = self.ticked_shown[group.index()];
                let text = match self.choosable {
                    true => format!("{} · {ticked} of {count}", group.label()),
                    false => format!("{} · {count}", group.label()),
                };
                let content = div().text_body().font_weight(FontWeight::SEMIBOLD).child(text.clone());
                (text, content, ticked == count, ticked > 0 && ticked < count)
            }
            Line::File(file) => {
                let ticked = self.ticked[file];
                let file = &self.files[file];
                let size = match file.change {
                    ImportChange::Removed => "removed".to_string(),
                    _ => format::bytes(file.bytes),
                };
                let why = file.private.map(|why| match (file.group(), file.change) {
                    (Group::Private, ImportChange::Added) => format!("Added · {why}"),
                    (Group::Private, ImportChange::Replaced) => format!("Replaced · {why}"),
                    (Group::Private, ImportChange::Removed) => format!("Removed · {why}"),
                    _ => why.to_string(),
                });
                let label = match &why {
                    Some(why) => format!("{}, {size}, {why}", file.name),
                    None => format!("{}, {size}", file.name),
                };
                let name = div()
                    .flex()
                    .gap(dp(12.0))
                    .child(div().flex_1().min_w_0().truncate().text_ellipsis_middle().child(file.name.clone()))
                    .child(div().flex_none().text_color(t.fg_muted).child(size));
                let content = div().text_support().child(name).children(why.map(|why| {
                    let why = muted(why, cx).min_w_0().truncate();
                    div().flex().items_center().gap(dp(6.0)).child(dot(t.warning)).child(why)
                }));
                (label, content, ticked, false)
            }
        };
        let indent = matches!(line, Line::File(_)) && self.choosable;
        let row = div()
            .id(("row", at))
            .h(dp(self.height_of(line)))
            .w_full()
            .flex()
            .items_center()
            .px(dp(8.0))
            .when(indent, |row| row.pl(dp(28.0)))
            .when(marked, |row| row.bg(t.surface_sunken));
        Some(match self.choosable {
            true => row
                .child(
                    Checkbox::new(("tick", at))
                        .accessibility_label(label)
                        .checked(ticked)
                        .indeterminate(mixed)
                        .tab_stop(false)
                        .size_full()
                        .items_center()
                        .child(content.w_full().min_w_0())
                        .on_change(cx.listener(move |list, _: &bool, window, cx| {
                            list.focus.focus(window, cx);
                            list.toggle(at, cx);
                        })),
                )
                .into_any_element(),
            false => row.role(Role::ListItem).aria_label(label).child(content.w_full().min_w_0()).into_any_element(),
        })
    }
}

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sizes = self.sizes(window);
        let has_focus = self.focus.is_focused(window) && window.last_input_was_keyboard();
        // As high as it needs, and no lower while a search leaves less.
        let height = self.all_lines.min(if window_size(window).1 < 700.0 { 180.0 } else { 260.0 });
        let search = (self.len() >= SEARCH_FROM).then(|| text_input(&self.search, "Search these files", cx));
        let name = match self.choosable {
            true => "Files of the add-on. Arrows move, Space ticks.",
            false => "Files of the add-on",
        };
        let empty = self.shown.lines.is_empty();
        let list = div()
            .id("addon-files")
            .role(Role::List)
            .aria_label(name)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|list, event, _, cx| list.on_key(event, cx)))
            .relative()
            .h(dp(height))
            // The names stand where the text above them does.
            .mx(dp(-8.0))
            .rounded(dp(6.0))
            .when(has_focus, |list| list.focus_ring_style(window, cx))
            .child(
                v_virtual_list(cx.entity(), "lines", sizes, |list, range, window, cx| {
                    let marked = list.focus.is_focused(window) && window.last_input_was_keyboard();
                    let cursor = list.cursor;
                    range.filter_map(|at| list.line(at, marked && at == cursor, cx)).collect()
                })
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .when(empty, |list| {
                list.child(div().absolute().top_0().p(dp(12.0)).text_support().child("No file has that name."))
            })
            .test_support();
        div().flex().flex_col().gap(dp(8.0)).children(search).child(list)
    }
}
