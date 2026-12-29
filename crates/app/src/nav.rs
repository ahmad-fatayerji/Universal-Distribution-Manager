//! Where the app can go: pages and dialogs. Screens call these functions; the
//! shell does the rest.

use std::path::PathBuf;

use gpui_kit::{App, Entity, EntityId, Global, KeyBinding, SharedString, WeakEntity, Window, actions};
use udm_api::{
    Audience, BuildId, CollectionId, DeviceId, GroupId, InvitationId, JobId, PatchBase, PatchTarget, ProfileId,
    TransactionId, UpdateSource,
};

use crate::flows::change::{Asked, Change};
use crate::shell::Shell;

actions!(
    udm,
    [
        NewPatch,
        ApplyPatch,
        AddFolder,
        Search,
        GoHome,
        GoBack,
        NextFolder,
        PreviousFolder,
        OpenSettings,
        ShowActivity,
        ShowShortcuts
    ]
);

/// A page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Home,
    Folder {
        id: CollectionId,
        tab: ItemTab,
    },
    /// "Which two versions?", possibly with sides already chosen.
    NewPatch(PatchSides),
    /// "Who gets it?"
    Offer {
        item: CollectionId,
        /// `None` is the installed version.
        build: Option<BuildId>,
        /// Whom it begins with; `None` leaves that to the page.
        to: Option<OfferTo>,
    },
    /// A patch file, if one is known already.
    ApplyPatch {
        file: Option<PathBuf>,
        /// Where it is meant to go. `None` leaves that to the page.
        folder: Option<PathBuf>,
    },
    /// `item` is the folder the page was opened for, which it begins with.
    Friends {
        item: Option<CollectionId>,
    },
    Activity,
}

/// Whom the offer page is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OfferTo {
    Friend(DeviceId),
    Group(GroupId),
    /// Whoever will use this invitation.
    Invited(InvitationId),
    /// Somebody who has to be invited first.
    SomeoneNew,
}

/// What a new patch starts with: what people have, and what they get.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatchSides {
    pub from: Option<PatchBase>,
    pub to: Option<PatchTarget>,
}

/// The two pages that were side panels, for those who still ask by that name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    People,
    Activity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ItemTab {
    #[default]
    Versions,
    /// Shown as *Add-ons*.
    Profiles,
    Files,
}

impl ItemTab {
    pub const ALL: [Self; 3] = [Self::Versions, Self::Profiles, Self::Files];

    pub fn label(self) -> &'static str {
        match self {
            Self::Versions => "Versions",
            Self::Profiles => "Add-ons",
            Self::Files => "Files",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tab| tab.label().eq_ignore_ascii_case(text))
    }
}

/// What the profile dialog does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileForm {
    New,
    Rename(ProfileId),
    Duplicate(ProfileId),
}

/// The profile the profile dialog has just made, to be shown.
pub struct MadeProfile(pub ProfileId);

impl Global for MadeProfile {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    General,
    Storage,
    /// Only there while sharing is on.
    Friends,
    Advanced,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 5] = [Self::General, Self::Storage, Self::Friends, Self::Advanced, Self::About];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Storage => "Storage",
            Self::Friends => "Friends",
            Self::Advanced => "Advanced",
            Self::About => "About & updates",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        // "about" for short, on the command line.
        let short =
            |section: &Self| section.label().split(' ').next().is_some_and(|word| word.eq_ignore_ascii_case(text));
        Self::ALL.into_iter().find(short)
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
    /// The same for a change that a page has compared already.
    Decide(Entity<Change>),
    Progress(JobId),
    Recovery(TransactionId),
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
        /// Friends and groups that are ticked already.
        with: Vec<Audience>,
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
    /// The question whether to leave it.
    LeaveGroup(GroupId),
    Cleanup {
        item: Option<CollectionId>,
        /// The update that had too little room. It is shown again afterwards.
        back_to: Option<UpdateSource>,
    },
    /// The keyboard shortcuts.
    Shortcuts,
    /// The name of a profile: a new one, or one that is renamed or copied.
    Profile {
        item: CollectionId,
        form: ProfileForm,
    },
    Settings(SettingsSection),
}

impl Dialog {
    /// "Free up space" for one folder, or for all of them.
    pub fn cleanup(item: Option<CollectionId>) -> Self {
        Self::Cleanup { item, back_to: None }
    }
}

/// Where something from outside leads. It only ever shows; nothing is installed.
#[derive(Debug, Clone, PartialEq)]
pub enum Arrival {
    Place(Place),
    Dialog(Dialog),
}

/// Files and folders that were dropped, opened or handed over. Two folders at
/// once start a patch between them; otherwise the first path counts. `folder` is
/// the folder of the page shown, which an add-on is then for.
pub fn arrival(paths: &[PathBuf], folder: Option<CollectionId>) -> Option<Arrival> {
    let kind = |path: &PathBuf| {
        let extension = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        match extension.as_deref() {
            Some(known @ ("udmpatch" | "udmaddon" | "udmlist")) => known.to_string(),
            _ => String::new(),
        }
    };
    if let [first, second] = paths
        && kind(first).is_empty()
        && kind(second).is_empty()
    {
        let sides = PatchSides {
            from: Some(PatchBase::OldFolder(first.clone())),
            to: Some(PatchTarget::Folder(second.clone())),
        };
        return Some(Arrival::Place(Place::NewPatch(sides)));
    }
    let path = paths.first()?.clone();
    Some(match kind(&path).as_str() {
        "udmpatch" => Arrival::Place(Place::ApplyPatch { file: Some(path), folder: None }),
        "udmaddon" => Arrival::Dialog(Dialog::ImportAddon { file: path, item: folder }),
        "udmlist" => Arrival::Place(Place::NewPatch(PatchSides { from: Some(PatchBase::FileList(path)), to: None })),
        _ => Arrival::Dialog(Dialog::AddFolder { path: Some(path) }),
    })
}

struct ShellHandle(WeakEntity<Shell>);

impl Global for ShellHandle {}

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-n", NewPatch, None),
        KeyBinding::new("ctrl-o", ApplyPatch, None),
        KeyBinding::new("ctrl-d", AddFolder, None),
        KeyBinding::new("ctrl-f", Search, None),
        KeyBinding::new("ctrl-w", GoHome, None),
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("ctrl-tab", NextFolder, None),
        KeyBinding::new("ctrl-shift-tab", PreviousFolder, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-j", ShowActivity, None),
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

/// Goes to a page, which is found as it was left.
pub fn go(place: Place, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.go(place, window, cx));
}

/// Goes to a folder's page as it was left. [`go`] is for one part of it.
pub fn open_folder(id: CollectionId, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.open_folder(id, window, cx));
}

/// The same, with a change that was asked for on Home and is being compared.
pub fn hand_over(asked: Asked, id: CollectionId, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.hand_over(asked, id, window, cx));
}

pub fn new_patch(sides: PatchSides, window: &mut Window, cx: &mut App) {
    go(Place::NewPatch(sides), window, cx);
}

pub fn apply_patch(file: Option<PathBuf>, window: &mut Window, cx: &mut App) {
    go(Place::ApplyPatch { file, folder: None }, window, cx);
}

/// The page before this one, or Home.
pub fn back(window: &mut Window, cx: &mut App) {
    with_shell(window, cx, |shell, window, cx| shell.back(window, cx));
}

/// The page has done what it was for: goes to `place`, and the way back does not
/// lead here again.
pub fn finish(place: Place, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.finish(place, window, cx));
}

/// The same kind of page for another folder, without lengthening the way back.
pub fn switch_folder(id: CollectionId, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.switch_folder(id, window, cx));
}

/// A page went on to something else than it was opened for.
pub fn page_shows(page: EntityId, place: Place, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, _, cx| shell.page_shows(page, place, cx));
}

pub fn open_dialog(dialog: Dialog, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.open_dialog(dialog, window, cx));
}

/// The settings lie over the page; it stays as it is.
pub fn open_settings(section: SettingsSection, window: &mut Window, cx: &mut App) {
    open_dialog(Dialog::Settings(section), window, cx);
}

// The open settings went on to another section.
pub fn settings_show(section: SettingsSection, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, _, _| shell.settings_show(section));
}

/// A question is about to take the place of the open dialog. If that is the
/// settings, they come back once it is answered.
pub fn keep_settings(window: &mut Window, cx: &mut App) {
    with_shell(window, cx, |shell, _, _| shell.keep_settings());
}

#[cfg(test)]
pub fn open_panel(panel: Panel, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.open_panel(panel, window, cx));
}

/// *Quit UDM*, which asks first where work would be lost.
pub fn quit(window: &mut Window, cx: &mut App) {
    with_shell(window, cx, |shell, window, cx| shell.quit(window, cx));
}

/// A short confirmation at the lower edge.
pub fn report(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let text = text.into();
    with_shell(window, cx, move |shell, window, cx| shell.report(text, window, cx));
}

/// The same with a second, muted line.
pub fn report_with(text: String, more: String, window: &mut Window, cx: &mut App) {
    with_shell(window, cx, move |shell, window, cx| shell.report_with(text.into(), more.into(), window, cx));
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::{Arrival, Dialog, Place, arrival};

    #[test]
    fn what_arrives_goes_to_the_matching_place() {
        let one = |path: &str| arrival(&[path.into()], None).expect("somewhere");
        assert!(matches!(one("a.UDMPATCH"), Arrival::Place(Place::ApplyPatch { file: Some(_), .. })));
        assert!(matches!(one("a.udmaddon"), Arrival::Dialog(Dialog::ImportAddon { .. })));
        assert!(matches!(one("a.udmlist"), Arrival::Place(Place::NewPatch(sides)) if sides.from.is_some()));
        assert!(matches!(one("D:/Games"), Arrival::Dialog(Dialog::AddFolder { path: Some(_) })));
        assert_eq!(arrival(&[], None), None);
        let two = arrival(&["D:/Old".into(), "D:/New".into()], None).expect("a patch");
        assert!(matches!(two, Arrival::Place(Place::NewPatch(sides)) if sides.from.is_some() && sides.to.is_some()));
        // A patch among them is opened by itself.
        let mixed = arrival(&["a.udmpatch".into(), "D:/New".into()], None).expect("the patch");
        assert!(matches!(mixed, Arrival::Place(Place::ApplyPatch { .. })));
    }
}
