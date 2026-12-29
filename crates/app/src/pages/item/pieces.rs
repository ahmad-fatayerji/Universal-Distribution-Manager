//! The folder of *Versions*: the installed version in the old piece and the one
//! that could come next in the new one, and everything that is done with them.
//! Which of several situations speaks, and which version stands where, is in the
//! table of `docs/design/MASTER.md`.

mod installed;
mod launcher;
mod next;
#[cfg(test)]
mod tests;
mod work;

use std::sync::Arc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    BuildId, CopyState, InterruptedUpdate, ItemDetail, ItemStatus, JobInfo, JobKind, JobState, LibraryItem,
    RecoveryAction, TransactionId, VersionInfo,
};

pub(super) use self::next::{beside_words, get_label, next_version, refuse_button};
pub(crate) use self::next::{is_for, verbs};
pub(super) use self::work::Work;
pub(crate) use self::work::{Doing, is_change};
use super::versions::date_line;
use super::{Below, ItemPage, Surface, faint_logo, words};
use crate::nav::{self, PatchSides};
use crate::pages::actions::{cancel_job, locate, remove_from_library};
use crate::store::{People, perform};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::lines::{Caption, said, version_name};
use crate::ui::folder::{FolderSurface, Lines, Piece, Pose};
use crate::ui::room::Room;
use crate::ui::seam::{SeamState, SmallSeam};
use crate::ui::{big, dot, main_button, neutral_button, progress_line};

/// What every situation is told with.
struct Scene<'a> {
    item: &'a LibraryItem,
    data: &'a ItemDetail,
    installed: Option<&'a VersionInfo>,
    people: Arc<People>,
    /// There is somebody to say something about.
    social: bool,
    room: Room,
    page: WeakEntity<ItemPage>,
}

impl<'a> Scene<'a> {
    fn version(&self, build: BuildId) -> Option<&'a VersionInfo> {
        self.data.versions.iter().find(|version| version.build == build)
    }

    fn date(&self, version: &VersionInfo, cx: &App) -> Div {
        muted(date_line(version, &self.data.versions), cx)
    }

    /// The versions that stand in the folder, which the list leaves out.
    fn shown(&self, other: Option<&VersionInfo>) -> Vec<BuildId> {
        self.installed.into_iter().chain(other).map(|version| version.build).collect()
    }

    /// The installed version below that label.
    fn installed_lines(&self, label: impl Into<Caption>, cx: &App) -> Lines {
        match self.installed {
            Some(version) => Lines::new(label, named(version, &self.room, &self.page, cx)).date(self.date(version, cx)),
            None => {
                let empty = words::is_still_empty(self.data);
                let name = if empty { "Nothing downloaded yet" } else { "Unknown version" };
                Lines::new(label, plain_name(name, &self.room, cx, true))
            }
        }
    }

    /// The folder in one piece.
    fn one(&self, lines: Lines, work: &'static str) -> Folded {
        Folded {
            old: Piece::lines(lines),
            new: None,
            seam: SeamState::None,
            apart: false,
            shown: self.shown(None),
            work: work.into(),
        }
    }
}

/// What stands in the folder.
struct Folded {
    old: Piece,
    new: Option<Piece>,
    seam: SeamState,
    apart: bool,
    /// The builds that stand in the folder, which the list leaves out.
    shown: Vec<BuildId>,
    /// What the seam says to a screen reader.
    work: SharedString,
}

/// The name of a version, as a button that opens what is known about it.
fn named(version: &VersionInfo, room: &Room, page: &WeakEntity<ItemPage>, cx: &App) -> AnyElement {
    named_as(version, version.title().to_string(), room, page, cx)
}

/// The same for a version that is called something else here.
fn named_as(version: &VersionInfo, title: String, room: &Room, page: &WeakEntity<ItemPage>, cx: &App) -> AnyElement {
    let t = tokens(cx);
    let build = version.build;
    let unknown = version.title.is_none();
    let name = version_name(title.clone(), room).w_full().truncate().when(unknown, |name| name.text_color(t.fg_muted));
    let page = page.clone();
    let id = if version.is_current { "details-installed" } else { "details-next" };
    let (hover, ring) = (t.hover, t.focus_ring_inside());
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

/// A line of muted text.
fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_color(tokens(cx).fg_muted).child(said(text))
}

/// The name of a version that is only named.
fn plain_name(text: impl Into<SharedString>, room: &Room, cx: &App, quiet: bool) -> Div {
    let t = tokens(cx);
    version_name(text, room).truncate().when(quiet, |name| name.text_color(t.fg_muted))
}

/// A label with a dot, for what needs attention.
fn warned(text: &'static str, cx: &App) -> Div {
    let t = tokens(cx);
    div().flex().items_center().gap(dp(10.0)).child(dot(t.warning)).child(said(text))
}

/// The running work of a folder that has no large seam: its seam, the step, and
/// the cross that cancels where no button does.
fn small_work(job: &JobInfo, id: &'static str, cross: bool, cx: &App) -> Div {
    let t = tokens(cx);
    let amount = match &job.state {
        JobState::Running(live) | JobState::Paused(live) => live.overall,
        _ => None,
    };
    let words = progress_line(job);
    let cancel = (cross && job.can_cancel).then(|| {
        let job = job.id;
        crate::ui::IconButton::new("cancel-work", IconName::X, "Cancel this task")
            .small()
            .on_click(move |_, window, cx| perform(window, cx, None, move |b| cancel_job(b, job)))
    });
    div()
        .flex()
        .items_center()
        .gap(dp(14.0))
        .child(SmallSeam::new(id, amount, words.clone()))
        .child(div().min_w_0().truncate().text_support().text_color(t.fg_muted).child(words))
        .children(cancel)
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
            Some((versions, _)) if self.tab == nav::ItemTab::Versions => {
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
    ) -> (Surface, Option<Below>) {
        let Some(data) = self.detail.read(cx).ready().cloned() else {
            let waiting = super::waiting("versions-error", &self.detail, cx);
            let surface = move |room: Room| {
                let body = div().size_full().flex().flex_col().justify_center().px(dp(room.pad)).children(waiting);
                FolderSurface::new("folder", room).whole(body)
            };
            return (Box::new(surface), None);
        };
        let (job, people, social) = {
            let store = crate::app::store(cx).read(cx);
            let job = item.active_job.and_then(|job| store.job(job)).filter(|job| job.state.is_active());
            (job.cloned(), store.people(), store.is_social())
        };
        let installed = data.versions.iter().find(|version| version.is_current);
        let page = cx.weak_entity();
        let scene = Scene { item, data: &data, installed, people, social, room: *room, page };
        let Folded { old, new, seam, apart, shown, work } = self.folded(&scene, job.as_ref(), cx);
        let line = self.line_below(&data, job.as_ref(), room, cx);
        let below =
            self.versions.as_ref().and_then(|(versions, _)| super::versions::below(versions, shown, line, room, cx));
        let logo = new.is_none().then(|| faint_logo(cx));
        // A folder in one piece holds the lines of the old one.
        let (pieces, alone) = match new {
            Some(new) => (Some((old, new)), None),
            None => (None, old.into_alone(room, cx)),
        };
        let surface = move |room: Room| {
            let surface = FolderSurface::new("folder", room).work(work);
            match pieces {
                Some((old, new)) => {
                    let surface = surface.pieces(old, new).seam(seam).apart(apart);
                    // Both ways on stand at the left then, and hardly anything at the right.
                    if seam == SeamState::Stopped { surface.pose(Pose::Steep { at: 0.6 }) } else { surface }
                }
                None => surface.whole(div().size_full().relative().children(logo).children(alone)),
            }
        };
        (Box::new(surface), below)
    }

    /// A patch being made, a check, a version file being saved.
    fn line_below(&self, data: &ItemDetail, job: Option<&JobInfo>, room: &Room, cx: &App) -> Option<AnyElement> {
        let item = data.item.id;
        let store = crate::app::store(cx);
        let jobs = store.read(cx).jobs().ready().map_or(&[][..], Vec::as_slice);
        let other = jobs.iter().find(|job| {
            job.collection == Some(item)
                && job.state.is_active()
                && matches!(job.kind, JobKind::CreatePatch | JobKind::Check | JobKind::Export | JobKind::KeepCopy)
        });
        // The first reading stands in the folder itself.
        let again = job.filter(|job| job.kind == JobKind::Scan && data.item.status != ItemStatus::Preparing);
        let other = other.or(again)?;
        let label = match other.kind {
            JobKind::CreatePatch => "Creating the patch",
            JobKind::Export => "Saving a version file",
            JobKind::Scan => "Reading files",
            _ => "Checking files",
        };
        let label: SharedString = match (other.kind, &data.item.version) {
            (JobKind::KeepCopy, version) => {
                // It waits while something is in the way, which the folder says.
                let doing = match data.copy {
                    CopyState::Behind { .. } => "Waiting to copy",
                    _ => "Copying",
                };
                let what = version.as_ref().and_then(|version| version.title.as_deref());
                format!("{doing} {}", what.unwrap_or("the files")).into()
            }
            _ => label.into(),
        };
        let line = div()
            .id("below-line")
            .flex()
            .items_center()
            .gap(dp(20.0))
            .h(dp(LINE_BELOW))
            .pl(dp(room.text))
            .pr(dp(room.pad))
            .rounded(px(14.0))
            .child(div().flex_none().text_item_name().child(said(label)))
            .child(small_work(other, "below-seam", true, cx).min_w_0());
        if other.kind != JobKind::CreatePatch {
            return Some(line.into_any_element());
        }
        let hover = tokens(cx).hover;
        let ring = tokens(cx).focus_ring_inside();
        let line = line
            .role(Role::Button)
            .aria_label("Show the patch being made")
            .tab_index(0)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .focus_visible(move |s| s.shadow(ring))
            // The page that makes it is the one of the folder opened last.
            .on_click(|_, window, cx| nav::new_patch(PatchSides::default(), window, cx))
            .test_support();
        Some(line.into_any_element())
    }

    /// Of several situations the most urgent one speaks.
    fn folded(&mut self, scene: &Scene, job: Option<&JobInfo>, cx: &mut Context<Self>) -> Folded {
        match &scene.item.status {
            ItemStatus::NeedsRecovery => return self.interrupted(scene, job, cx),
            ItemStatus::Missing => {
                let item = scene.item.clone();
                let find = big(main_button("find-folder", "Find folder…"))
                    .on_click(move |_, window, cx| locate(&item, window, cx));
                let lines = scene
                    .installed_lines(warned("Folder not found", cx), cx)
                    .note_plain("Was it moved, or is its drive disconnected?")
                    .action([find.into_any_element()]);
                return scene.one(lines, "");
            }
            // What is got into an empty folder prepares it as well.
            ItemStatus::Preparing if job.is_some_and(|job| job.kind == JobKind::Scan) => {
                let seam = job.map(|job| small_work(job, "reading-seam", true, cx).into_any_element());
                let name = plain_name(scene.item.name.clone(), &scene.room, cx, false);
                let lines = Lines::new("Reading the files for the first time", name).action(seam);
                return scene.one(lines, "");
            }
            // The first reading was cancelled, or it failed.
            ItemStatus::Preparing if scene.item.active_job.is_none() && scene.data.versions.is_empty() => {
                let id = scene.item.id;
                let read = big(main_button("read-files", "Read the files"))
                    .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.scan(id)));
                let name = plain_name(scene.item.name.clone(), &scene.room, cx, false);
                let lines = Lines::new("The files were not read yet", name).action([read.into_any_element()]);
                return scene.one(lines, "");
            }
            _ => {}
        }
        if let Some(job) = job.filter(|job| is_change(job.kind)) {
            return self.working(scene, job, cx);
        }
        if let Some(folded) = self.comparing(scene, cx) {
            return folded;
        }
        if let Some(folded) = self.not_done(scene, cx) {
            return folded;
        }
        if let Some(folded) = self.launcher_updated(scene, cx) {
            return folded;
        }
        if let Some(folded) = self.afterwards(scene, cx) {
            return folded;
        }
        let installed = self.installed(scene, cx);
        let offers = if scene.social { scene.people.incoming.as_slice() } else { &[] };
        let Some(next) = next_version(scene.item, &scene.data.versions, offers) else {
            return scene.one(installed, "");
        };
        let (new, apart) = self.available(scene, next, cx);
        Folded {
            old: Piece::lines(installed),
            new: Some(Piece::lines(new)),
            seam: SeamState::Rest,
            apart,
            shown: scene.shown((!next.elsewhere).then_some(next.version)),
            work: "".into(),
        }
    }

    /// An interrupted update: the two ways on, each only if it is possible.
    fn interrupted(&self, scene: &Scene, job: Option<&JobInfo>, cx: &mut Context<Self>) -> Folded {
        if let Some(job) = job {
            let what = match self.work.resolving {
                Some(RecoveryAction::Restore) => "Putting everything back",
                Some(RecoveryAction::Continue) => "Finishing the update",
                None => "Ending the interrupted update",
            };
            let seam = small_work(job, "recovery-seam", true, cx).into_any_element();
            return scene.one(scene.installed_lines(what, cx).action([seam]), what);
        }
        let store = crate::app::store(cx);
        let update = store.read(cx).interrupted().iter().find(|update| update.item == Some(scene.item.id)).cloned();
        let label = warned("Updating was interrupted", cx);
        let lines = scene.installed_lines(label, cx);
        let lines = match update {
            Some(update) => lines.note_plain(recovery_words(&update)).action(self.ways_on(scene, &update, cx)),
            None => lines,
        };
        Folded {
            old: Piece::lines(lines),
            new: Some(Piece::new(Empty).hollow(true)),
            seam: SeamState::Stopped,
            apart: false,
            shown: scene.shown(None),
            work: "Update interrupted".into(),
        }
    }

    fn ways_on(&self, scene: &Scene, update: &InterruptedUpdate, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let id = update.id;
        let restore = update.can_restore.then(|| {
            big(neutral_button("put-back", "Put everything back"))
                .on_click(cx.listener(move |page, _, window, cx| page.resolve(id, RecoveryAction::Restore, window, cx)))
        });
        let finish = update.can_continue.then(|| {
            big(main_button("finish-update", "Finish the update")).on_click(
                cx.listener(move |page, _, window, cx| page.resolve(id, RecoveryAction::Continue, window, cx)),
            )
        });
        let remove = (!update.can_restore && !update.can_continue).then(|| {
            let item = scene.item.clone();
            big(neutral_button("remove-item", "Remove from library…"))
                .on_click(move |_, window, cx| remove_from_library(&item, window, cx))
        });
        [restore, finish, remove].into_iter().flatten().map(IntoElement::into_any_element).collect()
    }

    fn resolve(&mut self, id: TransactionId, action: RecoveryAction, window: &mut Window, cx: &mut Context<Self>) {
        self.work.resolving = Some(action);
        perform(window, cx, None, move |backend| backend.resolve_interrupted(id, action));
        cx.notify();
    }
}

/// What the choice after an interrupted update means.
fn recovery_words(update: &InterruptedUpdate) -> &'static str {
    match (update.can_restore, update.can_continue) {
        (false, false) => {
            "UDM cannot read its own record of the update, so it can neither finish nor undo it. The files are left as \
             they are."
        }
        (false, true) => "It takes what the folder holds now as its version.",
        _ => "Nothing is lost.",
    }
}

/// The height of the line about other work.
pub(super) const LINE_BELOW: f32 = 44.0;
