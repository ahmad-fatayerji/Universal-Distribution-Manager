//! A folder's page: the tab with its name and commands, the folder, and *Versions*,
//! *Add-ons* or *Files* in it, each in its own module.

mod files;
mod header;
mod keep;
mod not_here;
mod own_files;
mod pieces;
mod profiles;
#[cfg(test)]
mod tests;
mod versions;
mod words;

pub(crate) use own_files::is_own_writing;
pub(crate) use pieces::{Doing, is_change, is_for, verbs};
pub(crate) use versions::{date_line, files_here, list_here, version_before};
#[cfg(test)]
pub(crate) use words::order_words;
pub(crate) use words::{day, source_words};

use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::InputState;
use gpui_kit::*;
use udm_api::{
    BuildId, CollectionId, FriendVersion, ItemDetail, JobInfo, JobKind, JobOutcome, JobState, LibraryItem, PackageInfo,
    UpdateSource,
};

use self::not_here::{Linked, NotHere};
use self::pieces::Work;
use self::profiles::ProfilesTab;
use self::versions::VersionsTab;
use crate::nav::{self, ItemTab};
use crate::store::{Loadable, Loaded, StoreEvent};
use crate::theme::dp;
use crate::ui::folder::FolderSurface;
use crate::ui::page::{Foot, PageFrame};
use crate::ui::room::Room;
use crate::ui::{ButtonExt as _, EmptyState, ErrorNotice, SkeletonRows, ghost_in_folder};

/// The item with its versions, profiles and sharing. Loaded once for the page
/// and shared by its parts; it reloads by itself when any of it changes. Behind an
/// `Arc`, so that drawing and sorting copy none of it.
type Detail = Entity<Loaded<Arc<ItemDetail>>>;

/// The stored add-ons, shared by the parts in the same way.
type Packages = Entity<Loaded<Arc<Vec<PackageInfo>>>>;

/// What stands below the folder, and how high it would like to be.
struct Below {
    content: AnyElement,
    height: f32,
}

/// What *Add-ons* and *Files* give the page in their `part`: what stands in the
/// folder, which scrolls by itself, and the foot while there is something to be done.
pub(crate) struct Part {
    pub body: AnyElement,
    pub foot: Option<Foot>,
}

/// What a tab shows instead of its content while its data is not there.
fn waiting<T: Send + 'static>(id: &'static str, data: &Entity<Loaded<T>>, cx: &App) -> Option<AnyElement> {
    match data.read(cx).value() {
        Loadable::Ready(_) => None,
        Loadable::Loading => Some(SkeletonRows::new(3).into_any_element()),
        Loadable::Failed(failure) => {
            let data = data.clone();
            let notice = ErrorNotice::new(id, failure.clone())
                .on_retry(move |_, cx| data.update(cx, |data, cx| data.reload(cx)));
            Some(notice.into_any_element())
        }
    }
}

/// Whether the library knows something newer about the item than its details.
fn is_outdated(detail: &LibraryItem, library: &LibraryItem) -> bool {
    detail.status != library.status
        || detail.version != library.version
        || detail.size != library.size
        || detail.path != library.path
        || detail.name != library.name
}

/// The folder for a room, which the frame decides.
type Surface = Box<dyn FnOnce(Room) -> FolderSurface>;

enum PartView {
    Addons(Entity<ProfilesTab>),
    Files(Entity<files::FilesTab>),
}

pub struct ItemPage {
    id: CollectionId,
    tab: ItemTab,
    detail: Detail,
    packages: Packages,
    /// Which versions friends have of this folder.
    friends: Entity<Loaded<Vec<FriendVersion>>>,
    /// Made when first shown, then kept, each with its own scroll position.
    versions: Option<(Entity<VersionsTab>, Subscription)>,
    addons: Option<(Entity<ProfilesTab>, Subscription)>,
    files: Option<(Entity<files::FilesTab>, Subscription)>,
    /// Of the control that chooses the part.
    parts: FocusHandle,
    /// The page itself, which has the focus while nothing on it has.
    resting: FocusHandle,
    scroll: ScrollHandle,
    /// The name field while the folder is being renamed.
    rename: Option<(Entity<InputState>, Subscription)>,
    /// An open file or folder picker.
    picking: Option<Task<()>>,
    /// Getting a version, going back and the like.
    work: Work,
    /// The folder is not in the library, but somebody offers it.
    not_here: Option<(Entity<NotHere>, [Subscription; 2])>,
    /// That a launcher updated the folder was already said, until that is settled.
    told_update: bool,
    /// What to get as soon as the library has the folder.
    wanted: Option<BuildId>,
    _subscriptions: [Subscription; 4],
}

impl ItemPage {
    pub fn new(id: CollectionId, tab: ItemTab, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let detail = Loaded::new(
            cx,
            move |backend| backend.item(id).map(Arc::new),
            move |event| match event {
                StoreEvent::Item(changed) => *changed == id,
                StoreEvent::Sharing => true,
                _ => false,
            },
        );
        let packages = Loaded::new(
            cx,
            move |backend| backend.packages(id).map(Arc::new),
            move |event| matches!(event, StoreEvent::Item(changed) if *changed == id),
        );
        let friends = Loaded::new(
            cx,
            move |backend| backend.friend_versions(id),
            move |event| match event {
                StoreEvent::Item(changed) => *changed == id,
                StoreEvent::Sharing | StoreEvent::People => true,
                _ => false,
            },
        );
        let _subscriptions = [
            cx.subscribe_in(&store, window, |page, store, event: &StoreEvent, window, cx| {
                match event {
                    StoreEvent::Job(job) => {
                        if store.read(cx).job(*job).is_some_and(|job| job.collection == Some(page.id)) {
                            cx.notify();
                        }
                        return;
                    }
                    StoreEvent::JobFinished(job) => {
                        page.work_ended(job, window, cx);
                        return cx.notify();
                    }
                    // What a check found, and what is shown of friends.
                    StoreEvent::Jobs | StoreEvent::People => {
                        page.follow_work(cx);
                        page.look_whether_here(window, cx);
                        return cx.notify();
                    }
                    StoreEvent::Settings => return cx.notify(),
                    StoreEvent::Library => page.look_whether_here(window, cx),
                    StoreEvent::Sharing => return page.look_whether_here(window, cx),
                    _ => return,
                }
                // Loaded again for another reason, e.g. "Try again". Changes of
                // other folders are no reason to read this one again.
                let detail = page.detail.read(cx);
                let outdated = match (detail.ready(), store.read(cx).item(page.id)) {
                    (Some(detail), Some(item)) => is_outdated(&detail.item, item),
                    (None, Some(_)) => detail.value().failure().is_some(),
                    (_, None) => false,
                };
                if outdated {
                    page.detail.update(cx, |detail, cx| detail.reload(cx));
                }
                cx.notify();
            }),
            cx.observe_in(&detail, window, |page, detail, window, cx| {
                if let Some(data) = detail.read(cx).ready() {
                    page.work.known(data);
                }
                page.tell_of_update(window, cx);
                cx.notify();
            }),
            cx.observe(&packages, |_, _, cx| cx.notify()),
            cx.observe(&friends, |_, _, cx| cx.notify()),
        ];
        let mut page = Self {
            id,
            tab,
            detail,
            packages,
            friends,
            versions: None,
            addons: None,
            files: None,
            parts: cx.focus_handle(),
            resting: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            rename: None,
            picking: None,
            work: Work::default(),
            not_here: None,
            told_update: false,
            wanted: None,
            _subscriptions,
        };
        page.look_whether_here(window, cx);
        page.show(tab, window, cx);
        page
    }

    /// Called by the shell, which decides which tab is open; see [`nav::go`].
    pub fn show(&mut self, tab: ItemTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        self.in_front(window, cx);
        let (id, detail, packages) = (self.id, self.detail.clone(), self.packages.clone());
        match tab {
            ItemTab::Versions if self.versions.is_none() => {
                let page = cx.weak_entity();
                let versions = cx.new(|cx| VersionsTab::new(id, detail, page, cx));
                let changed = cx.observe(&versions, |_, _, cx| cx.notify());
                self.versions = Some((versions, changed));
            }
            ItemTab::Profiles if self.addons.is_none() => {
                let scroll = self.scroll.clone();
                let addons = cx.new(|cx| ProfilesTab::new(id, detail, packages, scroll, cx));
                let changed = cx.observe(&addons, |_, _, cx| cx.notify());
                self.addons = Some((addons, changed));
            }
            ItemTab::Files if self.files.is_none() => {
                let files = cx.new(|cx| files::FilesTab::new(id, detail, window, cx));
                let changed = cx.observe(&files, |_, _, cx| cx.notify());
                self.files = Some((files, changed));
            }
            _ => {}
        }
        cx.notify();
    }

    /// The page is left: what was only told until now is gone.
    pub fn left(&mut self) {
        self.work.left();
        self.rename = None;
    }

    /// Whether the page shows that work itself, so that no toast has to.
    pub fn tells(&self, job: &JobInfo) -> bool {
        let recorded = matches!(job.state, JobState::Completed(JobOutcome::Scanned { changed: true, .. }));
        let here = is_change(job.kind) || job.kind == JobKind::KeepCopy || recorded;
        self.tab == ItemTab::Versions && job.collection == Some(self.id) && here
    }

    fn part_view(&self) -> Option<PartView> {
        match self.tab {
            ItemTab::Versions => None,
            ItemTab::Profiles => self.addons.as_ref().map(|(view, _)| PartView::Addons(view.clone())),
            ItemTab::Files => self.files.as_ref().map(|(view, _)| PartView::Files(view.clone())),
        }
    }

    /// A folder that is not in the library has a page if somebody offers it. Once it
    /// is, the page goes on with getting what was wanted.
    fn look_whether_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let store = store.read(cx);
        if store.item(self.id).is_some() {
            self.not_here = None;
            if let Some(build) = self.wanted.take() {
                self.start(UpdateSource::Version { item: self.id, build }, window, cx);
            }
            return;
        }
        let is_offered = store.people().incoming.iter().any(|offer| offer.item == self.id)
            || store.shared_items().iter().any(|shared| shared.collection == self.id);
        if self.not_here.is_none() && is_offered && store.library().ready().is_some() {
            let id = self.id;
            let page = cx.new(|cx| NotHere::new(id, window, cx));
            let linked = cx.subscribe_in(&page, window, |page, _, Linked(build), window, cx| {
                page.wanted = Some(*build);
                page.look_whether_here(window, cx);
            });
            let changed = cx.observe(&page, |_, _, cx| cx.notify());
            self.not_here = Some((page, [linked, changed]));
            cx.notify();
        }
    }

    /// The page of a folder that is not in the library, or not yet read.
    fn absent(&mut self, window: &mut Window, cx: &mut Context<Self>) -> PageFrame {
        if let Some((page, _)) = &self.not_here {
            let room = Room::of(window);
            return page.update(cx, |page, cx| page.page(&room, window, cx));
        }
        let store = crate::app::store(cx);
        let content = match store.read(cx).library() {
            Loadable::Loading => SkeletonRows::new(3).into_any_element(),
            Loadable::Failed(failure) => {
                let retry = store.clone();
                ErrorNotice::new("item-error", failure.clone())
                    .on_retry(move |_, cx| retry.update(cx, |store, cx| store.reload(cx)))
                    .into_any_element()
            }
            Loadable::Ready(_) => EmptyState::new(
                Icons::FolderSearch,
                "This folder is no longer in your library",
                "It was removed from the library. Its files were not touched.",
            )
            .action(Button::new("leave-folder").caption("Back").on_click(|_, window, cx| nav::back(window, cx)))
            .into_any_element(),
        };
        PageFrame::new("item", "Folder", move |room| {
            let body = div().size_full().flex().flex_col().justify_center().px(dp(room.pad)).child(content);
            FolderSurface::new("folder", room).whole(body)
        })
    }
}

impl Render for ItemPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(item) = crate::app::store(cx).read(cx).item(self.id).cloned() else {
            return self.absent(window, cx).focus(&self.resting).into_any_element();
        };
        let room = Room::of(window);
        let commands = self.commands(&item, &room, window, cx);
        let renaming = self.rename.is_some();
        let field = renaming.then(|| self.rename_field(cx));
        let id = self.id;
        let path = item.path.display().to_string();

        let (surface, below, foot): (Surface, Option<Below>, Option<Foot>) = match self.part_view() {
            None => {
                let (surface, below) = own_files::versions(self, &item, &room, cx);
                (surface, below, None)
            }
            Some(view) => {
                let part = match view {
                    PartView::Addons(view) => view.update(cx, |view, cx| view.part(&room, window, cx)),
                    PartView::Files(view) => view.update(cx, |view, cx| view.part(&room, window, cx)),
                };
                let (tab, body) = (self.tab, part.body);
                let surface =
                    move |room: Room| FolderSurface::new("folder", room).part(("part", tab as usize)).whole(body);
                (Box::new(surface), None, part.foot)
            }
        };

        let mut frame = PageFrame::new("item", item.name.clone(), surface)
            .second(path)
            .switcher(Some(id))
            .commands(commands)
            .focus(&self.resting);
        if let Some(field) = field {
            frame = frame.name_field(field);
        }
        if let Some(below) = below {
            frame = frame.below(below.content, below.height);
        }
        if let Some(foot) = foot {
            frame = frame.foot(foot);
        }
        let page = cx.weak_entity();
        div()
            .size_full()
            .relative()
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    let _ = page.update(cx, |page, cx| {
                        if page.close_details(cx) {
                            cx.stop_propagation();
                        }
                    });
                }
            })
            .child(frame)
            .into_any_element()
    }
}

/// A whole folder with nothing to say but the faint logo. It grows with the height of
/// the folder: cut off at its upper edge it would only be a rectangle.
fn faint_logo(cx: &App) -> Div {
    let logo = ghost_in_folder(cx).w_auto().h(relative(1.5)).max_h(dp(760.0)).aspect_square();
    div().absolute().inset(dp(14.0)).overflow_hidden().child(logo.bottom(relative(-0.55)).right(relative(-0.12)))
}
