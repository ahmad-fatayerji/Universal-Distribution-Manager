//! What a folder keeps: *Keep previous versions* in its menu, and the safety copy
//! for folders that another program updates, with its question and its words.

use std::mem::discriminant;
use std::path::{Component, Path};

use gpui_kit::component::button::Button;
use gpui_kit::{App, Window};
use udm_api::{
    BuildId, CollectionId, CopyBehind, CopyNeeds, CopyState, ItemDetail, ItemStatus, LibraryItem, Presence,
    RetentionPolicy, VersionLabel, format,
};

use super::{files_here, words};
use crate::nav::{self, Dialog};
use crate::pages::retention::{RETENTION, may_keep_fewer, retention_words};
use crate::store::{perform, perform_then};
use crate::ui::menu::{MenuItem, MenuRow};
use crate::ui::{ConfirmSpec, confirm, quiet_button};

/// What is kept of the earlier versions now.
#[derive(Clone, Copy)]
pub(super) struct Kept {
    policy: RetentionPolicy,
    /// Files of earlier versions are here that keeping fewer could cost.
    at_stake: bool,
}

impl Kept {
    pub fn of(data: &ItemDetail) -> Self {
        let at_stake = data.versions.iter().any(|v| !v.is_current && !v.pinned && files_here(v));
        Self { policy: data.retention, at_stake }
    }
}

pub(super) fn choices(id: CollectionId, kept: Kept) -> Vec<MenuItem> {
    let choice = |(policy, name, meaning): &(RetentionPolicy, &'static str, &'static str)| {
        let policy = *policy;
        // The one in use, whatever its number.
        let in_use = discriminant(&policy) == discriminant(&kept.policy);
        let name = if in_use { retention_words(kept.policy).0 } else { name.to_string() };
        let choose = {
            let name = name.clone();
            move |window: &mut Window, cx: &mut App| {
                if !in_use {
                    keep(id, kept, policy, &name, window, cx);
                }
            }
        };
        MenuRow::new(name, choose).second(*meaning).chosen(in_use).into()
    };
    RETENTION.iter().map(choice).collect()
}

fn keep(id: CollectionId, kept: Kept, policy: RetentionPolicy, name: &str, window: &mut Window, cx: &mut App) {
    let save = move |window: &mut Window, cx: &mut App| {
        perform(window, cx, Some("Saved"), move |b| b.set_retention(id, policy));
    };
    if !kept.at_stake || !may_keep_fewer(kept.policy, policy) {
        return save(window, cx);
    }
    // What is no longer kept may be gone for good.
    let spec = ConfirmSpec {
        title: "Keep fewer versions?".into(),
        message: format!(
            "You chose \u{201c}{name}\u{201d}. Nothing is removed now. What it no longer keeps goes with the next \
             update of this folder, or when you free up space, and you may not be able to get it back."
        )
        .into(),
        action: "Keep fewer".into(),
        destructive: true,
    };
    confirm(spec, window, cx, save);
}

/// Whether the folder has the entry: a program updates it, something else has
/// changed it, or a copy is on already.
fn can_have_copy(item: &LibraryItem, copy: &CopyState) -> bool {
    item.origin.is_some() || *copy != CopyState::Off || item.status == ItemStatus::ChangedLocally
}

/// *Keep a copy before Steam updates…*, On or Off.
pub(super) fn copy_row(item: &LibraryItem, copy: &CopyState) -> Option<MenuRow> {
    if !can_have_copy(item, copy) {
        return None;
    }
    let on = *copy != CopyState::Off;
    let name = match &item.origin {
        Some(launcher) => format!("Keep a copy before {launcher} updates…"),
        None => "Keep a copy before another program changes it…".to_string(),
    };
    let id = item.id;
    let stop = on.then(|| stop_words(copy, item.origin.as_deref()));
    let row = MenuRow::new(name, move |window, cx| match &stop {
        Some(words) => ask_to_stop(id, words.clone(), window, cx),
        None => ask_to_keep(id, window, cx),
    });
    // Switching it off is always possible.
    let off = !on && (!words::is_idle(&item.status) || item.version.is_none());
    Some(row.value(if on { "On" } else { "Off" }).off(off))
}

/// Says what a copy takes, then makes it.
pub(super) fn ask_to_keep(id: CollectionId, window: &mut Window, cx: &mut App) {
    perform_then(
        window,
        cx,
        move |b| b.keep_copy_needs(id),
        move |needs, window, cx| {
            let Some(item) = crate::app::store(cx).read(cx).item(id) else { return };
            let name = item.name.clone();
            let mut message = needs_words(&needs, item.origin.as_deref());
            if item.status == ItemStatus::ChangedLocally {
                message.push_str(" The copy is made once you keep what is installed now as a version.");
            }
            if needs.bytes > needs.free_bytes {
                let spec = ConfirmSpec {
                    title: format!("Not enough room for a copy of {name}").into(),
                    message: message.into(),
                    action: "Free up space…".into(),
                    destructive: false,
                };
                return confirm(spec, window, cx, |window, cx| nav::open_dialog(Dialog::cleanup(None), window, cx));
            }
            let spec = ConfirmSpec {
                title: format!("Keep a copy of {name}?").into(),
                message: message.into(),
                action: "Keep a copy".into(),
                destructive: false,
            };
            confirm(spec, window, cx, move |window, cx| {
                perform(window, cx, None, move |b| b.set_keep_copy(id, true));
            });
        },
    );
}

/// "D:" of the folder of the kept versions.
fn drive(folder: &Path) -> String {
    match folder.components().next() {
        Some(Component::Prefix(prefix)) => prefix.as_os_str().to_string_lossy().into_owned(),
        _ => "the drive of the kept versions".into(),
    }
}

fn needs_words(needs: &CopyNeeds, launcher: Option<&str>) -> String {
    let why = match launcher {
        Some(launcher) => format!("{launcher} replaces the old files when it updates the game."),
        None => "Another program may replace the old files when it changes this folder.".into(),
    };
    let (bytes, drive) = (format::bytes(needs.bytes), drive(&needs.folder));
    let free = format::bytes(needs.free_bytes);
    let room = match needs.bytes {
        0 => "Everything it needs is stored already.".into(),
        _ if needs.bytes > needs.free_bytes => {
            format!("It needs up to {bytes} on {drive}, where only {free} are free.")
        }
        _ => format!("It needs up to {bytes} on {drive}, where {free} are free."),
    };
    format!("{why} With a copy on this PC you can go back afterwards. {room}")
}

/// What it means to switch it off, which is not the same with a copy here and
/// without one.
fn stop_words(copy: &CopyState, launcher: Option<&str>) -> String {
    if complete(copy).is_some() {
        return "The copy that is here stays until you free up space, but no new one is made.".into();
    }
    match launcher {
        Some(launcher) => format!("After the next {launcher} update you can\u{2019}t go back."),
        None => "After another program changes this folder you can\u{2019}t go back.".into(),
    }
}

fn ask_to_stop(id: CollectionId, words: String, window: &mut Window, cx: &mut App) {
    let spec = ConfirmSpec {
        title: "Stop keeping a copy?".into(),
        message: words.into(),
        action: "Stop".into(),
        destructive: false,
    };
    confirm(spec, window, cx, move |window, cx| perform(window, cx, None, move |b| b.set_keep_copy(id, false)));
}

/// The version that is stored whole, also while a later one is copied or waits.
fn complete(copy: &CopyState) -> Option<&VersionLabel> {
    match copy {
        CopyState::Off => None,
        CopyState::Complete(label) => Some(label),
        CopyState::Making { complete, .. } | CopyState::Behind { complete, .. } => complete.as_ref(),
    }
}

fn is_copied(copy: &CopyState, build: BuildId) -> bool {
    complete(copy).is_some_and(|label| label.build == build)
}

/// Whether the installed version can be brought back once something else has
/// changed its files in the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WayBack {
    /// All of it is on this PC.
    Here,
    /// Somebody who can be reached has what is missing.
    Offered,
    Gone,
    /// What is missing is still being worked out.
    NotKnown,
}

impl WayBack {
    /// That something is kept of the version is not enough: it can be one file of
    /// a thousand. What counts is what neither the folder nor the store has.
    pub fn of(data: &ItemDetail) -> Self {
        let Some(installed) = data.versions.iter().find(|version| version.is_current) else { return Self::Gone };
        if is_copied(&data.copy, installed.build) {
            return Self::Here;
        }
        match installed.download_bytes {
            Some(0) => Self::Here,
            _ if installed.peers.iter().any(|peer| peer.presence != Presence::Offline) => Self::Offered,
            Some(_) => Self::Gone,
            None => Self::NotKnown,
        }
    }

    /// `None` while nobody can say.
    pub fn is_open(self) -> Option<bool> {
        match self {
            Self::Here | Self::Offered => Some(true),
            Self::Gone => Some(false),
            Self::NotKnown => None,
        }
    }
}

/// Whether changed files can be put back. While nobody can say, a launcher is
/// thought to have replaced everything.
pub(super) fn can_restore(data: &ItemDetail) -> bool {
    WayBack::of(data).is_open().unwrap_or(data.item.origin.is_none())
}

/// Why the installed version is not copied, where that needs saying. A copy that
/// is being made speaks on the line below the folder.
pub(super) fn copy_problem(copy: &CopyState, installed: BuildId, launcher: Option<&str>) -> Option<String> {
    let CopyState::Behind { why, .. } = copy else { return None };
    // Of what the folder held before it was changed there is a copy, which is
    // what it is for.
    if is_copied(copy, installed) {
        return None;
    }
    let program = launcher.unwrap_or("the other program");
    Some(match why {
        CopyBehind::FolderChanged => "The copy waits until you keep or restore the changed files.".into(),
        CopyBehind::LauncherUpdating => format!("The copy waits until {program} has finished."),
        CopyBehind::FileInUse => "The copy waits: another program has a file open.".into(),
        CopyBehind::NotConnected => "The copy waits until its drive is connected.".into(),
        CopyBehind::NotEnoughSpace { needed, free } => {
            format!("No room for the copy: it needs {}, and {} are free.", format::bytes(*needed), format::bytes(*free))
        }
        CopyBehind::NotMade => "Not copied yet.".into(),
        CopyBehind::Failed => "The copy could not be made. Activity says why.".into(),
    })
}

/// The button for a copy that nothing else goes on with, unlike one that waits.
pub(super) fn copy_again(item: &LibraryItem, copy: &CopyState, cx: &App) -> Option<Button> {
    let installed = item.version.as_ref()?.build;
    let label = match copy {
        CopyState::Behind { why: CopyBehind::NotMade, .. } => "Copy now",
        CopyState::Behind { why: CopyBehind::Failed, .. } => "Copy again",
        _ => return None,
    };
    let id = item.id;
    let again = quiet_button("copy-again", None, label, cx)
        .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.set_keep_copy(id, true)));
    (!is_copied(copy, installed) && words::is_idle(&item.status)).then_some(again)
}

/// "31 GB on this PC", and what became of the copy.
pub(super) fn size_line(size: u64, copy: &CopyState, installed: BuildId, launcher: Option<&str>) -> String {
    let size = format!("{} on this PC", format::bytes(size));
    if matches!(copy, CopyState::Complete(label) if label.build == installed) {
        return format!("{size}, and a copy");
    }
    match copy_problem(copy, installed, launcher) {
        Some(problem) => format!("{size}. {problem}"),
        None => size,
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{Backend as _, BuildId, CalendarDate, CopyBehind, CopyState, DateKind, DateLabel, VersionLabel};

    use super::{CopyNeeds, WayBack, needs_words, size_line, stop_words};
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    fn label() -> VersionLabel {
        let date = CalendarDate::new(2026, 1, 1).expect("a date");
        VersionLabel {
            build: BuildId([1; 32]),
            title: Some("V1".into()),
            date: DateLabel { kind: DateKind::Shared, date, confidence: None },
        }
    }

    #[test]
    fn a_copy_is_only_claimed_when_it_is_complete() {
        let installed = BuildId([1; 32]);
        let line = |copy: CopyState| size_line(31 << 30, &copy, installed, Some("Steam"));
        assert_eq!(line(CopyState::Off), "31 GB on this PC");
        assert_eq!(line(CopyState::Complete(label())), "31 GB on this PC, and a copy");
        let making = CopyState::Making { done_bytes: 1, total_bytes: 2, complete: None };
        assert_eq!(line(making), "31 GB on this PC", "the line below the folder says it");
        for why in [
            CopyBehind::FolderChanged,
            CopyBehind::LauncherUpdating,
            CopyBehind::FileInUse,
            CopyBehind::NotConnected,
            CopyBehind::NotEnoughSpace { needed: 5, free: 1 },
            CopyBehind::NotMade,
            CopyBehind::Failed,
        ] {
            let said = line(CopyState::Behind { complete: None, why });
            assert!(said.starts_with("31 GB on this PC. ") && !said.contains("and a copy"), "{why:?}: {said}");
            // The copy of another version is none of this one.
            let other = VersionLabel { build: BuildId([2; 32]), ..label() };
            assert_eq!(line(CopyState::Behind { complete: Some(other), why }), said);
            // There is one: what is in the way concerns what came after it.
            assert_eq!(line(CopyState::Behind { complete: Some(label()), why }), "31 GB on this PC");
        }
        let waits = CopyState::Behind { complete: None, why: CopyBehind::LauncherUpdating };
        assert!(line(waits).contains("until Steam has finished"));
    }

    #[test]
    fn going_back_is_promised_only_where_nothing_is_missing() {
        let backend = DemoBackend::manual(DemoState::Full);
        let library = backend.library().expect("the sample library");
        let id = library.iter().find(|item| item.name == "Hollow Reach").expect("a changed folder").id;
        let mut data = backend.item(id).expect("known");
        let mut way = |missing: Option<u64>| {
            for version in data.versions.iter_mut().filter(|version| version.is_current) {
                // Some of its files are kept, which says nothing about the others.
                (version.kept_bytes, version.download_bytes) = (1 << 30, missing);
            }
            WayBack::of(&data)
        };
        assert_eq!(way(Some(1)), WayBack::Gone);
        assert_eq!(way(Some(0)), WayBack::Here);
        assert_eq!(way(None), WayBack::NotKnown);
        assert_eq!(WayBack::NotKnown.is_open(), None);
        let installed = data.versions.iter().find(|version| version.is_current).expect("installed").label();
        data.copy = CopyState::Behind { complete: Some(installed), why: CopyBehind::FolderChanged };
        assert_eq!(WayBack::of(&data), WayBack::Here);
    }

    #[test]
    fn switching_off_says_what_stays() {
        let first = CopyState::Making { done_bytes: 1, total_bytes: 2, complete: None };
        assert_eq!(stop_words(&first, Some("Steam")), "After the next Steam update you can\u{2019}t go back.");
        assert!(stop_words(&first, None).starts_with("After another program changes this folder"));
        assert!(stop_words(&CopyState::Complete(label()), Some("Steam")).starts_with("The copy that is here stays"));
    }

    #[test]
    fn the_question_names_the_program_or_says_another() {
        let needs = CopyNeeds { bytes: 31 << 30, free_bytes: 212 << 30, folder: "D:\\UDM".into() };
        let said = needs_words(&needs, Some("Steam"));
        assert!(said.starts_with("Steam replaces") && said.ends_with("on D:, where 212 GB are free."), "{said}");
        assert!(needs_words(&needs, None).starts_with("Another program"));
        let tight = CopyNeeds { free_bytes: 1 << 30, ..needs };
        assert!(needs_words(&tight, None).contains("only 1.0 GB are free"));
    }
}
