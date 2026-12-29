//! Where the space goes, freeing it, and where kept versions are stored.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Settings, StorageOverview, format};

use super::model::{self, FolderSpace, Space, check_history_folder};
use super::rows::{checked, group, row};
use super::{change, current};
use crate::nav::{self, Dialog};
use crate::store::{Loadable, Loaded, StoreEvent};
use crate::theme::dp;
use crate::ui::{ButtonExt as _, DataBar, Disclosure, ErrorNotice, Segment, SkeletonRows, moves_kept_versions};

/// Folders listed before "Show more".
const PAGE: usize = 20;

pub struct StorageSettings {
    overview: Entity<Loaded<StorageOverview>>,
    /// Added up once per load, not while drawing.
    space: Option<Rc<Space>>,
    shown: usize,
    folders_open: bool,
    history_problem: Option<&'static str>,
    _picking: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl StorageSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let overview = Loaded::new(
            cx,
            |b| b.storage_overview(),
            |event| matches!(event, StoreEvent::Storage | StoreEvent::Library),
        );
        let store = crate::app::store(cx);
        let _subscriptions = vec![
            cx.observe(&overview, |page, overview, cx| {
                page.space = overview.read(cx).ready().map(|overview| Rc::new(model::space(overview)));
                cx.notify();
            }),
            cx.subscribe_in(&store, window, |_, _, event: &StoreEvent, _, cx| {
                // The kept versions may be on their way to another folder.
                if matches!(event, StoreEvent::Settings | StoreEvent::Jobs) {
                    cx.notify();
                }
            }),
        ];
        Self {
            overview,
            space: None,
            shown: PAGE,
            folders_open: false,
            history_problem: None,
            _picking: None,
            _subscriptions,
        }
    }

    fn pick_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(window).set_title("Where to store kept versions");
        if let Some(folder) = current(cx).and_then(|settings| settings.history_folder) {
            dialog = dialog.set_directory(folder);
        }
        self._picking = Some(cx.spawn_in(window, async move |page, cx| {
            if let Some(picked) = dialog.pick_folder().await {
                let folder = picked.path().to_path_buf();
                let _ = page.update(cx, |page, cx| page.set_history(folder, cx));
            }
        }));
    }

    pub(super) fn set_history(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let library = crate::app::store(cx).read(cx).library().ready().cloned().unwrap_or_default();
        self.history_problem = check_history_folder(&folder, library.iter().map(|item| item.path.as_path())).err();
        if self.history_problem.is_none() {
            change(cx, |settings| settings.history_folder = Some(folder));
        }
        cx.notify();
    }

    fn disk(&self, space: &Space, cx: &App) -> Div {
        let bar = DataBar::new("disk")
            .when(space.installed > 0, |bar| bar.part(Segment::Here, "Your folders", space.installed))
            .part(Segment::Kept, "Versions, add-ons and app data", space.extra)
            .when(space.other > 0, |bar| bar.other("Other files", space.other))
            .free("Free", space.free)
            // In the order of the bar. What other programs use is not UDM's to tell.
            .line(format!(
                "{} in your folders, {} kept by UDM, {} free",
                format::bytes(space.installed),
                format::bytes(space.extra),
                format::bytes(space.free)
            ));
        let title = match space.reclaimable {
            0 => "Nothing to free up right now".to_string(),
            bytes => format!("{} can be freed", format::bytes(bytes)),
        };
        let button = (space.reclaimable > 0).then(|| {
            Button::new("free-up")
                .caption("Free up space…")
                .on_click(|_, window, cx| nav::open_dialog(Dialog::cleanup(None), window, cx))
        });
        group(None, [bar.into_any_element(), row(title, None, div().children(button), cx).into_any_element()], cx)
    }

    fn folder_row(folder: &FolderSpace, cx: &App) -> AnyElement {
        let id = folder.id;
        let key = id.0.as_u128() as u64;
        let mut words = [(folder.installed, "installed"), (folder.addons, "add-ons")]
            .iter()
            .filter(|(bytes, _)| *bytes > 0)
            .map(|(bytes, what)| format!("{} {what}", format::bytes(*bytes)))
            .collect::<Vec<_>>();
        words.extend(folder.kept_words());
        if folder.copy > 0 {
            words.push(format!("{} copy", format::bytes(folder.copy)));
        }
        let words = words.join(", ");
        let free = (folder.kept_versions > 0).then(|| {
            Button::new(("free", key))
                .caption("Free up…")
                .accessibility_label(format!("Free up space: {}", folder.name))
                .on_click(move |_, window, cx| nav::open_dialog(Dialog::cleanup(Some(id)), window, cx))
        });
        div()
            .id(("space", key))
            .role(Role::ListItem)
            .aria_label(format!("{}: {words}", folder.name))
            .child(row(folder.name.clone(), Some(words.into()), div().children(free), cx))
            .into_any_element()
    }

    fn folders(&self, space: &Space, cx: &mut Context<Self>) -> Option<Div> {
        if space.folders.is_empty() {
            return None;
        }
        let open = self.folders_open;
        let toggle = Disclosure::new("by-folder", "By folder", open).accessible_name("Space by folder").on_toggle(
            cx.listener(|page, _, _, cx| {
                page.folders_open = !page.folders_open;
                cx.notify();
            }),
        );
        let body = div().flex().flex_col().items_start().gap(dp(8.0)).child(toggle);
        if !open {
            return Some(body);
        }
        let listed = space.folders.iter().take(self.shown).map(|folder| Self::folder_row(folder, cx));
        let list = group(None, listed.collect::<Vec<_>>(), cx).w_full();
        let more = space.folders.len().saturating_sub(self.shown).min(PAGE);
        Some(body.child(list).children((more > 0).then(|| {
            Button::new("more-folders").caption(format!("Show {more} more")).on_click(cx.listener(|page, _, _, cx| {
                page.shown += PAGE;
                cx.notify();
            }))
        })))
    }

    fn location(&self, settings: &Settings, cx: &mut Context<Self>) -> AnyElement {
        // The setting changes when everything is there.
        let jobs = crate::app::store(cx).read(cx).jobs();
        if jobs.ready().is_some_and(|jobs| jobs.iter().any(|job| job.state.is_active() && moves_kept_versions(job))) {
            let moving = "They are being moved to the folder you chose. Activity shows how far it is.";
            return row("Where kept versions are stored", Some(moving.into()), div(), cx).into_any_element();
        }
        let place = match &settings.history_folder {
            Some(folder) => folder.display().to_string(),
            None => "In the app's own folder".into(),
        };
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(dp(8.0))
            .children(settings.history_folder.is_some().then(|| {
                Button::new("use-default").caption("Use the default").on_click(cx.listener(|page, _, _, cx| {
                    page.history_problem = None;
                    change(cx, |settings| settings.history_folder = None);
                }))
            }))
            .child(
                Button::new("choose-history")
                    .caption("Choose folder…")
                    .accessibility_label("Choose where to store kept versions")
                    .on_click(cx.listener(|page, _, window, cx| page.pick_history(window, cx))),
            );
        checked(row("Where kept versions are stored", Some(place.into()), buttons, cx), self.history_problem, cx)
    }
}

impl Render for StorageSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(settings) = current(cx) else { return SkeletonRows::new(4).into_any_element() };
        let numbers = match (self.overview.read(cx).value(), self.space.clone()) {
            (Loadable::Failed(failure), _) => {
                let overview = self.overview.clone();
                vec![
                    ErrorNotice::new("storage-error", failure.clone())
                        .on_retry(move |_, cx| overview.update(cx, |overview, cx| overview.reload(cx)))
                        .into_any_element(),
                ]
            }
            (_, Some(space)) => [Some(self.disk(&space, cx)), self.folders(&space, cx)]
                .into_iter()
                .flatten()
                .map(IntoElement::into_any_element)
                .collect(),
            _ => vec![SkeletonRows::new(3).into_any_element()],
        };
        let location = group(None, [self.location(&settings, cx)], cx);
        div().flex().flex_col().gap(dp(8.0)).children(numbers).child(location).into_any_element()
    }
}
