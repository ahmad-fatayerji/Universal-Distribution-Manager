//! The folder of *Versions*: the installed version in the old piece and the one
//! that could come next in the new one, and everything that is done with them.
//! Which of several situations speaks, and which version stands where, is in the
//! table of `docs/design/MASTER.md`.

mod work;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    Availability, BuildId, IncomingOffer, IncomingState, ItemDetail, ItemStatus, JobInfo, JobKind, JobState,
    LibraryItem, OfferAnswer, Presence, RecoveryAction, Relationship, UpdateSource, VersionInfo, format, peer_names,
};

pub(super) use self::work::Work;
use super::versions::{date_line, files_here};
use super::words::{self, Damage};
use super::{ItemPage, faint_logo};
use crate::flows::recovery::way_in;
use crate::nav::{self, Dialog, ItemTab, Place};
use crate::pages::actions::{locate, record_changes};
use crate::panels::people::sharing_is_on;
use crate::store::{People, perform};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::lines::version_name;
use crate::ui::folder::{FolderSurface, Lines, Piece};
use crate::ui::person::{Disc, person_label};
use crate::ui::room::Room;
use crate::ui::seam::{SeamState, SmallSeam};
use crate::ui::{ButtonExt as _, big, dot, main_button, neutral_button, progress_line, quiet_button};

/// A version with a longer title gets *Get it* on its button.
const BUTTON_NAME: usize = 24;

/// Which version stands in the new piece, and the offer it came with: the newest
/// one that somebody offers and that is not older; else another one that can be
/// got and is not older; else the newest one that is known to be newer and
/// complete here.
pub(super) fn next_version<'a>(
    versions: &'a [VersionInfo],
    offers: &[&'a IncomingOffer],
) -> Option<(&'a VersionInfo, Option<&'a IncomingOffer>)> {
    let fits = |version: &VersionInfo| !version.is_current && !matches!(version.relationship, Relationship::Older(_));
    let newest = |found: &mut dyn Iterator<Item = &'a VersionInfo>| {
        found.max_by_key(|version| version.dates.released.as_ref().map(|date| date.value.to_unix()))
    };
    let offered = offers.iter().copied().filter(|offer| offer.state != IncomingState::HasIt).find_map(|offer| {
        let version = versions.iter().find(|version| version.build == offer.version.build)?;
        fits(version).then_some((version, Some(offer)))
    });
    offered.or_else(|| {
        let fetch = newest(&mut versions.iter().filter(|v| fits(v) && v.availability == Availability::NeedsDownload));
        let here = || {
            newest(
                &mut versions
                    .iter()
                    .filter(|v| fits(v) && matches!(v.relationship, Relationship::Newer(_)) && files_here(v)),
            )
        };
        fetch.or_else(here).map(|version| (version, None))
    })
}

/// What can be said about the order, where it is not known.
fn order_sentence(relationship: Relationship) -> Option<&'static str> {
    match relationship {
        Relationship::Newer(_) | Relationship::Older(_) | Relationship::Same => None,
        Relationship::Divergent | Relationship::Alternative => Some("Neither one is newer."),
        Relationship::Unknown => Some("Which one is newer is not known."),
    }
}

fn get_label(version: &VersionInfo, verb: &str) -> String {
    match &version.title {
        Some(title) if title.chars().count() <= BUTTON_NAME => format!("{verb} {title}"),
        _ => format!("{verb} it"),
    }
}

/// How much getting it takes, and from whom where no offer says it.
fn price(version: &VersionInfo, offered: bool) -> String {
    let size = match (version.download_bytes, version.full_size) {
        (Some(0), _) => return "Nothing to download".into(),
        (Some(bytes), _) => format::bytes(bytes),
        (None, 0) => "Size not known yet".into(),
        (None, full) => format!("At most {}", format::bytes(full)),
    };
    match version.peers.as_slice() {
        peers if !offered && !peers.is_empty() => format!("{size} from {}", peer_names(peers)),
        _ => size,
    }
}

/// The name of a version, as a button that opens what is known about it.
fn named(version: &VersionInfo, room: &Room, page: &WeakEntity<ItemPage>, cx: &App) -> AnyElement {
    let t = tokens(cx);
    let build = version.build;
    let title = version.title().to_string();
    let unknown = version.title.is_none();
    let name = version_name(title.clone(), room).w_full().truncate().when(unknown, |name| name.text_color(t.fg_muted));
    let page = page.clone();
    let id = if version.is_current { "details-installed" } else { "details-next" };
    let (hover, ring) = (t.row_hover(), t.focus_ring_inside());
    // Not a button of the kit, which would give the name no width to fill.
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(format!("Details of {title}"))
        .tab_index(0)
        .w_full()
        .px(dp(8.0))
        .ml(dp(-8.0))
        .rounded(px(10.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .focus_visible(move |s| s.shadow(ring))
        .child(name)
        .on_click(move |_, _, cx| {
            let _ = page.update(cx, |page, cx| page.toggle_details(build, cx));
        })
        .test_support()
        .into_any_element()
}

/// A line of small muted text.
fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_color(tokens(cx).fg_muted).child(text.into())
}

/// The name of a version that is only named.
fn plain_name(text: impl Into<SharedString>, room: &Room, cx: &App, quiet: bool) -> Div {
    let t = tokens(cx);
    version_name(text, room).truncate().when(quiet, |name| name.text_color(t.fg_muted))
}

/// A label with a dot, for what needs attention.
fn warned(text: &'static str, cx: &App) -> Div {
    let t = tokens(cx);
    div().flex().items_center().gap(dp(10.0)).child(dot(t.warning)).child(text)
}

fn words_beside(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    muted(text, cx).into_any_element()
}

/// The running work of a folder that has no large seam: its seam, the step, and
/// the cross that cancels.
pub(super) fn small_work(job: &JobInfo, id: &'static str, cx: &App) -> Div {
    let t = tokens(cx);
    let amount = match &job.state {
        JobState::Running(live) | JobState::Paused(live) => live.overall,
        _ => None,
    };
    let words = progress_line(job);
    let cancel = job.can_cancel.then(|| {
        let job = job.id;
        crate::ui::IconButton::new("cancel-work", IconName::X, "Cancel this task")
            .small()
            .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.cancel_job(job)))
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(dp(14.0))
        .child(SmallSeam::new(id, amount, words.clone()))
        .child(div().text_support().text_color(t.fg_muted).child(words))
        .children(cancel)
}

struct Folded {
    old: Piece,
    new: Option<Piece>,
    seam: SeamState,
    apart: bool,
    /// The builds that stand in the folder, which the list leaves out.
    shown: Vec<BuildId>,
    work: SharedString,
}

impl ItemPage {
    /// Opens or closes the details of a version below the folder.
    pub(super) fn toggle_details(&mut self, build: BuildId, cx: &mut Context<Self>) {
        if let Some((versions, _)) = &self.versions {
            versions.update(cx, |versions, cx| versions.toggle(build, cx));
        }
    }

    pub(super) fn close_details(&mut self, cx: &mut Context<Self>) -> bool {
        match &self.versions {
            Some((versions, _)) if self.tab == ItemTab::Versions => {
                versions.update(cx, |versions, cx| versions.close_details(cx))
            }
            _ => false,
        }
    }

    /// The folder and what stands below it.
    pub(super) fn versions_page(
        &mut self,
        item: &LibraryItem,
        room: &Room,
        cx: &mut Context<Self>,
    ) -> (Box<dyn FnOnce(Room) -> FolderSurface>, Option<AnyElement>) {
        let data = self.detail.read(cx).ready().cloned();
        let Some(data) = data else {
            let waiting = super::waiting("versions-error", &self.detail, cx);
            let surface = move |room: Room| {
                let body = div().size_full().flex().flex_col().justify_center().px(dp(room.pad)).children(waiting);
                FolderSurface::new("folder", room).whole(body)
            };
            return (Box::new(surface), None);
        };
        let job = item.active_job.and_then(|job| crate::app::store(cx).read(cx).job(job).cloned());
        let job = job.filter(|job| job.state.is_active());
        if let Some(job) = &job {
            let installed = data.versions.iter().find(|version| version.is_current).map(|v| v.build);
            self.work.running(job.id, installed);
        }
        let folded = self.folded(item, &data, job.as_ref(), room, cx);
        let shown = folded.shown.clone();
        let below = self.versions.as_ref().and_then(|(versions, _)| {
            versions.update(cx, |versions, cx| versions.show_in_folder(shown, cx));
            let has = versions.read(cx).has_lines();
            let line = self.line_below(&data, job.as_ref(), cx);
            (has || line.is_some()).then(|| {
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(dp(12.0))
                    .children(line)
                    .child(div().flex_1().min_h_0().child(versions.clone()))
                    .into_any_element()
            })
        });
        let Folded { old, new, seam, apart, work, .. } = folded;
        let logo = new.is_none().then(|| faint_logo(cx));
        // A folder in one piece holds the lines of the old one.
        let (pieces, alone) = match new {
            Some(new) => (Some((old, new)), None),
            None => (None, old.into_alone(room, cx)),
        };
        let surface = move |room: Room| {
            let surface = FolderSurface::new("folder", room).work(work);
            match pieces {
                Some((old, new)) => surface.pieces(old, new).seam(seam).apart(apart),
                None => surface.whole(div().size_full().relative().children(logo).children(alone)),
            }
        };
        (Box::new(surface), below)
    }

    /// A patch being made, a check, a version file being saved.
    fn line_below(&self, data: &ItemDetail, job: Option<&JobInfo>, cx: &App) -> Option<AnyElement> {
        let item = data.item.id;
        let store = crate::app::store(cx);
        let jobs = store.read(cx).jobs().ready().map_or(&[][..], Vec::as_slice);
        let other = jobs.iter().find(|job| {
            job.collection == Some(item)
                && job.state.is_active()
                && matches!(job.kind, JobKind::CreatePatch | JobKind::Check | JobKind::Export)
        });
        let other = other.or_else(|| job.filter(|job| job.kind == JobKind::Scan && data.item.file_count > 0))?;
        let label = match other.kind {
            JobKind::CreatePatch => "Creating the patch",
            JobKind::Export => "Saving a version file",
            JobKind::Scan => "Reading files",
            _ => "Checking files",
        };
        let open = (other.kind == JobKind::CreatePatch).then(|| {
            neutral_button("show-patch", "Show").accessibility_label("Show the patch being made").on_click({
                let job = other.id;
                move |_, window, cx| nav::open_dialog(Dialog::Progress(job), window, cx)
            })
        });
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(dp(16.0))
                .pl(dp(Room::at(1120.0, 740.0).pad))
                .child(div().text_item_name().child(label))
                .child(small_work(other, "below-seam", cx))
                .children(open)
                .into_any_element(),
        )
    }

    fn folded(
        &mut self,
        item: &LibraryItem,
        data: &ItemDetail,
        job: Option<&JobInfo>,
        room: &Room,
        cx: &mut Context<Self>,
    ) -> Folded {
        let id = item.id;
        let page = cx.weak_entity();
        let installed = data.versions.iter().find(|version| version.is_current);
        let store = crate::app::store(cx);
        let people = store.read(cx).people();
        let social = store.read(cx).is_social();
        let all = &data.versions;
        let date = |version: &VersionInfo, cx: &App| muted(date_line(version, all), cx);
        let mut shown: Vec<BuildId> = installed.map(|version| version.build).into_iter().collect();

        let name_of = |version: Option<&VersionInfo>, cx: &App| match version {
            Some(version) => named(version, room, &page, cx),
            None if words::is_still_empty(data) => {
                plain_name("Nothing downloaded yet", room, cx, true).into_any_element()
            }
            None => plain_name("Unknown version", room, cx, true).into_any_element(),
        };
        let installed_lines = |label: AnyElement, cx: &App| {
            let lines = Lines::new(label, name_of(installed, cx));
            match installed {
                Some(version) => lines.date(date(version, cx)),
                None => lines,
            }
        };
        let one = |lines: Lines, shown: Vec<BuildId>, work: &'static str| Folded {
            old: Piece::lines(lines),
            new: None,
            seam: SeamState::None,
            apart: false,
            shown,
            work: work.into(),
        };
        let label = |text: &'static str| text.into_any_element();

        match &item.status {
            ItemStatus::NeedsRecovery => return self.interrupted(item, installed_lines, shown, cx),
            ItemStatus::Missing => {
                let item = item.clone();
                let find = big(main_button("find-folder", "Find folder…"))
                    .on_click(move |_, window, cx| locate(&item, window, cx));
                let lines = installed_lines(warned("Folder not found", cx).into_any_element(), cx)
                    .note_plain("Was it moved, or is its drive disconnected?")
                    .action([find.into_any_element()]);
                return one(lines, shown, "");
            }
            ItemStatus::Preparing => {
                let seam = job.map(|job| small_work(job, "reading-seam", cx).into_any_element());
                let lines = Lines::new("Reading the files for the first time", name_of(installed, cx)).action(seam);
                return one(lines, shown, "");
            }
            _ => {}
        }

        if let Some(job) = job.filter(|job| {
            matches!(
                job.kind,
                JobKind::Download | JobKind::SwitchVersion | JobKind::InstallPatch | JobKind::SwitchProfile
            )
        }) {
            return self.working(data, job, room, shown, cx);
        }

        if let Some(comparing) = self.work.comparing() {
            let next = all.iter().find(|version| version.build == comparing);
            let cancel = neutral_button("cancel-compare", "Cancel").on_click(cx.listener(|page, _, _, cx| {
                page.work.stop_comparing();
                cx.notify();
            }));
            let new = Lines::new("Comparing", name_of(next, cx))
                .date(muted("Your files are only read.", cx))
                .action([big(cancel).into_any_element()]);
            shown.extend(next.map(|version| version.build));
            let old = installed_lines(label("Installed"), cx);
            let apart = next.is_some_and(|version| version.availability == Availability::NeedsDownload);
            return Folded {
                old: Piece::lines(old),
                new: Some(Piece::lines(new)),
                seam: SeamState::Rest,
                apart,
                shown,
                work: "Comparing".into(),
            };
        }

        if let Some(done) = self.work.done()
            && let Some(before) = all.iter().find(|version| version.build == done && !version.is_current)
        {
            return self.done(data, before, installed_lines, room, shown, cx);
        }

        // The installed piece.
        let mut settles: Vec<AnyElement> = Vec::new();
        let mut note = None;
        let mut caption = label("Installed");
        let mut leads = false;
        let damage =
            Damage::of(store.read(cx).jobs().ready().into_iter().flatten().filter(|job| job.collection == Some(id)));
        let restore = move || {
            big(neutral_button("restore", "Restore…"))
                .accessibility_label("Restore files")
                .on_click(move |_, window, cx| {
                    nav::open_dialog(Dialog::Preview(UpdateSource::Restore { item: id }), window, cx)
                })
                .into_any_element()
        };
        if item.status == ItemStatus::ChangedLocally {
            leads = true;
            let launcher = item.origin.clone();
            caption = match &launcher {
                Some(launcher) => format!("Probably updated by {launcher}").into_any_element(),
                None => label("Installed, files changed"),
            };
            note = damage.as_ref().map(Damage::sentence);
            let record = item.clone();
            settles.push(
                big(main_button("record", "Keep as a new version"))
                    .on_click(move |_, window, cx| record_changes(&record, window, cx))
                    .into_any_element(),
            );
            if launcher.is_none() || installed.is_some_and(|version| version.kept_bytes > 0) {
                settles.push(restore());
            }
        } else if let Some(damage) = damage {
            caption = warned("Some files are different", cx).into_any_element();
            note = Some(damage.sentence());
            settles.push(restore());
        } else if let Some(text) = switched_off(data, self.packages.read(cx).ready()) {
            note = Some(text);
            settles.push(
                big(neutral_button("review-addons", "Review"))
                    .accessibility_label("Review add-ons")
                    .on_click(move |_, window, cx| nav::go(Place::Folder { id, tab: ItemTab::Profiles }, window, cx))
                    .into_any_element(),
            );
        }
        if settles.is_empty() {
            settles = share_button(item, installed, cx);
        }
        let mut old = installed_lines(caption, cx);
        if let Some(note) = &note {
            old = old.note_plain(note);
        }
        let old = old.action(settles);

        let offers: Vec<&IncomingOffer> = people.incoming.iter().filter(|offer| offer.item == id).collect();
        let next = next_version(all, if social { &offers } else { &[] });
        if let Some(failed) = self.work.failed() {
            let new = self.failed(failed, data, room, cx);
            return Folded {
                old: Piece::lines(old),
                new: Some(new),
                seam: SeamState::Rest,
                apart: true,
                shown,
                work: "".into(),
            };
        }
        let Some((version, offer)) = next else {
            return one(old, shown, "");
        };
        shown.push(version.build);
        let (new, apart) = self.available(item, version, offer, all, leads, &people, room, cx);
        Folded {
            old: Piece::lines(old),
            new: Some(Piece::lines(new)),
            seam: SeamState::Rest,
            apart,
            shown,
            work: "".into(),
        }
    }

    /// The new piece for a version that could be had.
    #[allow(clippy::too_many_arguments)]
    fn available(
        &self,
        item: &LibraryItem,
        version: &VersionInfo,
        offer: Option<&IncomingOffer>,
        all: &[VersionInfo],
        leads: bool,
        people: &People,
        room: &Room,
        cx: &mut Context<Self>,
    ) -> (Lines, bool) {
        let id = item.id;
        let build = version.build;
        let here = files_here(version);
        let offline = !here
            && match offer {
                Some(offer) => offer.from.presence == Presence::Offline,
                None => {
                    !version.peers.is_empty() && version.peers.iter().all(|peer| peer.presence == Presence::Offline)
                }
            };
        let turned_down = offer.is_some_and(|offer| offer.state == IncomingState::NotNow);
        let label = match offer {
            Some(offer) => {
                let words = if turned_down {
                    format!("Available from {}", offer.from.name)
                } else {
                    format!("{} offers", offer.from.name)
                };
                person_label(Disc::of(&offer.from, people), words).into_any_element()
            }
            None => "Available".into_any_element(),
        };
        let mut date = div().flex().flex_col().child(muted(date_line(version, all), cx));
        if let Some(order) = order_sentence(version.relationship) {
            date = date.child(muted(order, cx));
        }
        if offline {
            let who = offer.map(|offer| offer.from.name.clone()).unwrap_or_else(|| peer_names(&version.peers));
            date = date.child(muted(format!("{who} is offline. You can get it once both PCs have UDM open."), cx));
        }
        let mut lines = Lines::new(label, named(version, room, &cx.weak_entity(), cx)).date(date);
        if let Some(text) = offer.and_then(|offer| offer.text.as_deref()) {
            lines = lines.note(text);
        }

        let verb = if here { "Update to" } else { "Get" };
        let text = get_label(version, verb);
        let spoken = format!("{verb} {}", version.title());
        let get = (!offline && version.availability != Availability::Unavailable).then(|| {
            let button = match leads || turned_down {
                true => neutral_button("get-next", text),
                false => main_button("get-next", text),
            };
            big(button)
                .accessibility_label(spoken)
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.start(UpdateSource::Version { item: id, build }, window, cx);
                }))
                .into_any_element()
        });
        let not_now = offer.filter(|_| !turned_down && !offline).map(|offer| {
            let (offer_id, who) = (offer.id, offer.from.name.clone());
            quiet_button("not-now", None, "Not now", cx)
                .on_click(move |_, window, cx| {
                    let told = format!("{who} is told: not now. You can still get it here.");
                    perform(window, cx, None, move |b| b.answer_offer(offer_id, OfferAnswer::NotNow));
                    nav::report(told, window, cx);
                })
                .into_any_element()
        });
        let beside = match here {
            true => Some("On this PC".to_string()),
            false if offline => None,
            false => Some(price(version, offer.is_some())),
        };
        let beside = beside.map(|text| words_beside(text, cx));
        let lines = lines.action(get.into_iter().chain(not_now).chain(beside));
        (lines, !here)
    }

    /// An interrupted update: the two ways on.
    fn interrupted(
        &self,
        item: &LibraryItem,
        installed_lines: impl Fn(AnyElement, &App) -> Lines,
        shown: Vec<BuildId>,
        cx: &mut Context<Self>,
    ) -> Folded {
        let store = crate::app::store(cx);
        let update = store.read(cx).interrupted().iter().find(|update| update.item == Some(item.id)).cloned();
        let mut buttons: Vec<AnyElement> = Vec::new();
        let mut note = "Nothing is lost.".to_string();
        if let Some(update) = &update {
            let id = update.id;
            let resolve = move |action| {
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    perform(window, cx, None, move |b| b.resolve_interrupted(id, action));
                }
            };
            if update.can_restore {
                buttons.push(
                    big(neutral_button("put-back", "Put everything back"))
                        .on_click(resolve(RecoveryAction::Restore))
                        .into_any_element(),
                );
            }
            if update.can_continue {
                buttons.push(
                    big(main_button("finish-update", "Finish the update"))
                        .on_click(resolve(RecoveryAction::Continue))
                        .into_any_element(),
                );
            }
            if !update.can_restore && !update.can_continue {
                note = "UDM cannot read its own record of the update, so it can neither finish nor undo it.".into();
                buttons.push(
                    big(neutral_button("see-recovery", way_in(update)))
                        .on_click(move |_, window, cx| nav::open_dialog(Dialog::Recovery(id), window, cx))
                        .into_any_element(),
                );
            }
        }
        let caption = warned("Updating was interrupted", cx).into_any_element();
        let lines = installed_lines(caption, cx).note_plain(&note).action(buttons);
        Folded {
            old: Piece::lines(lines),
            new: Some(Piece::new(Empty)),
            seam: SeamState::Stopped,
            apart: false,
            shown,
            work: "Update interrupted".into(),
        }
    }
}

/// "Better Lighting was switched off by an update"
fn switched_off(data: &ItemDetail, packages: Option<&std::sync::Arc<Vec<udm_api::PackageInfo>>>) -> Option<String> {
    let packages = packages?;
    let off: Vec<&str> = data
        .profiles
        .iter()
        .filter(|profile| profile.is_active)
        .flat_map(|profile| &profile.packages)
        .filter(|entry| entry.switched_off_by_update)
        .filter_map(|entry| packages.iter().find(|p| p.id == entry.package))
        .map(|package| package.name.as_str())
        .collect();
    match off.as_slice() {
        [] => None,
        [one] => Some(format!("{one} was switched off by an update")),
        all => Some(format!("{} add-ons were switched off by an update", all.len())),
    }
}

/// *Share*, in the installed piece, while there is somebody to share with; else
/// the size of the folder.
fn share_button(item: &LibraryItem, installed: Option<&VersionInfo>, cx: &App) -> Vec<AnyElement> {
    let id = item.id;
    let off = installed.is_none() || !words::is_idle(&item.status);
    let button = sharing_is_on(cx).then(|| {
        big(neutral_button("share", "Share"))
            .accessibility_label("Share this folder")
            .off(off, &tokens(cx))
            .on_click(move |_, window, cx| nav::open_dialog(Dialog::Share { item: id, with: Vec::new() }, window, cx))
            .into_any_element()
    });
    // Alone, the line says how much the folder takes.
    let size = installed.map(|_| words_beside(format!("{} on this PC", format::bytes(item.size)), cx));
    button.or(size).into_iter().collect()
}
