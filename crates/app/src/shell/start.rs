//! Turns the command line into the first page and dialog.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{AppContext as _, Context, Window};
use udm_api::{Backend, CollectionId, TextScale, ThemeChoice, UpdateSource};

use super::Shell;
use super::session::Session;
use crate::backend::Lifecycle;
use crate::cli::{Cli, PageArg};
use crate::nav::{Dialog, ItemTab, Panel, PatchSides, Place, SettingsSection};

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
    /// The data is invented, see [`crate::backend::Data::is_sample`].
    pub is_sample: bool,
    /// The real engine, which is closed before the window goes.
    pub lifecycle: Option<Arc<Lifecycle>>,
    /// Where the order of the folders is kept, if it is.
    pub session: Option<PathBuf>,
    /// What was kept the last time.
    pub restored: Session,
    /// The window was opened in the tray, not on screen.
    pub hidden: bool,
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
            lifecycle: None,
            session: None,
            restored: Session::default(),
            hidden: false,
        }
    }

    pub(super) fn run(self, window: &mut Window, cx: &mut Context<Shell>) {
        match self.page {
            Some(PageArg::Home) => cx.defer_in(window, |shell, window, cx| shell.go(Place::Home, window, cx)),
            Some(PageArg::NewPatch) => cx.defer_in(window, |shell, window, cx| {
                shell.go(Place::NewPatch(PatchSides::default()), window, cx);
            }),
            Some(PageArg::ApplyPatch) if self.file.is_none() => cx.defer_in(window, |shell, window, cx| {
                shell.go(Place::ApplyPatch { file: None, folder: None }, window, cx);
            }),
            Some(PageArg::People) => {
                cx.defer_in(window, |shell, window, cx| shell.open_panel(Panel::People, window, cx));
            }
            Some(PageArg::Activity) => {
                cx.defer_in(window, |shell, window, cx| shell.open_panel(Panel::Activity, window, cx));
            }
            Some(PageArg::Settings) => {
                let section = self.tab.as_deref().and_then(SettingsSection::parse).unwrap_or_default();
                cx.defer_in(window, move |shell, window, cx| shell.open_dialog(Dialog::Settings(section), window, cx));
            }
            Some(PageArg::ApplyPatch | PageArg::Folder) | None => {}
        }
        if let Some(path) = self.file {
            cx.defer_in(window, move |shell, window, cx| shell.open_path(&path, window, cx));
            return;
        }
        let wants_item = self.page == Some(PageArg::Folder);
        if !wants_item && self.dialog.is_none() {
            return;
        }
        let backend = self.directory.unwrap_or_else(|| crate::app::backend(cx));
        cx.spawn_in(window, async move |shell, cx| {
            let (place, dialog) = cx
                .background_spawn(async move {
                    // Behind the folders of the library come those that friends share.
                    let library = backend.library().unwrap_or_default().into_iter().map(|item| item.id);
                    let shared = backend.shared_items().unwrap_or_default().into_iter().map(|item| item.collection);
                    let item = library.chain(shared).nth(self.item);
                    let wanted = self.tab.as_deref();
                    let tab = wanted.and_then(ItemTab::parse).unwrap_or_default();
                    let place = item.filter(|_| wants_item).map(|id| Place::Folder { id, tab });
                    let dialog = self.dialog.and_then(|name| resolve_dialog(&name, item, wanted, backend.as_ref()));
                    (place, dialog)
                })
                .await;
            let _ = shell.update_in(cx, |shell, window, cx| {
                if let Some(place) = place {
                    shell.go(place, window, cx);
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
    "import-addon",
    "new-addon",
    "version-info",
    "relate",
    "share",
    "invite",
    "accept-invitation",
    "group",
    "new-group",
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
        "share" => Dialog::Share { item: item?, with: Vec::new() },
        "invite" => Dialog::Invite { group: None },
        "accept-invitation" => Dialog::AcceptInvitation { text: None },
        "group" => Dialog::Group { id: backend.groups().ok()?.first().map(|g| g.id) },
        "new-group" => Dialog::Group { id: None },
        "cleanup" => Dialog::cleanup(None),
        "shortcuts" => Dialog::Shortcuts,
        _ => return None,
    })
}
