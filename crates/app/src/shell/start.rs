//! Turns the command line into the first page and dialog.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{AppContext as _, Context, Window};
use udm_api::{Backend, CollectionId, TextScale, ThemeChoice, UpdateSource};

use super::Shell;
use crate::cli::{Cli, PageArg};
use crate::nav::{Dialog, ItemTab, Page, SettingsSection};

#[derive(Clone, Default)]
pub struct Start {
    pub page: Option<PageArg>,
    pub item: usize,
    /// Item tab or settings section; for item dialogs, a part of a version's name.
    pub tab: Option<String>,
    pub dialog: Option<String>,
    pub file: Option<PathBuf>,
    pub theme: Option<ThemeChoice>,
    pub text_scale: Option<TextScale>,
    /// Asked instead of the app's backend, see [`crate::backend::directory`].
    pub directory: Option<Arc<dyn Backend>>,
    /// The data is invented, see [`crate::backend::Engine::is_sample`].
    pub is_sample: bool,
}

impl Start {
    pub fn new(cli: &Cli, is_sample: bool) -> Self {
        Self {
            page: cli.page,
            item: cli.item,
            tab: cli.tab.clone(),
            dialog: cli.dialog.clone(),
            file: cli.file.clone(),
            theme: cli.theme.map(Into::into),
            text_scale: cli.text_scale.map(Into::into),
            directory: crate::backend::directory(cli),
            is_sample,
        }
    }

    /// The page to open at once. An item has to be looked up first.
    pub(super) fn first_page(&self) -> Option<Page> {
        let section = || self.tab.as_deref().and_then(SettingsSection::parse).unwrap_or_default();
        match self.page? {
            PageArg::Library | PageArg::Item => None,
            PageArg::Friends => Some(Page::Friends),
            PageArg::Transfers => Some(Page::Transfers),
            PageArg::Settings => Some(Page::Settings(section())),
            PageArg::Gallery => Some(Page::Gallery),
        }
    }

    pub(super) fn run(self, window: &mut Window, cx: &mut Context<Shell>) {
        if let Some(page) = self.first_page() {
            cx.defer_in(window, move |shell, window, cx| shell.go(page, window, cx));
        }
        if let Some(path) = self.file {
            cx.defer_in(window, move |shell, window, cx| shell.open_path(&path, window, cx));
            return;
        }
        let wants_item = self.page == Some(PageArg::Item);
        if !wants_item && self.dialog.is_none() {
            return;
        }
        let backend = self.directory.unwrap_or_else(|| crate::app::backend(cx));
        cx.spawn_in(window, async move |shell, cx| {
            let (page, dialog) = cx
                .background_spawn(async move {
                    let item = backend.library().ok().and_then(|library| library.get(self.item).map(|item| item.id));
                    let wanted = self.tab.as_deref();
                    let tab = wanted.and_then(ItemTab::parse).unwrap_or_default();
                    let page = item.filter(|_| wants_item).map(|id| Page::Item { id, tab });
                    let dialog = self.dialog.and_then(|name| resolve_dialog(&name, item, wanted, backend.as_ref()));
                    (page, dialog)
                })
                .await;
            let _ = shell.update_in(cx, |shell, window, cx| {
                // Through `go`, so that an item opened at start has a way back.
                if let Some(page) = page {
                    shell.go(page, window, cx);
                }
                if let Some(dialog) = dialog {
                    shell.open_dialog(dialog, window, cx);
                }
            });
        })
        .detach();
    }
}

/// The names accepted by `--dialog`.
pub const DIALOG_NAMES: &[&str] = &[
    "add-folder",
    "preview",
    "progress",
    "recovery",
    "patch-create",
    "patch-open",
    "import-addon",
    "new-addon",
    "version-info",
    "relate",
    "share",
    "invite",
    "accept-invitation",
    "group",
    "new-group",
    "link-item",
    "cleanup",
    "shortcuts",
];

fn resolve_dialog(
    name: &str,
    item: Option<CollectionId>,
    wanted: Option<&str>,
    backend: &dyn Backend,
) -> Option<Dialog> {
    let version = || {
        let item = item?;
        let versions = backend.versions(item).ok()?;
        let named = wanted
            .and_then(|wanted| versions.iter().find(|v| v.title().to_lowercase().contains(&wanted.to_lowercase())));
        let chosen = named.or_else(|| versions.iter().find(|v| !v.is_current)).or(versions.first())?;
        Some((item, chosen.build))
    };
    Some(match name {
        "add-folder" => Dialog::AddFolder { path: None },
        "preview" => {
            let (item, build) = version()?;
            Dialog::Preview(UpdateSource::Version { item, build })
        }
        "progress" => Dialog::Progress(backend.jobs().ok()?.iter().find(|j| j.state.is_active())?.id),
        "recovery" => Dialog::Recovery(backend.interrupted_updates().ok()?.first()?.id),
        "patch-create" => Dialog::PatchCreate { item, file_list: None },
        "patch-open" => Dialog::PatchOpen { file: None },
        "import-addon" => Dialog::ImportAddon { file: PathBuf::from("Better Lighting.udmaddon"), item: None },
        "new-addon" => Dialog::NewAddon { item: item?, profile: None },
        "version-info" => {
            let (item, build) = version()?;
            Dialog::VersionInfo { item, build }
        }
        "relate" => {
            let (item, build) = version()?;
            Dialog::Relate { item, build }
        }
        "share" => Dialog::Share { item: item? },
        "invite" => Dialog::Invite { group: None },
        "accept-invitation" => Dialog::AcceptInvitation { text: None },
        "group" => Dialog::Group { id: backend.groups().ok()?.first().map(|g| g.id) },
        "new-group" => Dialog::Group { id: None },
        "link-item" => Dialog::LinkItem { collection: backend.shared_items().ok()?.first()?.collection },
        "cleanup" => Dialog::cleanup(None),
        "shortcuts" => Dialog::Shortcuts,
        _ => return None,
    })
}
