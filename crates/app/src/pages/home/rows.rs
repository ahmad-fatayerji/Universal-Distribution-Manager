//! The rows of Home: one large button to a folder's page, and what there is to
//! see and do without going there.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    CollectionId, InterruptedUpdate, JobId, JobInfo, JobState, LibraryItem, UpdateSource, VersionInfo, format,
};

use super::model::{self, Action};
use super::{HomePage, Line};
use crate::flows::recovery::way_in;
use crate::nav::{self, Dialog, PatchSides};
use crate::pages::actions::{is_single_file, locate};
use crate::store::{Loaded, StoreEvent, perform};
use crate::theme::{TITLE_BAR, TextRole as _, dp, tokens};
use crate::ui::chain::{VersionChain, chain};
use crate::ui::folder::{own_click, travel};
use crate::ui::room::{Room, Step};
use crate::ui::seam::SmallSeam;
use crate::ui::{IconButton, Tile, dot, get_button, key_hint, neutral_button, phase_amounts};

/// Rows are no higher than this, however much room there is.
const HIGHEST: f32 = 96.0;
/// The buttons at the lower edge, and the space between them and the last row.
const LOWER: f32 = 36.0;
const ABOVE_LOWER: f32 = 18.0;

/// Between the header and the list.
pub fn above(room: &Room) -> f32 {
    if room.tight() { 12.0 } else { 16.0 }
}

/// Between the list and the lower edge. Every row has its gap below it, the last
/// one too.
pub fn below(room: &Room) -> f32 {
    ABOVE_LOWER - gap(room)
}

fn gap(room: &Room) -> f32 {
    if room.tight() { 10.0 } else { 12.0 }
}

/// The rows share the height that is there.
pub fn height(room: &Room, count: usize) -> f32 {
    let around = TITLE_BAR + room.top() + room.tab_row() + above(room) + below(room) + LOWER + room.edge;
    let each = (room.height - around) / count.max(1) as f32 - gap(room);
    each.floor().clamp(room.row, HIGHEST.max(room.row))
}

/// The box of a row, the same for a folder and for what one can do without one.
fn frame(id: impl Into<ElementId>, room: &Room, height: f32, name: String, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    let (hover, ring, line, pressed) = (t.piece_hover, t.focus_ring_inside(), t.border_strong, t.pressed);
    div()
        .id(id)
        .role(Role::ListItem)
        .aria_label(name)
        .flex()
        .items_center()
        .w_full()
        .h(dp(height))
        // The outline is part of the padding.
        .px(dp(room.pad - 1.0))
        .gap(dp(20.0))
        .rounded(px(14.0))
        .border_1()
        .border_color(t.border)
        .bg(t.panel)
        .cursor_pointer()
        .hover(move |s| s.bg(hover).border_color(line))
        .active(move |s| s.bg(pressed))
        .focus_visible(move |s| s.shadow(ring))
}

/// Where the name of a row stands: on the text line of the pages, which in a
/// narrow window is nearer to the tile.
fn words(room: &Room) -> Div {
    div().min_w_0().when(room.narrow(), |words| words.ml(dp(-8.0)))
}

/// What the running work of a row has done, if it says.
fn amount(job: &JobInfo) -> (Option<f32>, Option<String>) {
    match &job.state {
        JobState::Running(live) | JobState::Paused(live) => (live.overall, phase_amounts(&live.progress)),
        _ => (None, None),
    }
}

impl HomePage {
    /// The versions of a folder, read once it is drawn and again when the
    /// library changes.
    fn versions_of(&mut self, id: CollectionId, cx: &mut Context<Self>) -> Vec<VersionInfo> {
        let (loaded, _) = self.versions.entry(id).or_insert_with(|| {
            let loaded =
                Loaded::new(cx, move |backend| backend.versions(id), |event| matches!(event, StoreEvent::Library));
            let watch = cx.observe(&loaded, |_, _, cx| cx.notify());
            (loaded, watch)
        });
        loaded.read(cx).ready().cloned().unwrap_or_default()
    }

    /// A line of the list with the space under it.
    pub(super) fn row(&mut self, place: usize, height: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let room = Room::of(window);
        let Some(&line) = self.shown.get(place) else { return Empty.into_any_element() };
        let cursor = place == self.cursor();
        let selected = cursor && self.list_focus.is_focused(window) && window.last_input_was_keyboard();
        let ring = tokens(cx).focus_ring_inside();
        let row = match line {
            Line::Folder(at) => {
                let item = self.items[at].clone();
                self.folder(&item, &room, height, cx).into_any_element()
            }
            Line::Interrupted(at) => orphan(&self.interrupted[at], &room, height, cx).into_any_element(),
        };
        div()
            .id(("home-line", place))
            .pb(dp(gap(&room)))
            .child(
                div()
                    .id(("home-focus", place))
                    .rounded(px(14.0))
                    .when(cursor, |holder| holder.track_focus(&self.list_focus))
                    .when(selected, |holder| holder.shadow(ring))
                    .child(row),
            )
            .into_any_element()
    }

    fn folder(
        &mut self,
        item: &LibraryItem,
        room: &Room,
        height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = item.id;
        let versions = self.versions_of(id, cx);
        let store = crate::app::store(cx);
        let job = item.active_job.and_then(|job| store.read(cx).job(job)).filter(|job| job.state.is_active()).cloned();
        let transaction = self.interrupted.iter().find(|update| update.item == Some(id)).cloned();
        let said = model::said(item, job.as_ref());
        let t = tokens(cx);
        let tight = room.tight();
        let glyph = if is_single_file(item) { IconName::File } else { IconName::Folder };
        let offered = match &said.action {
            Some(Action::Get { build, .. }) => Some(*build),
            _ => None,
        };
        let size = format::bytes(item.size);
        let tooltip = SharedString::from(format!("{} · {size}", item.path.display()));
        let name = format!("{}, {}, {size}", item.name, said.second);
        let middle = match &job {
            Some(job) => {
                let (done, _) = amount(job);
                SmallSeam::new(SharedString::from(format!("row-seam-{id}")), done, said.second.clone())
                    .tight(tight)
                    .into_any_element()
            }
            None => VersionChain(chain(&versions, offered)).into_any_element(),
        };
        let action = match &job {
            Some(job) => Some(working(job, &item.name, cx)),
            None => said.action.map(|action| button(id, action, item, transaction.as_ref(), cx)),
        };
        let second = div()
            .flex()
            .items_center()
            .gap(dp(8.0))
            .mt(dp(3.0))
            .text_support()
            .text_color(t.fg_muted)
            .children(said.urgent.then(|| dot(t.warning)))
            .child(div().min_w_0().truncate().child(said.second));
        // With very little room the name needs it more than the chain, or while
        // work runs, than the size.
        let small = room.step == Step::Small;
        let middle = (!small || job.is_some()).then_some(middle);
        let size = (!small || job.is_none()).then_some(size);
        let coming = self.homecoming.as_ref().is_some_and(|coming| coming.id == id);
        let (rows, names) = (self.rows.clone(), self.rows.clone());
        let (chain_width, action_width, size_width) = if tight { (130.0, 170.0, 56.0) } else { (160.0, 200.0, 64.0) };
        frame(SharedString::from(format!("folder-{id}")), room, height, name, cx)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_click(cx.listener(move |home, _, window, cx| home.open(id, window, cx)))
            .relative()
            .child(travel::measure(move |bounds| rows.borrow_mut().entry(id).or_default().row = bounds.dilate(px(1.0))))
            .child(Tile::new(glyph, room))
            .child(
                words(room)
                    .flex_grow(1.15)
                    .flex_shrink(1.0)
                    .flex_basis(px(0.0))
                    .child(
                        div()
                            .relative()
                            .child(travel::measure(move |bounds| {
                                names.borrow_mut().entry(id).or_default().name = bounds;
                            }))
                            // On its way back from the page's tab.
                            .when(coming, |name| name.opacity(0.0))
                            .child(div().truncate().text_item_name().child(item.name.clone())),
                    )
                    .child(second),
            )
            .children(middle.map(|middle| div().flex_none().w(dp(chain_width)).overflow_hidden().child(middle)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .flex_none()
                    .when(!small, |action| action.min_w(dp(action_width)))
                    .when(!tight, |action| action.flex_grow(1.0).flex_basis(px(0.0)))
                    .children(action),
            )
            .children(
                size.map(|size| div().flex_none().w(dp(size_width)).text_right().text_color(t.fg_muted).child(size)),
            )
            .test_support()
    }
}

/// The amount beside a running seam, and the cross that cancels.
fn working(job: &JobInfo, folder: &str, cx: &App) -> AnyElement {
    let t = tokens(cx);
    let (_, amount) = amount(job);
    let id: JobId = job.id;
    let cancel = job.can_cancel.then(|| {
        own_click(
            IconButton::new(
                SharedString::from(format!("cancel-{id}")),
                IconName::X,
                format!("Cancel work on {folder}"),
            )
            .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.cancel_job(id))),
        )
    });
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap(dp(14.0))
        .min_w_0()
        .children(amount.map(|amount| div().truncate().text_support().text_color(t.fg_muted).child(amount)))
        .children(cancel)
        .into_any_element()
}

/// The one button of a row.
fn button(
    id: CollectionId,
    action: Action,
    item: &LibraryItem,
    update: Option<&InterruptedUpdate>,
    cx: &App,
) -> AnyElement {
    let key = |what: &str| SharedString::from(format!("{what}-{id}"));
    let button: Button = match action {
        Action::Get { build, label, name } => {
            let full = SharedString::from(name.clone());
            let short = label != name;
            get_button(key("get"), label, cx)
                .accessibility_label(name)
                .when(short, |button| button.tooltip(full))
                .on_click(move |_, window, cx| {
                    nav::open_dialog(Dialog::Preview(UpdateSource::Version { item: id, build }), window, cx)
                })
        }
        Action::Recover => {
            let transaction = update.map(|update| update.id);
            let label = update.map_or("Resume or restore…", way_in);
            neutral_button(key("recover"), label).on_click(move |_, window, cx| match transaction {
                Some(transaction) => nav::open_dialog(Dialog::Recovery(transaction), window, cx),
                None => nav::open_folder(id, window, cx),
            })
        }
        Action::Find => {
            let item = item.clone();
            neutral_button(key("find"), "Find folder…").on_click(move |_, window, cx| locate(&item, window, cx))
        }
    };
    own_click(button).into_any_element()
}

/// An interrupted update of a folder that is not in UDM.
fn orphan(update: &InterruptedUpdate, room: &Room, height: f32, cx: &App) -> impl IntoElement + use<> {
    let t = tokens(cx);
    let id = update.id;
    let name = format!("{}, Update interrupted", update.item_name);
    let open = move |window: &mut Window, cx: &mut App| nav::open_dialog(Dialog::Recovery(id), window, cx);
    let second = div()
        .flex()
        .items_center()
        .gap(dp(8.0))
        .mt(dp(3.0))
        .text_support()
        .text_color(t.fg_muted)
        .child(dot(t.warning))
        .child("Update interrupted");
    frame("interrupted", room, height, name, cx)
        .on_click(move |_, window, cx| open(window, cx))
        .child(Tile::new(IconName::Folder, room))
        .child(
            words(room).flex_1().child(div().truncate().text_item_name().child(update.item_name.clone())).child(second),
        )
        .child(own_click(neutral_button("recover", way_in(update)).on_click(move |_, window, cx| open(window, cx))))
        .test_support()
}

/// Home before there is a folder: the three ways to begin.
pub fn nothing_yet(room: &Room, cx: &App) -> Div {
    let t = tokens(cx);
    let start = |id: &'static str,
                 glyph: IconName,
                 name: &'static str,
                 line: &'static str,
                 keys: &'static str,
                 open: fn(&mut Window, &mut App)| {
        frame(id, room, if room.tight() { 80.0 } else { HIGHEST }, format!("{name}, {line}"), cx)
            .focusable()
            .tab_stop(true)
            .on_click(move |_, window, cx| open(window, cx))
            .child(Tile::new(glyph, room))
            .child(
                words(room)
                    .flex_1()
                    .child(div().text_item_name().child(name))
                    .child(div().mt(dp(3.0)).text_support().text_color(t.fg_muted).child(line)),
            )
            .child(key_hint(keys, &t))
            .test_support()
    };
    div()
        .flex()
        .flex_col()
        .gap(dp(12.0))
        .child(div().pb(dp(8.0)).text_headline().child("What do you want to do?"))
        .child(start(
            "start-add",
            IconName::FolderPlus,
            "Add a folder",
            "Keep its versions and go back to them",
            "Ctrl+D",
            |window, cx| nav::open_dialog(Dialog::AddFolder { path: None }, window, cx),
        ))
        .child(start(
            "start-apply",
            IconName::PackageOpen,
            "Apply a patch",
            "Update a folder with a file",
            "Ctrl+O",
            |window, cx| nav::apply_patch(None, window, cx),
        ))
        .child(start(
            "start-create",
            IconName::FilePlusCorner,
            "Create a patch",
            "From two folders on this PC",
            "Ctrl+N",
            |window, cx| nav::new_patch(PatchSides::default(), window, cx),
        ))
        .child(div().pt(dp(8.0)).text_color(t.fg_muted).child("Or drop a folder or a patch anywhere."))
}
