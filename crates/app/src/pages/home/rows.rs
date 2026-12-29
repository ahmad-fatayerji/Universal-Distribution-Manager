//! The rows of Home: one large button to a folder's page, and what there is to
//! see and do without going there.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    Backend, CollectionId, IncomingOffer, InterruptedUpdate, ItemStatus, JobId, JobInfo, JobKind, JobState,
    LibraryItem, PeerRef, UpdateSource, VersionInfo, format,
};

use super::model::{self, Action, Said, Who, World};
use super::{HomePage, Line};
use crate::flows::add_folder::stop_adding;
use crate::flows::recovery::way_in;
use crate::nav::{self, Dialog, PatchSides};
use crate::pages::actions::{is_single_file, locate};
use crate::store::{Loaded, StoreEvent, perform};
use crate::theme::{TITLE_BAR, TextRole as _, dp, tokens};
use crate::ui::chain::{Version, VersionChain, chain_with};
use crate::ui::folder::{own_click, travel};
use crate::ui::person::Disc;
use crate::ui::room::{Room, Step};
use crate::ui::seam::SmallSeam;
use crate::ui::{IconButton, Tile, dot, get_button, key_hint, neutral_button, phase_amounts};

/// Rows are no higher than this, however much room there is.
const HIGHEST: f32 = 96.0;
/// The buttons at the lower edge, and the space between them and the last row.
const LOWER: f32 = 36.0;
const ABOVE_LOWER: f32 = 18.0;
/// The size of the text of a page.
const BODY: f32 = 15.0;
/// The disc of a person with the space to the name, the space to the button, and
/// what a button has around its words.
const DISC: f32 = 26.0;
const BESIDE: f32 = 16.0;
const AROUND: f32 = 34.0;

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

/// A row of a folder, here or not, before it is drawn.
struct Row {
    id: CollectionId,
    name: SharedString,
    tile: Tile,
    said: Said,
    size: u64,
    tooltip: SharedString,
    middle: AnyElement,
    /// The middle is a running seam, which is worth more than the size.
    sewn: bool,
    right: Option<AnyElement>,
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

    /// The launcher of a changed folder, if it says that it has updated it. Only
    /// asked for folders that a launcher has and that are changed.
    fn updated_by(&mut self, item: &LibraryItem, cx: &mut Context<Self>) -> Option<String> {
        if item.status != ItemStatus::ChangedLocally || item.origin.is_none() {
            return None;
        }
        let id = item.id;
        let (loaded, _) = self.updaters.entry(id).or_insert_with(|| {
            let load =
                move |backend: &dyn Backend| Ok(backend.item(id)?.changes.and_then(|changes| changes.updated_by));
            let loaded = Loaded::new(cx, load, move |event| {
                matches!(event, StoreEvent::Library) || matches!(event, StoreEvent::Item(changed) if *changed == id)
            });
            let watch = cx.observe(&loaded, |_, _, cx| cx.notify());
            (loaded, watch)
        });
        loaded.read(cx).ready().cloned().flatten()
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
                let row = self.folder(&item, &room, window, cx);
                self.draw(row, &room, height, cx).into_any_element()
            }
            Line::Offered(at) => {
                let row = offered(&self.offered[at], &room, window, cx);
                self.draw(row, &room, height, cx).into_any_element()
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

    /// A folder of the library.
    fn folder(&mut self, item: &LibraryItem, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let id = item.id;
        let versions = self.versions_of(id, cx);
        let updated_by = self.updated_by(item, cx);
        let (job, people, seen) = {
            let store = crate::app::store(cx).read(cx);
            let job = item.active_job.and_then(|job| store.job(job)).filter(|job| job.state.is_active());
            (job.cloned(), store.is_social().then(|| store.people()), store.seen().to_vec())
        };
        let world =
            World { versions: &versions, people: people.as_deref(), seen: &seen, updated_by: updated_by.as_deref() };
        let mut said = model::said(item, job.as_ref(), &world);
        let comparing = self.asked.contains_key(&id);
        if comparing {
            // Nothing is changed yet, whatever the folder is.
            said = Said::comparing();
        }
        let own = job.as_ref().filter(|job| job.kind != JobKind::Upload || said.who.is_none());
        let seam = |amount: Option<f32>, name: &str| {
            let id = SharedString::from(format!("row-seam-{id}"));
            SmallSeam::new(id, amount, name.to_string()).tight(room.tight()).into_any_element()
        };
        let (middle, sewn) = match (&said.who, own) {
            _ if comparing => (seam(None, &said.second), true),
            (Some(Who::Gets(_, done, total)), _) => {
                let done = if *total == 0 { None } else { Some((*done as f64 / *total as f64) as f32) };
                (seam(done, &said.second), true)
            }
            (_, Some(job)) => (seam(amount(job).0, &said.second), true),
            _ => (VersionChain(chain_with(&versions, said.next)).into_any_element(), false),
        };
        let right = match own {
            _ if comparing => {
                let stop = cx.listener(move |home, _: &ClickEvent, _, cx| {
                    home.asked.remove(&id);
                    cx.notify();
                });
                Some(working(None, Some(cross(id, &item.name).on_click(stop)), cx))
            }
            Some(job) => {
                let work: JobId = job.id;
                let stop = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    perform(window, cx, None, move |backend| crate::pages::actions::cancel_job(backend, work));
                };
                // A folder that is being read for the first time is not one yet:
                // stopping it forgets it. Its files were only read.
                let new = item.status == ItemStatus::Preparing && item.version.is_none() && job.kind == JobKind::Scan;
                let cancel = job.can_cancel.then(|| match new {
                    true => {
                        let key = SharedString::from(format!("cancel-{id}"));
                        IconButton::new(key, IconName::X, format!("Stop adding {}", item.name)).on_click(
                            move |_, window, cx| {
                                perform(window, cx, Some("Stopped. Nothing was changed"), move |backend| {
                                    stop_adding(backend, id, Some(work))
                                });
                            },
                        )
                    }
                    false => cross(id, &item.name).on_click(stop),
                });
                Some(working(amount(job).1, cancel, cx))
            }
            None => {
                let transaction = self.interrupted.iter().find(|update| update.item == Some(id)).cloned();
                let page = cx.weak_entity();
                let get = move |source: UpdateSource, window: &mut Window, cx: &mut App| {
                    let _ = page.update(cx, |home, cx| home.get(id, source, window, cx));
                };
                right_side(said.who.as_ref(), said.action.clone(), room, window, cx, |action| {
                    button(action, item, transaction.as_ref(), get, cx)
                })
            }
        };
        let size = format::bytes(item.size);
        Row {
            id,
            name: item.name.clone().into(),
            tile: Tile::new(if is_single_file(item) { IconName::File } else { IconName::Folder }, room),
            said,
            size: item.size,
            tooltip: format!("{} · {size}", item.path.display()).into(),
            middle,
            sewn,
            right,
        }
    }

    fn draw(&self, row: Row, room: &Room, height: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Row { id, name, tile, said, size, tooltip, middle, sewn, right } = row;
        let t = tokens(cx);
        let tight = room.tight();
        let size = if size == 0 { String::new() } else { format::bytes(size) };
        let spoken = [name.as_ref(), &said.second, &size];
        let spoken = spoken.into_iter().filter(|part| !part.is_empty()).collect::<Vec<&str>>().join(", ");
        let second = div()
            .flex()
            .items_center()
            .gap(dp(8.0))
            .mt(dp(3.0))
            .text_support()
            .text_color(t.fg_muted)
            .children(said.urgent.then(|| dot(t.warning)))
            .child(div().min_w_0().truncate().child(said.second.clone()));
        // With very little room the name needs it more than the chain, or while
        // work runs, than the size.
        let small = room.step == Step::Small;
        let middle = (!small || sewn).then_some(middle);
        let size = (!small || !sewn).then_some(size);
        let coming = self.homecoming.as_ref().is_some_and(|coming| coming.id == id);
        let (rows, names) = (self.rows.clone(), self.rows.clone());
        let (chain_width, size_width) = if tight { (130.0, 56.0) } else { (160.0, 64.0) };
        frame(SharedString::from(format!("folder-{id}")), room, height, spoken, cx)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_click(cx.listener(move |home, _, window, cx| home.open(id, window, cx)))
            .relative()
            .child(travel::measure(move |bounds| rows.borrow_mut().entry(id).or_default().row = bounds.dilate(px(1.0))))
            .child(tile)
            .child(
                words(room)
                    .flex_grow(if tight { 1.0 } else { 1.15 })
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
                            .child(div().truncate().text_item_name().child(name)),
                    )
                    .child(second),
            )
            .children(middle.map(|middle| div().flex_none().w(dp(chain_width)).overflow_hidden().child(middle)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .flex_none()
                    .when(!small, |right| right.min_w(dp(right_width(room))))
                    .when(!tight, |right| right.flex_grow(1.0).flex_basis(px(0.0)))
                    .children(right),
            )
            .children(
                size.map(|size| div().flex_none().w(dp(size_width)).text_right().text_color(t.fg_muted).child(size)),
            )
            .test_support()
    }
}

/// A folder that somebody offers and that is not here.
fn offered(offer: &IncomingOffer, room: &Room, window: &mut Window, cx: &App) -> Row {
    let said = model::said_of_offer(offer);
    let right = right_side(said.who.as_ref(), said.action.clone(), room, window, cx, |action| match action {
        Action::Choose { item, label, name } => choose_button(item, label, name, cx),
        _ => Empty.into_any_element(),
    });
    Row {
        id: offer.item,
        name: offer.name.clone().into(),
        tile: Tile::new(IconName::CloudDownload, room).absent(),
        said,
        size: offer.version.full_size,
        tooltip: format!("{} offers it", offer.from.name).into(),
        middle: VersionChain(vec![Version::Away]).into_any_element(),
        sewn: false,
        right,
    }
}

/// The least room for the button and the person of a row.
fn right_width(room: &Room) -> f32 {
    if room.tight() { 246.0 } else { 260.0 }
}

/// How wide a text of the page is, in design pixels.
fn text_width(text: &str, window: &Window) -> f32 {
    let one = dp(1.0).to_pixels(window.rem_size());
    let style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: Font { weight: FontWeight::MEDIUM, ..style.font() },
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(text.to_string().into(), one * BODY, &[run], None).width / one
}

/// Who has the version or is getting it, and the button. Where both do not fit the
/// name goes first, and then the button says *Get it*.
fn right_side(
    who: Option<&Who>,
    action: Option<Action>,
    room: &Room,
    window: &Window,
    cx: &App,
    button: impl FnOnce(Action) -> AnyElement,
) -> Option<AnyElement> {
    let t = tokens(cx);
    let people = crate::app::store(cx).read(cx).people();
    let said = |peer: &PeerRef, words: Option<String>| {
        let words = words.map(|words| div().min_w_0().truncate().child(words));
        let row = div().flex().min_w_0().items_center().gap(dp(8.0)).text_color(t.fg_muted);
        row.child(Disc::of(peer, &people)).children(words)
    };
    let (peer, action) = match (who, action) {
        (Some(Who::Gets(peer, done, total)), _) => {
            let words = (*total > 0).then(|| format::amount(*done, *total));
            return Some(said(peer, words).into_any_element());
        }
        (Some(Who::Offline(peer)), _) => {
            return Some(said(peer, Some(format!("{} is offline", peer.name))).into_any_element());
        }
        (Some(Who::Has(peer)), Some(action)) => (peer, action),
        (_, action) => return action.map(button),
    };
    let left = right_width(room) - DISC - BESIDE;
    let wide = |action: &Action| text_width(action.label(), window) + AROUND;
    let named = wide(&action) + 8.0 + text_width(&peer.name, window) <= left;
    let action = if wide(&action) <= left { action } else { action.short() };
    let mark = said(peer, named.then(|| peer.name.clone()));
    let row = div().flex().min_w_0().items_center().gap(dp(BESIDE)).child(mark);
    Some(row.child(button(action.from(&peer.name))).into_any_element())
}

/// The amount beside a running seam, and the cross that cancels.
fn working(amount: Option<String>, cancel: Option<IconButton>, cx: &App) -> AnyElement {
    let t = tokens(cx);
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap(dp(14.0))
        .min_w_0()
        .children(amount.map(|amount| div().truncate().text_support().text_color(t.fg_muted).child(amount)))
        .children(cancel.map(own_click))
        .into_any_element()
}

fn cross(id: CollectionId, folder: &str) -> IconButton {
    let key = SharedString::from(format!("cancel-{id}"));
    IconButton::new(key, IconName::X, format!("Cancel work on {folder}"))
}

/// *Get …*, where the page of that folder says first where it goes.
fn choose_button(item: CollectionId, label: String, name: String, cx: &App) -> AnyElement {
    let key = SharedString::from(format!("choose-{item}"));
    let button = get_button(key, label, cx).accessibility_label(name.clone()).tooltip(name);
    own_click(button.on_click(move |_, window, cx| nav::open_folder(item, window, cx))).into_any_element()
}

/// The one button of a row.
fn button(
    action: Action,
    item: &LibraryItem,
    update: Option<&InterruptedUpdate>,
    get: impl Fn(UpdateSource, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let id = item.id;
    let key = |what: &str| SharedString::from(format!("{what}-{id}"));
    let button: Button = match action {
        Action::Get { source, label, name } => {
            let (full, short) = (SharedString::from(name.clone()), !name.starts_with(&label));
            get_button(key("get"), label, cx)
                .accessibility_label(name)
                .when(short, |button| button.tooltip(full))
                .on_click(move |_, window, cx| get(source.clone(), window, cx))
        }
        Action::Choose { item, label, name } => return choose_button(item, label, name, cx),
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

/// How many rows as high as those of folders the ways to begin take, with their
/// title and the line below them.
pub const BEGINNING: usize = 4;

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
