//! The versions that are not in the folder, one plain row for each distinct
//! content, below it. The history can grow long, so only the rows in view are
//! drawn. The details of a version in the folder open at the top of the list.

mod details;
mod model;
mod row;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{BuildId, CollectionId, Friend, ItemDetail, ItemStatus, VersionInfo};

use self::model::{Line, changed_range, lines};
pub(crate) use self::model::{date_line, files_here, version_before};
use super::{Detail, ItemPage, waiting};
use crate::store::{Loaded, StoreEvent};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::assume_heights;
use crate::ui::room::Room;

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
            cx.observe(&detail, |tab, _, cx| tab.arrange(cx)),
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

    /// What the folder above shows, which the list leaves out.
    pub(super) fn show_in_folder(&mut self, builds: Vec<BuildId>, cx: &mut Context<Self>) {
        if self.in_folder != builds {
            self.in_folder = builds;
            self.arrange(cx);
        }
    }

    /// Whether there is anything for the list to show.
    pub(super) fn has_lines(&self) -> bool {
        !self.lines.is_empty()
    }

    /// Brings the lines up to date. Those that stay keep their place on screen.
    fn arrange(&mut self, cx: &mut Context<Self>) {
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
        cx.notify();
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
    }

    /// `Escape`: false if nothing was open.
    pub(super) fn close_details(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.open.take().is_some();
        if open {
            self.arrange(cx);
        }
        open
    }

    fn toggle_advanced(&mut self, build: BuildId, cx: &mut Context<Self>) {
        if !self.advanced.remove(&build) {
            self.advanced.insert(build);
        }
        self.arrange(cx);
    }

    fn line(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.get(at).copied() else { return Empty.into_any_element() };
        let room = Room::of(window);
        let Some(data) = self.data(cx) else {
            let waiting = waiting("versions-error", &self.detail, cx);
            return div().px(dp(room.pad)).children(waiting).into_any_element();
        };
        let t = tokens(cx);
        let content = match line {
            Line::Waiting => div(),
            // The folder says that the files are being read.
            Line::Empty if data.item.status == ItemStatus::Preparing => div(),
            Line::Empty => div()
                .pl(dp(room.text))
                .text_color(t.fg_muted)
                .child("No versions yet. The first one appears when the files have been read."),
            Line::Other => {
                div().pl(dp(room.text)).pb(dp(4.0)).text_support().text_color(t.fg_muted).child("Other versions")
            }
            Line::Piece { at, .. } => match data.versions.get(at) {
                Some(version) => self.piece_details(version, &room, cx),
                None => div(),
            },
            Line::Version { at: position, .. } => match data.versions.get(position) {
                Some(version) => self.version_row(version, &data.versions, &room, window, cx),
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
        div().size_full().relative().when(self.has_lines(), |lines| {
            lines.child(list(self.list.clone(), cx.processor(Self::line)).size_full()).vertical_scrollbar(&self.list)
        })
    }
}
