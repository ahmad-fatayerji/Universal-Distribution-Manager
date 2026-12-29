//! The versions that are not in the folder, one plain row for each distinct
//! content, below it. The history can grow long, so only the rows in view are
//! drawn. The details of a version in the folder open at the top of the list.

mod details;
mod model;
mod row;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{BuildId, CollectionId, Friend, ItemDetail, VersionInfo};

use self::model::{Line, changed_range, lines, names_in_short};
pub(crate) use self::model::{date_line, files_here, list_here, version_before};
use super::{Below, Detail, ItemPage, waiting};
use crate::store::{Loaded, StoreEvent};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::page::room_below;
use crate::ui::room::Room;
use crate::ui::{assume_heights, fade_ends, icon};

/// The words above the rows.
const LABEL: f32 = 34.0;
/// Between those with a place in the history and the others.
const APART: f32 = 10.0;

/// The list below the folder, which leaves out what is `in_folder`, and above it the
/// `line` about other work. In a low window it is folded into one row.
pub(super) fn below(
    versions: &Entity<VersionsTab>,
    in_folder: Vec<BuildId>,
    line: Option<AnyElement>,
    room: &Room,
    cx: &mut App,
) -> Option<Below> {
    let line_height = if line.is_some() { super::pieces::LINE_BELOW + room.gap / 2.0 } else { 0.0 };
    let (natural, folded) = versions.update(cx, |versions, cx| {
        versions.show_in_folder(in_folder, cx);
        let natural = versions.natural_height(room);
        // Room for the words and two rows is the least that is of any use.
        let left = room_below(room) - line_height;
        versions.foldable = versions.open.is_none() && natural > left && left < LABEL + 2.0 * room.row;
        (natural, (versions.foldable && !versions.unfolded).then(|| versions.folded_row(room, cx)))
    });
    if natural == 0.0 && line.is_none() {
        return None;
    }
    let (list, height) = match folded {
        Some(row) => (row.into_any_element(), room.row),
        None => (versions.clone().into_any_element(), natural),
    };
    let content = div()
        .size_full()
        .flex()
        .flex_col()
        .gap(dp(room.gap / 2.0))
        .children(line)
        .child(div().flex_1().min_h_0().child(list))
        .into_any_element();
    Some(Below { content, height: height + line_height })
}

pub struct VersionsTab {
    item: CollectionId,
    detail: Detail,
    friends: Entity<Loaded<Vec<Friend>>>,
    page: WeakEntity<ItemPage>,
    /// Worked out only when the versions change.
    lines: Vec<Line>,
    list: ListState,
    /// The versions that the folder shows.
    in_folder: Vec<BuildId>,
    /// There is too little room for the list, and whether it is wanted all the same.
    foldable: bool,
    unfolded: bool,
    /// One version has its details open at a time.
    pub(super) open: Option<BuildId>,
    pub(super) advanced: HashSet<BuildId>,
    /// The row whose details have just opened and should be on screen.
    reveal: Option<BuildId>,
    /// The row the keyboard is on: one tab stop for the whole list.
    cursor: Option<BuildId>,
    focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl VersionsTab {
    pub fn new(item: CollectionId, detail: Detail, page: WeakEntity<ItemPage>, cx: &mut Context<Self>) -> Self {
        let friends = Loaded::new(cx, |backend| backend.friends(), |event| matches!(event, StoreEvent::Sharing));
        let store = crate::app::store(cx);
        let _subscriptions = [
            cx.observe(&detail, |tab, _, cx| {
                tab.arrange(cx);
                cx.notify();
            }),
            cx.observe(&friends, |_, _, cx| cx.notify()),
            // Another text size changes every height.
            cx.subscribe(&store, |tab, _, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Settings | StoreEvent::People) {
                    tab.list.remeasure();
                    assume_heights(&tab.list);
                    cx.notify();
                }
            }),
        ];
        let mut tab = Self {
            item,
            detail,
            friends,
            page,
            lines: Vec::new(),
            // Measured whole, so that one fast scroll reaches the end of a long history.
            list: ListState::new(0, ListAlignment::Top, px(200.0)).measure_all(),
            in_folder: Vec::new(),
            foldable: false,
            unfolded: false,
            open: None,
            advanced: HashSet::new(),
            reveal: None,
            cursor: None,
            focus: cx.focus_handle().tab_stop(true),
            _subscriptions,
        };
        tab.arrange(cx);
        tab
    }

    fn data(&self, cx: &App) -> Option<Arc<ItemDetail>> {
        self.detail.read(cx).ready().cloned()
    }

    /// What the folder above shows, which the list leaves out. The list is drawn
    /// right after it, so nobody has to be told.
    fn show_in_folder(&mut self, builds: Vec<BuildId>, cx: &App) {
        if self.in_folder != builds {
            self.in_folder = builds;
            self.arrange(cx);
        }
    }

    /// How high the list is as a whole. Details are as high as they can be.
    fn natural_height(&self, room: &Room) -> f32 {
        let height = |line: &Line| match line {
            Line::Piece { .. } => f32::INFINITY,
            Line::Version { build, .. } if self.open == Some(*build) => f32::INFINITY,
            Line::Version { apart, .. } => room.row + if *apart { APART } else { 0.0 },
            Line::Waiting | Line::Other => LABEL,
        };
        self.lines.iter().map(height).sum()
    }

    /// The whole list as one row.
    fn folded_row(&self, room: &Room, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = tokens(cx);
        let data = self.data(cx);
        let versions = data.iter().flat_map(|data| &data.versions);
        let names = names_in_short(versions.filter(|version| self.shown().any(|build| build == version.build)));
        let (hover, ring) = (t.hover, t.focus_ring_inside());
        div()
            .id("other-versions")
            .role(Role::Button)
            .aria_label(format!("Other versions: {names}"))
            .aria_expanded(false)
            .tab_index(0)
            .flex()
            .items_center()
            .gap(dp(14.0))
            .h(dp(room.row))
            .pl(dp(room.text))
            .pr(dp(16.0))
            .rounded(px(14.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.shadow(ring))
            .child(div().flex_none().text_item_name().child("Other versions"))
            .child(div().min_w_0().truncate().text_support().text_color(t.fg_muted).child(names))
            .child(icon(IconName::ChevronDown, 14.0, t.fg_muted).flex_none())
            .on_click(cx.listener(|tab, _, _, cx| {
                tab.unfolded = true;
                cx.notify();
            }))
            .test_support()
    }

    /// The words above the rows, which fold a list away again that has too little room.
    fn label(&self, room: &Room, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let words = div().text_support().font_weight(FontWeight::SEMIBOLD).child("Other versions");
        let line = div().h(dp(LABEL)).pl(dp(room.text));
        if !self.foldable {
            return line.child(words);
        }
        line.child(
            div()
                .id("fold-versions")
                .role(Role::Button)
                .aria_label("Other versions")
                .aria_expanded(true)
                .tab_index(0)
                .flex()
                .items_center()
                .gap(dp(10.0))
                .cursor_pointer()
                .child(words)
                .child(icon(IconName::ChevronUp, 14.0, t.fg_muted))
                .on_click(cx.listener(|tab, _, _, cx| {
                    tab.unfolded = false;
                    cx.notify();
                }))
                .test_support(),
        )
    }

    /// Brings the lines up to date. Those that stay keep their place on screen.
    fn arrange(&mut self, cx: &App) {
        let lines = match self.data(cx) {
            Some(data) => lines(&data.versions, &self.in_folder, self.open),
            None => vec![Line::Waiting],
        };
        let (range, count) = changed_range(&self.lines, &lines);
        self.list.splice(range, count);
        self.lines = lines;
        // What a line says may have changed, and with it its height.
        self.list.remeasure_items(0..self.list.item_count());
        assume_heights(&self.list);
    }

    /// The versions in the order shown.
    fn shown(&self) -> impl DoubleEndedIterator<Item = BuildId> {
        self.lines.iter().filter_map(|line| match line {
            Line::Version { build, .. } => Some(*build),
            _ => None,
        })
    }

    fn cursor(&self) -> Option<BuildId> {
        self.cursor.filter(|cursor| self.shown().any(|build| build == *cursor)).or_else(|| self.shown().next())
    }

    fn select(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let all: Vec<BuildId> = self.shown().collect();
        let Some(at) = self.cursor().and_then(|cursor| all.iter().position(|build| *build == cursor)) else { return };
        let to = at.saturating_add_signed(step).min(all.len() - 1);
        self.cursor = Some(all[to]);
        if let Some(line) =
            self.lines.iter().position(|l| matches!(l, Line::Version { build, .. } if *build == all[to]))
        {
            self.list.scroll_to_reveal_item(line);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Opens or closes the details of a version, in the list or in the folder.
    pub(super) fn toggle(&mut self, build: BuildId, cx: &mut Context<Self>) {
        if self.shown().any(|listed| listed == build) {
            self.cursor = Some(build);
        }
        if self.open == Some(build) {
            self.open = None;
        } else {
            self.open = Some(build);
            self.reveal = Some(build);
            if self.in_folder.contains(&build) {
                self.list.scroll_to_reveal_item(0);
            }
        }
        self.arrange(cx);
        cx.notify();
    }

    /// `Escape`: false if nothing was open.
    pub(super) fn close_details(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.open.take().is_some();
        if open {
            self.arrange(cx);
            cx.notify();
        }
        open
    }

    fn toggle_advanced(&mut self, build: BuildId, cx: &mut Context<Self>) {
        if !self.advanced.remove(&build) {
            self.advanced.insert(build);
        }
        self.arrange(cx);
        cx.notify();
    }

    fn line(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.get(at).copied() else { return Empty.into_any_element() };
        let room = Room::of(window);
        let Some(data) = self.data(cx) else {
            let waiting = waiting("versions-error", &self.detail, cx);
            return div().px(dp(room.pad)).children(waiting).into_any_element();
        };
        let content = match line {
            Line::Waiting => div(),
            // The folder says that the files are being read.
            Line::Other => self.label(&room, cx),
            Line::Piece { at, .. } => match data.versions.get(at) {
                Some(version) => self.piece_details(version, &room, cx),
                None => div(),
            },
            Line::Version { at: position, apart, .. } => match data.versions.get(position) {
                Some(version) => {
                    let row = self.version_row(version, &data.versions, &room, window, cx);
                    if apart { row.pt(dp(APART)) } else { row }
                }
                None => div(),
            },
        };
        content.into_any_element()
    }

    /// The details of a version in the folder, in a surface of their own.
    fn piece_details(&self, version: &VersionInfo, room: &Room, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let title = div().pl(dp(room.text)).pt(dp(12.0)).text_item_name().child(version.title().to_string());
        div()
            .mb(dp(12.0))
            .rounded(px(14.0))
            .bg(t.panel)
            .border_1()
            .border_color(t.border)
            .child(title)
            .child(self.version_details(version, room.text, cx))
    }
}

impl Render for VersionsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().relative().when(!self.lines.is_empty(), |lines| {
            let fades = fade_ends(&self.list, tokens(cx).bg, 32.0);
            let list = list(self.list.clone(), cx.processor(Self::line)).size_full();
            lines.child(list).child(fades).vertical_scrollbar(&self.list)
        })
    }
}
