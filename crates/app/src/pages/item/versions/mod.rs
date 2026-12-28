//! The versions of the folder, one plain row per distinct content. The history
//! can grow long, so it is drawn line by line by the page's own list. Ticking
//! two versions raises a bar that makes a patch from one to the other.

mod details;
mod model;
mod row;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{BuildId, CollectionId, Friend, ItemDetail, ItemStatus, PatchBase, PatchTarget, VersionInfo};

use self::model::{Line, changed_range, lines, patch_order};
pub(crate) use self::model::{date_line, files_here, version_before};
use super::{Detail, bottom_bar, waiting};
use crate::nav::{self, PatchSides};
use crate::store::{Loaded, StoreEvent};
use crate::theme::{CONTENT_WIDTH, TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, EmptyState, IconButton, assume_heights};

pub struct VersionsTab {
    item: CollectionId,
    detail: Detail,
    friends: Entity<Loaded<Vec<Friend>>>,
    /// Worked out only when the versions change.
    lines: Vec<Line>,
    /// One more than `lines`: the top of the page comes first.
    list: ListState,
    expanded: HashSet<BuildId>,
    advanced: HashSet<BuildId>,
    /// The row whose details have just opened and should be on screen.
    reveal: Option<BuildId>,
    /// The row the keyboard is on: one tab stop for the whole list.
    cursor: Option<BuildId>,
    focus: FocusHandle,
    /// At most two, in the order in which they were ticked.
    ticked: Vec<BuildId>,
    swapped: bool,
    /// Of the page. Set by the page before its lines are drawn.
    pub(super) width: f32,
    _subscriptions: [Subscription; 3],
}

impl VersionsTab {
    pub fn new(item: CollectionId, detail: Detail, cx: &mut Context<Self>) -> Self {
        let friends = Loaded::new(cx, |backend| backend.friends(), |event| matches!(event, StoreEvent::Sharing));
        let store = crate::app::store(cx);
        let _subscriptions = [
            cx.observe(&detail, |tab, _, cx| tab.arrange(cx)),
            cx.observe(&friends, |_, _, cx| cx.notify()),
            // Another text size changes every height.
            cx.subscribe(&store, |tab, _, event: &StoreEvent, _| {
                if matches!(event, StoreEvent::Settings) {
                    tab.list.remeasure();
                }
            }),
        ];
        let mut tab = Self {
            item,
            detail,
            friends,
            lines: Vec::new(),
            list: ListState::new(1, ListAlignment::Top, px(200.0)),
            expanded: HashSet::new(),
            advanced: HashSet::new(),
            reveal: None,
            cursor: None,
            focus: cx.focus_handle().tab_stop(true),
            ticked: Vec::new(),
            swapped: false,
            width: CONTENT_WIDTH,
            _subscriptions,
        };
        tab.arrange(cx);
        tab
    }

    pub fn list(&self) -> &ListState {
        &self.list
    }

    fn data(&self, cx: &App) -> Option<Arc<ItemDetail>> {
        self.detail.read(cx).ready().cloned()
    }

    /// Brings the lines up to date. Those that stay keep their place on screen.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let data = self.data(cx);
        let lines = match &data {
            Some(data) => lines(&data.versions),
            None => vec![Line::Waiting],
        };
        if let Some(data) = &data {
            self.ticked.retain(|build| data.versions.iter().any(|version| version.build == *build));
        }
        let (range, count) = changed_range(&self.lines, &lines);
        self.list.splice(range.start + 1..range.end + 1, count);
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
            self.list.scroll_to_reveal_item(line + 1);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn toggle(&mut self, build: BuildId, cx: &mut Context<Self>) {
        self.cursor = Some(build);
        if !self.expanded.remove(&build) {
            self.expanded.insert(build);
            self.reveal = Some(build);
        }
        cx.notify();
    }

    fn toggle_advanced(&mut self, build: BuildId, cx: &mut Context<Self>) {
        if !self.advanced.remove(&build) {
            self.advanced.insert(build);
        }
        cx.notify();
    }

    fn tick(&mut self, build: BuildId, window: &mut Window, cx: &mut Context<Self>) {
        // Where Escape and the arrow keys then work.
        self.cursor = Some(build);
        self.focus.focus(window, cx);
        match self.ticked.iter().position(|ticked| *ticked == build) {
            Some(at) => {
                self.ticked.remove(at);
            }
            None => {
                // A third tick takes the place of the second.
                self.ticked.truncate(1);
                self.ticked.push(build);
            }
        }
        self.swapped = false;
        cx.notify();
    }

    pub(super) fn clear_ticks(&mut self, cx: &mut Context<Self>) {
        self.ticked.clear();
        cx.notify();
    }

    /// Whether the bar that makes a patch is up, so that the page offers no
    /// second button of the same weight.
    pub(super) fn has_pair(&self) -> bool {
        self.ticked.len() == 2
    }

    fn pair<'a>(&self, data: &'a ItemDetail) -> Option<(&'a VersionInfo, &'a VersionInfo)> {
        let [first, second] = self.ticked.as_slice() else { return None };
        let (from, to) = patch_order(&data.versions, *first, *second)?;
        Some(if self.swapped { (to, from) } else { (from, to) })
    }

    /// The bar at the bottom of the page while two versions are ticked.
    pub(super) fn bar(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let data = self.data(cx)?;
        let (from, to) = self.pair(&data)?;
        let t = tokens(cx);
        let item = self.item;
        let missing = [from, to].into_iter().find(|version| !files_here(version));
        let problem = missing.map(|version| format!("{} is not on this PC. Get it first.", version.title()));
        let (from_build, to_build) = (from.build, to.build);
        let named =
            |version: &VersionInfo| div().min_w_0().truncate().text_item_name().child(version.title().to_string());
        let pair = div()
            .flex()
            .flex_1()
            .min_w(dp(200.0))
            .items_center()
            .gap(dp(8.0))
            .child(named(from))
            .child(div().text_color(t.fg_muted).child("\u{2192}"))
            .child(named(to));
        let actions = div()
            .flex()
            .items_center()
            .gap(dp(8.0))
            .child(IconButton::new("swap", Icons::ArrowLeftRight, "Swap direction").tooltip("Swap direction").on_click(
                cx.listener(|tab, _, _, cx| {
                    tab.swapped = !tab.swapped;
                    cx.notify();
                }),
            ))
            .child(
                Button::new("patch-between")
                    .primary()
                    .label("Create patch")
                    .accessibility_label("Create patch between the ticked versions")
                    .sized()
                    .off(missing.is_some(), &t)
                    .on_click(move |_, window, cx| {
                        let sides = PatchSides {
                            from: Some(PatchBase::KnownVersion { item, build: from_build }),
                            to: Some(PatchTarget::KnownVersion { item, build: to_build }),
                        };
                        nav::new_patch(sides, window, cx);
                    }),
            )
            .child(
                IconButton::new("untick", Icons::X, "Clear the ticks")
                    .on_click(cx.listener(|tab, _, _, cx| tab.clear_ticks(cx))),
            );
        let content = div()
            .child(div().flex().flex_wrap().items_center().gap(dp(12.0)).child(pair).child(actions))
            .when_some(problem, |bar, problem| {
                bar.child(div().pt(dp(4.0)).text_support().text_color(t.fg_muted).child(problem))
            });
        Some(
            bottom_bar(format!("Patch from {} to {}", from.title(), to.title()), content, window, cx)
                .into_any_element(),
        )
    }

    /// Draws one line of the page below its top.
    pub fn line(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.get(at).copied() else { return Empty.into_any_element() };
        let Some(data) = self.data(cx) else {
            let waiting = waiting("versions-error", &self.detail, cx);
            return div().pt(dp(16.0)).children(waiting).into_any_element();
        };
        let content = match line {
            Line::Waiting => div(),
            // The notice says that the files are being read.
            Line::Empty if data.item.status == ItemStatus::Preparing => div(),
            Line::Empty => div().pt(dp(16.0)).child(EmptyState::new(
                Icons::RotateCcwClock,
                "No versions yet",
                "The first one appears when the files have been read.",
            )),
            Line::Version { at: position, .. } => match data.versions.get(position) {
                Some(version) => {
                    let edges =
                        row::Edges { first: at == 0, last: at + 1 == self.lines.len(), pairs: data.versions.len() > 1 };
                    let row = self.version_row(version, &edges, window, cx);
                    div().when(at == 0, |first| first.pt(dp(16.0))).child(row)
                }
                None => div(),
            },
        };
        content.into_any_element()
    }
}
