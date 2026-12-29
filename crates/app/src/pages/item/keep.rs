//! What a folder keeps: *Keep previous versions* in its menu, and the safety copy
//! for folders that another program updates, with its question and its words.

use std::mem::discriminant;
use std::path::{Component, Path};

use gpui_kit::{App, Window};
use udm_api::{
    BuildId, CollectionId, CopyBehind, CopyNeeds, CopyState, ItemDetail, ItemStatus, LibraryItem, RetentionPolicy,
    format,
};

use super::{files_here, words};
use crate::nav::{self, Dialog};
use crate::pages::retention::{RETENTION, may_keep_fewer, retention_words};
use crate::store::{perform, perform_then};
use crate::ui::menu::{MenuItem, MenuRow};
use crate::ui::{ConfirmSpec, confirm};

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
    let (id, launcher) = (item.id, item.origin.clone());
    let row = MenuRow::new(name, move |window, cx| match on {
        true => ask_to_stop(id, launcher.as_deref(), window, cx),
        false => ask_to_keep(id, window, cx),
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
            let (name, launcher) = (item.name.clone(), item.origin.clone());
            let message = needs_words(&needs, launcher.as_deref());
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

fn ask_to_stop(id: CollectionId, launcher: Option<&str>, window: &mut Window, cx: &mut App) {
    let after = match launcher {
        Some(launcher) => format!("After the next {launcher} update you can\u{2019}t go back."),
        None => "After another program changes this folder you can\u{2019}t go back.".into(),
    };
    let spec = ConfirmSpec {
        title: "Stop keeping a copy?".into(),
        message: format!("{after} The copy that is here stays until you free up space.").into(),
        action: "Stop".into(),
        destructive: false,
    };
    confirm(spec, window, cx, move |window, cx| perform(window, cx, None, move |b| b.set_keep_copy(id, false)));
}

/// Whether all of that version is stored by the copy.
pub(super) fn is_copied(copy: &CopyState, build: BuildId) -> bool {
    let complete = match copy {
        CopyState::Off => None,
        CopyState::Complete(label) => Some(label),
        CopyState::Making { complete, .. } | CopyState::Behind { complete, .. } => complete.as_ref(),
    };
    complete.is_some_and(|label| label.build == build)
}

/// Whether the folder can be brought back to that version from this PC.
pub(super) fn can_go_back_to(data: &ItemDetail, build: BuildId) -> bool {
    is_copied(&data.copy, build) || data.versions.iter().any(|v| v.build == build && v.kept_bytes > 0)
}

/// Why the copy is not up to date, where that needs saying. A copy that is being
/// made speaks on the line below the folder.
pub(super) fn copy_problem(copy: &CopyState, launcher: Option<&str>) -> Option<String> {
    let CopyState::Behind { why, .. } = copy else { return None };
    let program = launcher.unwrap_or("the other program");
    Some(match why {
        CopyBehind::FolderChanged => "The copy is not up to date: the files have changed.".into(),
        CopyBehind::LauncherUpdating => format!("The copy waits until {program} has finished."),
        CopyBehind::FileInUse => "The copy waits: another program has a file open.".into(),
        CopyBehind::NotConnected => "The copy waits until its drive is connected.".into(),
        CopyBehind::NotEnoughSpace { needed, free } => {
            format!("No room for the copy: it needs {}, and {} are free.", format::bytes(*needed), format::bytes(*free))
        }
        CopyBehind::NotMade => "No copy yet.".into(),
        CopyBehind::Failed => "The copy could not be made. Activity says why.".into(),
    })
}

/// "31 GB on this PC", and what became of the copy.
pub(super) fn size_line(size: u64, copy: &CopyState, installed: BuildId, launcher: Option<&str>) -> String {
    let size = format!("{} on this PC", format::bytes(size));
    if matches!(copy, CopyState::Complete(label) if label.build == installed) {
        return format!("{size}, and a copy");
    }
    match copy_problem(copy, launcher) {
        Some(problem) => format!("{size}. {problem}"),
        None => size,
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{BuildId, CalendarDate, CopyBehind, CopyState, DateKind, DateLabel, VersionLabel};

    use super::{CopyNeeds, needs_words, size_line};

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
            let said = line(CopyState::Behind { complete: Some(label()), why });
            assert!(said.starts_with("31 GB on this PC. ") && !said.contains("and a copy"), "{why:?}: {said}");
        }
        let waits = CopyState::Behind { complete: None, why: CopyBehind::LauncherUpdating };
        assert!(line(waits).contains("until Steam has finished"));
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
