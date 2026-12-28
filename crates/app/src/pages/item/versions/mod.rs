//! Every known version of the folder, one row per distinct content, with what to
//! keep and whom to follow. The history can grow long, so it is drawn line by
//! line by the page's own list; see [`crate::ui::long_page`].

mod model;
mod row;
mod settings;

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::*;
use udm_api::{BuildId, CollectionId, Friend, ItemDetail, format};

use self::model::{Line, VersionSort, changed_range, lines};
use super::{Detail, waiting};
use crate::store::{Loaded, StoreEvent};
use crate::theme::dp;
use crate::ui::{EmptyState, Section, menu_item};

/// A guess for the scrollbar until a line has been drawn.
const TYPICAL_LINE: f32 = 104.0;

pub struct VersionsTab {
    item: CollectionId,
    detail: Detail,
    friends: Entity<Loaded<Vec<Friend>>>,
    sort: VersionSort,
    /// Worked out only when the versions or their order change.
    lines: Vec<Line>,
    /// One more than `lines`: the top of the page comes first.
    list: ListState,
    expanded: HashSet<BuildId>,
    advanced: HashSet<BuildId>,
    /// The row whose details have just opened and should be on screen.
    reveal: Option<BuildId>,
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
            sort: VersionSort::default(),
            lines: Vec::new(),
            list: ListState::new(1, ListAlignment::Top, px(200.0)),
            expanded: HashSet::new(),
            advanced: HashSet::new(),
            reveal: None,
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
        let lines = match self.detail.read(cx).ready() {
            Some(data) => lines(&data.versions, self.sort),
            None => vec![Line::Waiting],
        };
        let (range, count) = changed_range(&self.lines, &lines);
        self.list.splice(range.start + 1..range.end + 1, count);
        self.lines = lines;
        // What a line says may have changed, and with it its height.
        self.list.remeasure_items(0..self.list.item_count());
        self.list = self.list.clone().with_uniform_item_height(px(TYPICAL_LINE));
        cx.notify();
    }

    fn set_sort(&mut self, sort: VersionSort, cx: &mut Context<Self>) {
        self.sort = sort;
        self.arrange(cx);
    }

    fn toggle(&mut self, build: BuildId, cx: &mut Context<Self>) {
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

    fn heading(&self, count: usize, cx: &mut Context<Self>) -> Section {
        let current = self.sort;
        let tab = cx.weak_entity();
        let sort = Button::new("version-sort")
            .label(format!("Sort: {}", current.label()))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for sort in VersionSort::ALL {
                    let tab = tab.clone();
                    menu = menu.item(menu_item(sort.label()).checked(sort == current).on_click(move |_, _, cx| {
                        let _ = tab.update(cx, |tab, cx| tab.set_sort(sort, cx));
                    }));
                }
                menu
            });
        Section::new(format::plural(count as u64, "version", "versions"))
            .description(current.explanation())
            .action(sort)
    }

    /// Draws one line of the page below its top.
    pub fn line(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.get(at).copied() else { return Empty.into_any_element() };
        let above = |space: f32| div().pt(dp(space));
        let Some(data) = self.data(cx) else {
            return above(24.0).children(waiting("versions-error", &self.detail, cx)).into_any_element();
        };
        match line {
            Line::Waiting => Empty.into_any_element(),
            Line::Empty => above(24.0)
                .child(EmptyState::new(
                    Icons::RotateCcwClock,
                    "No versions yet",
                    "The first version is recorded when the files have been read.",
                ))
                .into_any_element(),
            Line::Heading => above(24.0).pb(dp(12.0)).child(self.heading(data.versions.len(), cx)).into_any_element(),
            Line::ApartHeading => above(32.0)
                .pb(dp(12.0))
                .child(Section::new("Separate line of development").description(
                    "These branched off and continue on their own. They are not newer or older than your version.",
                ))
                .into_any_element(),
            Line::Version { at: position, apart, .. } => match data.versions.get(position) {
                Some(version) => {
                    let joins = |other: Option<&Line>| matches!(other, Some(Line::Version { apart: beside, .. }) if *beside == apart);
                    let edges = row::Edges {
                        first: !joins(at.checked_sub(1).and_then(|before| self.lines.get(before))),
                        last: !joins(self.lines.get(at + 1)),
                        apart,
                    };
                    self.version_row(version, edges, window, cx)
                }
                None => Empty.into_any_element(),
            },
            Line::Settings => above(32.0)
                .flex()
                .flex_col()
                .gap(dp(32.0))
                .child(self.retention(&data, cx))
                .child(self.following(&data, cx))
                .into_any_element(),
        }
    }
}
