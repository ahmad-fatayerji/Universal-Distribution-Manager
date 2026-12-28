//! Where the app can go. Every page and dialog is listed here, so that adding
//! content never means editing the shell.

use std::path::PathBuf;

use gpui_kit::{App, Global, KeyBinding, WeakEntity, Window, actions};
use udm_api::{BuildId, CollectionId, GroupId, JobId, ProfileId, TransactionId, UpdateSource};

use crate::shell::Shell;

actions!(
    udm,
    [GoLibrary, GoFriends, GoTransfers, GoSettings, GoBack, AddFolder, OpenPatch, FindInLibrary, ShowShortcuts]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Library,
    Item { id: CollectionId, tab: ItemTab },
    Friends,
    Transfers,
    Settings(SettingsSection),
    Gallery,
}

impl Page {
    /// Which sidebar entry is lit.
    pub fn destination(self) -> Option<Destination> {
        match self {
            Self::Library | Self::Item { .. } => Some(Destination::Library),
            Self::Friends => Some(Destination::Friends),
            Self::Transfers => Some(Destination::Transfers),
            Self::Settings(_) => Some(Destination::Settings),
            Self::Gallery => None,
        }
    }

    /// What a screen reader calls the page region.
    pub fn name(self) -> &'static str {
        match self {
            Self::Item { .. } => "Folder details",
            Self::Gallery => "Component gallery",
            _ => self.destination().map_or("", Destination::label),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Library,
    Friends,
    Transfers,
    Settings,
}

impl Destination {
    pub const ALL: [Self; 4] = [Self::Library, Self::Friends, Self::Transfers, Self::Settings];

    pub fn label(self) -> &'static str {
        match self {
            Self::Library => "Library",
            Self::Friends => "Friends & groups",
            Self::Transfers => "Transfers",
            Self::Settings => "Settings",
        }
    }

    pub fn page(self) -> Page {
        match self {
            Self::Library => Page::Library,
            Self::Friends => Page::Friends,
            Self::Transfers => Page::Transfers,
            Self::Settings => Page::Settings(SettingsSection::General),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ItemTab {
    #[default]
    Overview,
    Versions,
    Profiles,
    Files,
}

impl ItemTab {
    pub const ALL: [Self; 4] = [Self::Overview, Self::Versions, Self::Profiles, Self::Files];

    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Versions => "Versions",
            Self::Profiles => "Profiles",
            Self::Files => "Files",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.label().eq_ignore_ascii_case(text))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    General,
    Storage,
    Sharing,
    Advanced,
}

impl SettingsSection {
    pub const ALL: [Self; 4] = [Self::General, Self::Storage, Self::Sharing, Self::Advanced];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Storage => "Storage",
            Self::Sharing => "Sharing",
            Self::Advanced => "Advanced",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|section| section.label().eq_ignore_ascii_case(text))
    }
}

/// Every dialog, with what it needs to open. At most one is open at a time;
/// opening another replaces it.
#[derive(Debug, Clone, PartialEq)]
pub enum Dialog {
    AddFolder {
        path: Option<PathBuf>,
    },
    /// What an update would do, and the button that does it.
    Preview(UpdateSource),
    Progress(JobId),
    Recovery(TransactionId),
    PatchCreate {
        item: Option<CollectionId>,
        file_list: Option<PathBuf>,
    },
    PatchOpen {
        file: Option<PathBuf>,
    },
    ImportAddon {
        file: PathBuf,
        /// The folder it is for, where that is known.
        item: Option<CollectionId>,
    },
    /// Making an add-on for a folder, starting with where its files come from.
    NewAddon {
        item: CollectionId,
        /// The profile that was open, offered first for the finished add-on.
        profile: Option<ProfileId>,
    },
    VersionInfo {
        item: CollectionId,
        build: BuildId,
    },
    Relate {
        item: CollectionId,
        build: BuildId,
    },
    Share {
        item: CollectionId,
    },
    Invite {
        group: Option<GroupId>,
    },
    AcceptInvitation {
        text: Option<String>,
    },
    /// `None` creates a group.
    Group {
        id: Option<GroupId>,
    },
    LinkItem {
        collection: CollectionId,
    },
    Cleanup {
        item: Option<CollectionId>,
        /// The update that had too little room. It is shown again afterwards.
        back_to: Option<UpdateSource>,
    },
    /// The keyboard shortcuts.
    Shortcuts,
}

impl Dialog {
    /// "Free up space" for one folder, or for all of them.
    pub fn cleanup(item: Option<CollectionId>) -> Self {
        Self::Cleanup { item, back_to: None }
    }

    /// Holds what somebody may have filled in, which would be lost if another
    /// dialog took its place. In the others there is little or nothing.
    pub fn is_form(&self) -> bool {
        match self {
            Self::PatchCreate { .. }
            | Self::NewAddon { .. }
            | Self::VersionInfo { .. }
            | Self::Relate { .. }
            | Self::Share { .. }
            | Self::Invite { .. }
            | Self::AcceptInvitation { .. }
            | Self::Group { .. }
            | Self::LinkItem { .. } => true,
            Self::AddFolder { .. }
            | Self::ImportAddon { .. }
            | Self::Preview(_)
            | Self::Progress(_)
            | Self::Recovery(_)
            | Self::PatchOpen { .. }
            | Self::Cleanup { .. }
            | Self::Shortcuts => false,
        }
    }
}

/// Opening a file from Explorer, the command line or by dropping it.
pub fn dialog_for_path(path: PathBuf) -> Dialog {
    let extension = path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("udmpatch") => Dialog::PatchOpen { file: Some(path) },
        Some("udmaddon") => Dialog::ImportAddon { file: path, item: None },
        Some("udmlist") => Dialog::PatchCreate { item: None, file_list: Some(path) },
        _ => Dialog::AddFolder { path: Some(path) },
    }
}

struct ShellHandle(WeakEntity<Shell>);

impl Global for ShellHandle {}

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-1", GoLibrary, None),
        KeyBinding::new("ctrl-2", GoFriends, None),
        KeyBinding::new("ctrl-3", GoTransfers, None),
        KeyBinding::new("ctrl-4", GoSettings, None),
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("ctrl-n", AddFolder, None),
        KeyBinding::new("ctrl-o", OpenPatch, None),
        KeyBinding::new("ctrl-f", FindInLibrary, None),
        KeyBinding::new("f1", ShowShortcuts, None),
    ]);
}

pub fn register(shell: WeakEntity<Shell>, cx: &mut App) {
    cx.set_global(ShellHandle(shell));
}

/// Runs after the current event, so it is safe to call from anywhere,
/// including from inside the shell.
fn with_shell(
    window: &mut Window,
    cx: &mut App,
    act: impl FnOnce(&mut Shell, &mut Window, &mut gpui_kit::Context<Shell>) + 'static,
) {
    let Some(shell) = cx.try_global::<ShellHandle>().map(|handle| handle.0.clone()) else {
        return;
    };
    window.defer(cx, move |window, cx| {
        let _ = shell.update(cx, |shell, cx| act(shell, window, cx));
    });
}

/// Goes to a page. Detail pages keep a way back.
pub fn go(page: Page, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.go(page, window, cx));
}

pub fn back(window: &mut Window, cx: &mut App) {
    with_shell(window, cx, |shell, window, cx| shell.back(window, cx));
}

pub fn open_dialog(dialog: Dialog, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.open_dialog(dialog, window, cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opened_files_go_to_the_matching_flow() {
        assert!(matches!(dialog_for_path("a.UDMPATCH".into()), Dialog::PatchOpen { .. }));
        assert!(matches!(dialog_for_path("a.udmaddon".into()), Dialog::ImportAddon { .. }));
        assert!(matches!(dialog_for_path("a.udmlist".into()), Dialog::PatchCreate { .. }));
        assert!(matches!(dialog_for_path("D:/Games".into()), Dialog::AddFolder { .. }));
    }
}
