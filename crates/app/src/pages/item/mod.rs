//! The detail page of one library item: header, four tabs, each in its own
//! module.

mod files;
mod header;
mod overview;
mod profiles;
#[cfg(test)]
mod tests;
mod versions;
mod words;

pub(crate) use words::source_words;

use std::sync::Arc;

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::*;
use udm_api::{CollectionId, ItemDetail, LibraryItem, PackageInfo};

use self::versions::VersionsTab;
use crate::nav::{self, ItemTab, Page};
use crate::store::{Loadable, Loaded, StoreEvent};
use crate::theme::dp;
use crate::ui::{EmptyState, ErrorNotice, SkeletonRows, long_page, page_body};

/// The item with its versions, profiles and sharing. Loaded once for the page
/// and shared by its tabs; it reloads by itself when any of it changes. Behind an
/// `Arc`, so that drawing and sorting copy none of it.
type Detail = Entity<Loaded<Arc<ItemDetail>>>;

/// The stored add-ons, shared by the tabs in the same way.
type Packages = Entity<Loaded<Arc<Vec<PackageInfo>>>>;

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

pub struct ItemPage {
    id: CollectionId,
    tab: ItemTab,
    detail: Detail,
    packages: Packages,
    /// Made when first shown, then kept, each with its own scroll position. The
    /// versions are a long list and part of the page itself.
    tabs: [Option<AnyView>; ItemTab::ALL.len()],
    versions: Option<(Entity<VersionsTab>, Subscription)>,
    scrolls: [ScrollHandle; ItemTab::ALL.len()],
    /// The name field while the folder is being renamed.
    rename: Option<(Entity<InputState>, Subscription)>,
    /// An open file or folder picker.
    picking: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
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
                if !matches!(event, StoreEvent::Library) {
                    return;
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
            // The overflow menu names who the folder is shared with.
            cx.observe(&detail, |_, _, cx| cx.notify()),
        ];
        let mut page = Self {
            id,
            tab,
            detail,
            packages,
            tabs: Default::default(),
            versions: None,
            scrolls: Default::default(),
            rename: None,
            picking: None,
            _subscriptions,
        };
        page.show(tab, window, cx);
        page
    }

    pub fn id(&self) -> CollectionId {
        self.id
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
                ItemTab::Overview => Some(cx.new(|cx| overview::OverviewTab::new(id, detail, packages, cx)).into()),
                ItemTab::Profiles => {
                    Some(cx.new(|cx| profiles::ProfilesTab::new(id, detail, packages, scroll, cx)).into())
                }
                ItemTab::Files => Some(cx.new(|cx| files::FilesTab::new(id, detail, window, cx)).into()),
                ItemTab::Versions => None,
            };
        }
        cx.notify();
    }

    fn tab_bar(&self) -> TabBar {
        let id = self.id;
        TabBar::new("item-tabs")
            .underline()
            .selected_index(self.tab as usize)
            .on_click(move |index: &usize, window, cx| {
                if let Some(tab) = ItemTab::ALL.get(*index) {
                    nav::go(Page::Item { id, tab: *tab }, window, cx);
                }
            })
            .children(ItemTab::ALL.map(|tab| Tab::new().label(tab.label())))
    }

    /// Everything above the content of the open tab.
    fn top(&mut self, item: Option<&LibraryItem>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let back = div().flex().child(
            // Drawn 12 px to the left, so that its icon lines up with the title.
            Button::new("back")
                .ghost()
                .icon(Icons::ArrowLeft)
                .label("Back")
                .ml(dp(-12.0))
                .on_click(|_, window, cx| nav::back(window, cx)),
        );
        let top = div().flex().flex_col().gap(dp(16.0)).child(back);
        match item {
            Some(item) => top.child(self.header(item, window, cx)).child(self.tab_bar()),
            None => top,
        }
    }

    /// A line of the page while the versions are open: the top, then the list.
    fn version_line(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if at == 0 {
            let item = crate::app::store(cx).read(cx).item(self.id).cloned();
            return self.top(item.as_ref(), window, cx).into_any_element();
        }
        match &self.versions {
            Some((versions, _)) => versions.update(cx, |versions, cx| versions.line(at - 1, window, cx)),
            None => Empty.into_any_element(),
        }
    }
}

impl Render for ItemPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = crate::app::store(cx);
        let item = store.read(cx).item(self.id).cloned();
        if let (Some(_), ItemTab::Versions, Some((versions, _))) = (&item, self.tab, &self.versions) {
            let list = versions.read(cx).list().clone();
            return long_page("item", &list, cx.processor(Self::version_line)).into_any_element();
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
                .action(
                    Button::new("to-library")
                        .label("Go to Library")
                        .on_click(|_, window, cx| nav::go(Page::Library, window, cx)),
                )
                .into_any_element(),
            ),
        };
        let body =
            self.top(item.as_ref(), window, cx).children(content.map(|content| div().pt(dp(8.0)).child(content)));
        page_body("item", &self.scrolls[self.tab as usize], body).into_any_element()
    }
}
