//! A folder's page: its header, at most one notice, and *Versions*, *Add-ons* or
//! *Files*, each in its own module.

mod files;
mod header;
mod keep;
mod notice;
mod profiles;
#[cfg(test)]
mod tests;
mod versions;
mod words;

pub(crate) use versions::{date_line, files_here, version_before};
pub(crate) use words::source_words;

use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, ItemDetail, LibraryItem, PackageInfo};

use self::profiles::ProfilesTab;
use self::versions::VersionsTab;
use crate::nav::{self, ItemTab, Place};
use crate::store::{Loadable, Loaded, StoreEvent};
use crate::theme::{CONTENT_WIDTH, dp, page_padding, tokens, window_size};
use crate::ui::{
    ButtonExt as _, EmptyState, ErrorNotice, Segmented, SkeletonRows, assume_heights, long_page, page_body,
};

/// The item with its versions, profiles and sharing. Loaded once for the page
/// and shared by its tabs; it reloads by itself when any of it changes. Behind an
/// `Arc`, so that drawing and sorting copy none of it.
type Detail = Entity<Loaded<Arc<ItemDetail>>>;

/// The stored add-ons, shared by the tabs in the same way.
type Packages = Entity<Loaded<Arc<Vec<PackageInfo>>>>;

/// What *Add-ons* and *Files* hand to the folder page, which puts the tab, the
/// choice of parts and the folder's frame around it.
#[allow(dead_code)] // For the parts once they are rebuilt.
pub(crate) struct Part {
    pub body: AnyElement,
    pub foot: Option<crate::ui::page::Foot>,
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

/// What a part of the folder has ready to be done, at the bottom of the page and
/// in line with the column above it, wherever that is scrolled to.
fn bottom_bar(name: String, content: Div, window: &Window, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    let padding = page_padding(window);
    div()
        .id("bottom-bar")
        .role(Role::Group)
        .aria_label(name)
        .flex_none()
        .w_full()
        .bg(t.surface_raised)
        .border_t_1()
        .border_color(t.border)
        .py(dp(8.0))
        .flex()
        .justify_center()
        .child(content.w_full().max_w(dp(CONTENT_WIDTH + 2.0 * padding)).px(dp(padding)))
}

/// Whether the library knows something newer about the item than its details.
fn is_outdated(detail: &LibraryItem, library: &LibraryItem) -> bool {
    detail.status != library.status
        || detail.version != library.version
        || detail.size != library.size
        || detail.path != library.path
        || detail.name != library.name
}

pub struct ItemPage {
    id: CollectionId,
    tab: ItemTab,
    detail: Detail,
    packages: Packages,
    /// Made when first shown, then kept, each with its own scroll position. The
    /// versions are a long list and part of the page itself.
    tabs: [Option<AnyView>; ItemTab::ALL.len()],
    versions: Option<(Entity<VersionsTab>, Subscription)>,
    /// The add-ons, which are among `tabs` too, for the bar that they raise.
    addons: Option<(Entity<ProfilesTab>, Subscription)>,
    scrolls: [ScrollHandle; ItemTab::ALL.len()],
    /// Of the control that chooses the part, which is drawn by each part.
    parts: FocusHandle,
    /// The name field while the folder is being renamed.
    rename: Option<(Entity<InputState>, Subscription)>,
    /// An open file or folder picker.
    picking: Option<Task<()>>,
    /// Of the page. Known once it is drawn.
    width: Option<Pixels>,
    _subscriptions: [Subscription; 3],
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
        let _subscriptions = [
            cx.subscribe(&store, |page, store, event: &StoreEvent, cx| {
                match event {
                    // The header says how far the running job is.
                    StoreEvent::Job(job) => {
                        if store.read(cx).job(*job).is_some_and(|job| job.collection == Some(page.id)) {
                            cx.notify();
                        }
                        return;
                    }
                    // What a check found is in the notice.
                    // And *Share* is there for those who share.
                    StoreEvent::Jobs | StoreEvent::Settings => return cx.notify(),
                    StoreEvent::Library => {}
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
            // The header and the notice are made from these.
            cx.observe(&detail, |_, _, cx| cx.notify()),
            cx.observe(&packages, |_, _, cx| cx.notify()),
        ];
        let mut page = Self {
            id,
            tab,
            detail,
            packages,
            tabs: Default::default(),
            versions: None,
            addons: None,
            scrolls: Default::default(),
            parts: cx.focus_handle(),
            rename: None,
            picking: None,
            width: None,
            _subscriptions,
        };
        page.show(tab, window, cx);
        page
    }

    /// Called by the shell, which decides which tab is open; see [`nav::go`].
    pub fn show(&mut self, tab: ItemTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        let (id, detail, packages) = (self.id, self.detail.clone(), self.packages.clone());
        let scroll = self.scrolls[tab as usize].clone();
        if tab == ItemTab::Versions {
            if self.versions.is_none() {
                let versions = cx.new(|cx| VersionsTab::new(id, detail, cx));
                let changed = cx.observe(&versions, |_, _, cx| cx.notify());
                self.versions = Some((versions, changed));
            }
        } else if self.tabs[tab as usize].is_none() {
            self.tabs[tab as usize] = match tab {
                ItemTab::Profiles => {
                    let addons = cx.new(|cx| ProfilesTab::new(id, detail, packages, scroll, cx));
                    let changed = cx.observe(&addons, |_, _, cx| cx.notify());
                    self.addons = Some((addons.clone(), changed));
                    Some(addons.into())
                }
                ItemTab::Files => Some(cx.new(|cx| files::FilesTab::new(id, detail, window, cx)).into()),
                ItemTab::Versions => None,
            };
        }
        cx.notify();
    }

    fn parts(&self) -> Segmented {
        let (id, parts) = (self.id, self.parts.clone());
        Segmented::new("folder-parts", ItemTab::ALL.map(ItemTab::label), self.tab as usize, move |at, window, cx| {
            if let Some(tab) = ItemTab::ALL.get(at) {
                nav::go(Place::Folder { id, tab: *tab }, window, cx);
                // Opening a place puts the focus on the page, and this is only
                // another part of it. Deferred, as opening is.
                let parts = parts.clone();
                window.defer(cx, move |window, cx| parts.focus(window, cx));
            }
        })
        .track_focus(&self.parts)
    }

    /// Everything above the content of the open part.
    fn top(&mut self, item: Option<&LibraryItem>, cx: &mut Context<Self>) -> Div {
        let top = div().flex().flex_col().gap(dp(16.0));
        let Some(item) = item else { return top };
        let notice = self.detail.read(cx).ready().and_then(|data| {
            let packages = self.packages.read(cx).ready().map_or(&[][..], |packages| packages.as_slice());
            notice::notice(data, packages, self.tab, cx)
        });
        top.child(self.header(item, cx)).children(notice).child(self.parts())
    }

    /// A line of the page while the versions are open: the top, then the list.
    fn version_line(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if at == 0 {
            let item = crate::app::store(cx).read(cx).item(self.id).cloned();
            return self.top(item.as_ref(), cx).into_any_element();
        }
        match &self.versions {
            Some((versions, _)) => versions.update(cx, |versions, cx| versions.line(at - 1, window, cx)),
            None => Empty.into_any_element(),
        }
    }

    /// The versions, and the bar that rises while two of them are ticked.
    fn versions_page(&self, versions: Entity<VersionsTab>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let room = match self.width {
            Some(width) => width / dp(1.).to_pixels(window.rem_size()),
            None => window_size(window).0,
        };
        let room = (room - 2.0 * page_padding(window)).min(CONTENT_WIDTH);
        versions.update(cx, |versions, _| {
            if versions.width != room {
                versions.width = room;
                versions.list().remeasure();
            }
        });
        let list = versions.read(cx).list().clone();
        let bar = versions.update(cx, |versions, cx| versions.bar(window, cx));
        let (page, known) = (cx.weak_entity(), self.width);
        let (ticked, drawn) = (versions.clone(), list.clone());
        div()
            .on_children_prepainted(move |children, _, cx| {
                let now = children.first().map(|list| list.size.width);
                if now != known {
                    let (page, drawn) = (page.clone(), drawn.clone());
                    // Nothing can be redrawn while it is being drawn.
                    cx.defer(move |cx| {
                        let _ = page.update(cx, |page, cx| {
                            page.width = now;
                            assume_heights(&drawn);
                            cx.notify();
                        });
                    });
                }
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && bar_is_up(&ticked, cx) {
                    cx.stop_propagation();
                    ticked.update(cx, |versions, cx| versions.clear_ticks(cx));
                }
            })
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(long_page("item", &list, cx.processor(Self::version_line))))
            .children(bar)
            .into_any_element()
    }
}

fn bar_is_up(versions: &Entity<VersionsTab>, cx: &App) -> bool {
    versions.read(cx).has_pair()
}

impl Render for ItemPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = crate::app::store(cx);
        let item = store.read(cx).item(self.id).cloned();
        if let (Some(_), ItemTab::Versions, Some((versions, _))) = (&item, self.tab, &self.versions) {
            return self.versions_page(versions.clone(), window, cx);
        }
        let content = match (&item, store.read(cx).library()) {
            (Some(_), _) => self.tabs[self.tab as usize].clone().map(IntoElement::into_any_element),
            (None, Loadable::Loading) => Some(SkeletonRows::new(3).into_any_element()),
            (None, Loadable::Failed(failure)) => {
                let retry = store.clone();
                Some(
                    ErrorNotice::new("item-error", failure.clone())
                        .on_retry(move |_, cx| retry.update(cx, |store, cx| store.reload(cx)))
                        .into_any_element(),
                )
            }
            (None, Loadable::Ready(_)) => Some(
                EmptyState::new(
                    Icons::FolderSearch,
                    "This folder is no longer in your library",
                    "It was removed from the library. Its files were not touched.",
                )
                .action(Button::new("leave-folder").caption("Back").on_click(|_, window, cx| nav::back(window, cx)))
                .into_any_element(),
            ),
        };
        let body = self.top(item.as_ref(), cx).when_some(content, |body, content| body.child(content));
        let bar = match &self.addons {
            Some((addons, _)) if item.is_some() && self.tab == ItemTab::Profiles => addons.read(cx).bar(window, cx),
            _ => None,
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(page_body("item", &self.scrolls[self.tab as usize], body)))
            .children(bar)
            .into_any_element()
    }
}
