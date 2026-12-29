//! What a change means in words, and whether it can go ahead.

use crate::flows::parts::join_names;
use udm_api::{
    ConflictChoice, ConflictReason, DiskNeeds, ProfileId, ProfileInfo, Relationship, UpdatePreview, UpdateSource,
    basis_label, format, peer_names,
};

/// What the user decided on the preview.
#[derive(Debug, Clone, Copy)]
pub struct Choices {
    pub keep_previous: bool,
    pub conflicts: ConflictChoice,
}

/// Why the change cannot go ahead yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    Programs,
    Unavailable,
    Space,
    Conflicts,
}

/// The one thing worth a notice, the most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue {
    Programs,
    Unavailable,
    Space,
    /// Shown also once it is decided: the notice holds the choice.
    Conflicts,
    LosesEdits,
    DroppedAddons,
}

pub fn issue(preview: &UpdatePreview, choices: Choices) -> Option<Issue> {
    match blocker(preview, choices) {
        Some(Blocker::Programs) => Some(Issue::Programs),
        Some(Blocker::Unavailable) => Some(Issue::Unavailable),
        Some(Blocker::Space) => Some(Issue::Space),
        Some(Blocker::Conflicts) => Some(Issue::Conflicts),
        None if !preview.conflicts.is_empty() => Some(Issue::Conflicts),
        None if matches!(preview.source, UpdateSource::Restore { .. }) => Some(Issue::LosesEdits),
        None => (!preview.dropped_packages.is_empty()).then_some(Issue::DroppedAddons),
    }
}

/// The issue in one sentence, for a page that has a line for it.
pub fn issue_line(preview: &UpdatePreview, issue: Issue, choices: Choices) -> String {
    match issue {
        Issue::Programs => {
            let names = join_names(&preview.blocked_by);
            let have = if preview.blocked_by.len() == 1 { "It has" } else { "They have" };
            format!("Close {names} first. {have} files of this folder open.")
        }
        Issue::Unavailable => unavailable_advice(preview),
        Issue::Space => space_shortage(preview, choices.keep_previous).unwrap_or_default(),
        Issue::Conflicts => format!("{}.", conflicts_title(preview)),
        Issue::LosesEdits => "Your changes will be lost.".into(),
        Issue::DroppedAddons => format!("{} will be switched off.", join_names(&preview.dropped_packages)),
    }
}

/// Whether switching add-ons meets files that were changed on this PC, by the
/// program or by hand. Those are asked about as changes, not as files in the way.
pub fn changed_here(preview: &UpdatePreview) -> bool {
    matches!(preview.source, UpdateSource::Profile { .. })
        && !preview.conflicts.is_empty()
        && preview.conflicts.iter().all(|conflict| conflict.reason == ConflictReason::ModifiedLocally)
}

/// What is asked about, in one line.
pub fn conflicts_title(preview: &UpdatePreview) -> String {
    let count = preview.conflicts.len() as u64;
    let files = format::plural(count, "file", "files");
    match (changed_here(preview), count) {
        (true, 1) => "1 file was changed here".into(),
        (true, _) => format!("{files} were changed here"),
        (false, 1) => "1 file of yours is in the way".into(),
        (false, _) => format!("{files} of yours are in the way"),
    }
}

/// Which files they are. About changes it is the question that the two answers
/// below it are for.
pub fn conflicts_text(preview: &UpdatePreview) -> String {
    let names: Vec<String> =
        preview.conflicts.iter().take(3).map(|conflict| conflict.path.as_str().to_owned()).collect();
    match (changed_here(preview), names.len()) {
        (true, 1) => format!("Keep a copy of {} as it is now?", names[0]),
        (true, 2) => format!("Keep copies of {} as they are now?", join_names(&names)),
        (true, _) => "Keep copies of them as they are now? See Details for their names.".into(),
        (false, 1 | 2) => join_names(&names),
        (false, _) => "See Details for their names.".into(),
    }
}

/// Files whose originals are nowhere to be had when add-ons are switched off.
pub fn not_restored_title(count: u64) -> String {
    match count {
        1 => "1 file cannot be put back as it was".into(),
        _ => format!("{} cannot be put back as they were", format::plural(count, "file", "files")),
    }
}

/// What helps, which the launcher of a game can do by itself.
pub fn not_restored_help(origin: Option<&str>) -> String {
    match origin {
        Some(launcher) => format!("Let {launcher} check the game's files to get them back."),
        None => "They stay as they are. To get them back, repair or reinstall the program.".into(),
    }
}

/// How the new version is put together, for the data bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub here: u64,
    pub download: u64,
    /// Brought along by a patch file.
    pub from_file: u64,
}

/// What need not be downloaded is here, except for what a patch file brings.
pub fn plan(preview: &UpdatePreview) -> Plan {
    let full = preview.full_size;
    match preview.source {
        UpdateSource::Patch { .. } => {
            let here = preview.reused_bytes.min(full);
            Plan { here, download: 0, from_file: full - here }
        }
        _ => {
            let download = preview.download_bytes.min(full);
            Plan { here: full - download, download, from_file: 0 }
        }
    }
}

/// Free space the change needs while it runs, with or without the previous version.
pub fn needed_space(disk: &DiskNeeds, keep_previous: bool) -> u64 {
    let growth = u64::try_from(disk.final_change).unwrap_or(0);
    let history = if keep_previous { disk.kept_history } else { 0 };
    disk.peak_temporary.max(growth).saturating_add(history)
}

/// Whether there is a previous version to keep. A restore or a change of profile
/// keeps none, because the original files are stored already, and an empty
/// folder has none.
pub fn can_choose_history(preview: &UpdatePreview) -> bool {
    matches!(preview.source, UpdateSource::Version { .. } | UpdateSource::Patch { .. }) && preview.from.is_some()
}

/// Whether files that the user edited are lost for good. That is never just an
/// Enter away.
pub fn loses_edits(preview: &UpdatePreview, choices: Choices) -> bool {
    match preview.source {
        UpdateSource::Restore { .. } => true,
        _ => !preview.conflicts.is_empty() && choices.conflicts == ConflictChoice::Overwrite,
    }
}

/// What is missing, or nothing when the drive has room. Only suggests what the
/// preview lets the user do.
pub fn space_shortage(preview: &UpdatePreview, keep_previous: bool) -> Option<String> {
    let DiskNeeds { available, .. } = preview.disk;
    let needed = needed_space(&preview.disk, keep_previous);
    if needed <= available {
        return None;
    }
    let mut text = format!("This needs {} and the drive has {} free.", format::bytes(needed), format::bytes(available));
    let enough_without = needed_space(&preview.disk, false) <= available;
    if keep_previous && enough_without && can_choose_history(preview) {
        text.push_str(" Not keeping the previous version would be enough.");
    }
    Some(text)
}

pub fn blocker(preview: &UpdatePreview, choices: Choices) -> Option<Blocker> {
    if !preview.blocked_by.is_empty() {
        Some(Blocker::Programs)
    } else if preview.unavailable_bytes > 0 {
        Some(Blocker::Unavailable)
    } else if needed_space(&preview.disk, choices.keep_previous) > preview.disk.available {
        Some(Blocker::Space)
    } else if !preview.conflicts.is_empty() && choices.conflicts == ConflictChoice::Stop {
        Some(Blocker::Conflicts)
    } else {
        None
    }
}

/// What the files without any add-on are called.
const ORIGINAL: &str = "Original files";

/// The names of the profiles before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    pub from: String,
    pub to: String,
    /// The profile stays the same one; its add-ons were switched on or off.
    pub within: bool,
}

impl Switch {
    pub fn between(profiles: &[ProfileInfo], to: Option<ProfileId>) -> Self {
        let name = |found: Option<&ProfileInfo>, otherwise: &str| {
            found.map_or_else(|| otherwise.to_string(), |profile| profile.name.clone())
        };
        let active = profiles.iter().find(|profile| profile.is_active);
        Self {
            from: name(active, ORIGINAL),
            within: active.is_some() && active.map(|profile| profile.id) == to,
            to: match to {
                Some(id) => name(profiles.iter().find(|profile| profile.id == id), "Another profile"),
                None => ORIGINAL.into(),
            },
        }
    }
}

/// Nothing to transfer and nothing to install. A profile change keeps the
/// version, so it is not "the same" in this sense.
pub fn nothing_to_do(preview: &UpdatePreview) -> bool {
    let changes = preview.added.count + preview.modified.count + preview.removed.count + preview.moved.count;
    match preview.source {
        UpdateSource::Profile { .. } | UpdateSource::Restore { .. } => changes == 0 && preview.download_bytes == 0,
        _ => preview.is_same_version(),
    }
}

/// The main button: a short verb, as the title says to what.
pub fn action_label(preview: &UpdatePreview, switch: Option<&Switch>) -> &'static str {
    match (&preview.source, preview.relationship) {
        (UpdateSource::Profile { .. }, _) if switch.is_some_and(|switch| switch.within) => "Apply",
        (UpdateSource::Profile { profile: None, .. }, _) => "Go back",
        (UpdateSource::Profile { .. }, _) => "Switch",
        (UpdateSource::Restore { .. }, _) => "Restore",
        (UpdateSource::Version { .. }, _) if preview.from.is_none() => "Get it",
        (_, Relationship::Older(_)) => "Go back",
        (UpdateSource::Patch { .. }, _) => "Apply",
        (_, Relationship::Newer(_)) => "Update",
        (UpdateSource::Version { .. }, _) if preview.download_bytes > 0 => "Get it",
        (UpdateSource::Version { .. }, _) => "Switch",
    }
}

/// The title for going back, whatever is known about the order of the two.
pub fn back_title(preview: &UpdatePreview) -> String {
    match &preview.to.title {
        Some(name) => format!("Go back to {name}"),
        None => "Go back to this version".into(),
    }
}

/// The title of the dialog, which says it all.
pub fn title(preview: &UpdatePreview, switch: Option<&Switch>) -> String {
    let named = preview.to.title.as_deref();
    let with = |verb: &str, unnamed: &str| match named {
        Some(name) => format!("{verb} {name}"),
        None => unnamed.to_string(),
    };
    match &preview.source {
        UpdateSource::Profile { profile: None, .. } => "Go back to original files".into(),
        UpdateSource::Profile { .. } => match switch {
            Some(switch) if switch.within => format!("Apply changes to {}", switch.to),
            Some(switch) => format!("Switch to {}", switch.to),
            None => "Switch profile".into(),
        },
        UpdateSource::Restore { .. } => format!("Restore {}", preview.item_name),
        _ => match action_label(preview, switch) {
            "Go back" => back_title(preview),
            "Update" => with("Update to", "Update"),
            "Get it" => with("Get", "Get this version"),
            "Apply" => with("Apply", "Apply the patch"),
            _ => with("Switch to", "Switch version"),
        },
    }
}

/// What is there now, below the title.
pub fn now_line(preview: &UpdatePreview, switch: Option<&Switch>) -> String {
    let item = &preview.item_name;
    match (&preview.source, switch, &preview.from) {
        (UpdateSource::Profile { .. }, Some(switch), _) if switch.within => {
            let files = preview.added.count + preview.modified.count + preview.removed.count + preview.moved.count;
            format!("{} in {item}", format::plural(files, "file changes", "files change"))
        }
        (UpdateSource::Profile { .. }, Some(switch), _) => format!("{item} uses {} now", switch.from),
        (UpdateSource::Restore { .. }, ..) => match &preview.to.title {
            Some(title) => format!("{item} becomes exactly {title} again"),
            None => format!("{item} becomes exactly what it was again"),
        },
        (.., None) => "The folder is empty".into(),
        (.., Some(from)) => match &from.title {
            Some(title) => format!("{item} is {title} now"),
            None => format!("{item} is an unknown version now"),
        },
    }
}

/// What a patch changes, in one sentence.
pub fn becomes_line(preview: &UpdatePreview) -> String {
    let to = preview.to.title.as_deref().unwrap_or("an unknown version");
    let verb = if matches!(preview.relationship, Relationship::Older(_)) { "goes back to" } else { "becomes" };
    format!("{} {verb} {to}", preview.item_name)
}

/// The tick that keeps what is there now.
pub fn keep_label(preview: &UpdatePreview) -> String {
    let name = preview.from.as_ref().and_then(|from| from.title.as_deref()).unwrap_or("this version");
    let cost = match preview.disk.kept_history {
        0 => String::new(),
        bytes => format!(" ({})", format::bytes(bytes)),
    };
    format!("Keep {name} so I can come back{cost}")
}

/// What it means not to keep it.
pub fn not_kept_line(preview: &UpdatePreview) -> String {
    let name = preview.from.as_ref().and_then(|from| from.title.as_deref()).unwrap_or("it");
    format!("Without this, {name} is gone from this PC.")
}

/// The headline once a patch is applied.
pub fn done_title(preview: &UpdatePreview) -> String {
    let item = &preview.item_name;
    match &preview.to.title {
        Some(title) => format!("{item} is now {title}"),
        None => format!("{item} has the version of the patch"),
    }
}

/// How the two versions relate, in words. `None` where versions are not the point.
pub fn relationship_line(preview: &UpdatePreview) -> Option<String> {
    let versions_change = !matches!(preview.source, UpdateSource::Profile { .. } | UpdateSource::Restore { .. });
    // With nothing there yet there is nothing to compare with.
    if !versions_change || preview.from.is_none() {
        return None;
    }
    let text = match preview.relationship {
        Relationship::Same => "Both are the same version.".into(),
        Relationship::Newer(basis) => {
            format!("The version you chose is newer than yours. {}.", basis_label(basis))
        }
        Relationship::Older(basis) => {
            format!("The version you chose is older than yours, so this goes back. {}.", basis_label(basis))
        }
        Relationship::Unknown => "It is not known which of these is newer.".into(),
        Relationship::Alternative => "One is an alternative to the other. Neither one is newer.".into(),
        Relationship::Divergent => "These two went separate ways. Neither one is newer.".into(),
    };
    Some(text)
}

/// Who supplies the data and how long it takes.
pub fn source_line(preview: &UpdatePreview) -> String {
    let from = if matches!(preview.source, UpdateSource::Patch { .. }) {
        "From the patch file".to_string()
    } else if preview.download_bytes > 0 && !preview.sources.is_empty() {
        format!("From {}", peer_names(&preview.sources))
    } else {
        "From this PC".to_string()
    };
    match preview.estimated_seconds.filter(|_| preview.unavailable_bytes == 0) {
        Some(seconds) if format::duration(seconds) == "less than a minute" => format!("{from} · takes under a minute"),
        Some(seconds) => format!("{from} · about {}", format::duration(seconds)),
        None => from,
    }
}

/// "1.2 GB larger", "60 MB smaller", "About the same size".
pub fn size_change(change: i64) -> String {
    let amount = format::bytes(change.unsigned_abs());
    match change {
        0 => "the same size".into(),
        change if change > 0 => format!("{amount} larger"),
        _ => format!("{amount} smaller"),
    }
}

/// The profile view of the direction: the version stays, the add-ons change.
pub fn stays_line(preview: &UpdatePreview) -> Option<String> {
    let title = preview.to.title.as_deref().unwrap_or("an unknown version");
    matches!(preview.source, UpdateSource::Profile { .. })
        .then(|| format!("The version stays {title}. Only add-on files change."))
}

/// Who has the data that nobody reachable offers.
pub fn unavailable_advice(preview: &UpdatePreview) -> String {
    let amount = format::bytes(preview.unavailable_bytes);
    if preview.sources.is_empty() {
        return format!("{amount} is not on this PC and nobody offers it. Ask for a patch.");
    }
    let who = peer_names(&preview.sources);
    let (has, is) = if preview.sources.len() == 1 { ("has", "is") } else { ("have", "are") };
    format!("{who} {has} the {amount} you need but {is} not reachable.")
}

#[cfg(test)]
mod tests {
    use udm_api::{
        BuildId, CalendarDate, ChangeList, CollectionId, ConflictChoice, DateKind, DateLabel, DiskNeeds, PreviewId,
        Relationship, UpdatePreview, UpdateSource, VersionLabel,
    };

    use super::*;

    fn label(title: &str) -> VersionLabel {
        let date = CalendarDate::new(2026, 12, 28).expect("valid");
        VersionLabel {
            build: BuildId([1; 32]),
            title: Some(title.into()),
            date: DateLabel { kind: DateKind::Released, date, confidence: None },
        }
    }

    fn preview() -> UpdatePreview {
        UpdatePreview {
            id: PreviewId(1),
            source: UpdateSource::Version { item: CollectionId::new(), build: BuildId([2; 32]) },
            item_name: "Meridian".into(),
            from: Some(label("V1.4.1")),
            to: label("V1.4.2"),
            relationship: Relationship::Unknown,
            notes: None,
            sources: Vec::new(),
            download_bytes: 100,
            full_size: 1000,
            reused_bytes: 900,
            estimated_seconds: Some(5),
            disk: DiskNeeds { peak_temporary: 100, final_change: 0, kept_history: 50, available: 120 },
            added: ChangeList::default(),
            modified: ChangeList::default(),
            removed: ChangeList::default(),
            moved: ChangeList::default(),
            not_restored: ChangeList::default(),
            dropped_packages: Vec::new(),
            conflicts: Vec::new(),
            blocked_by: Vec::new(),
            keep_previous_default: true,
            unavailable_bytes: 0,
        }
    }

    fn choices(keep_previous: bool) -> Choices {
        Choices { keep_previous, conflicts: ConflictChoice::Stop }
    }

    #[test]
    fn a_change_of_add_ons_asks_about_what_was_changed_here() {
        let mut preview = preview();
        let conflict = |reason| udm_api::Conflict { path: udm_api::RelPath::parse("a").expect("valid"), reason };
        preview.conflicts = vec![conflict(udm_api::ConflictReason::ModifiedLocally)];
        assert_eq!(conflicts_title(&preview), "1 file of yours is in the way", "another change, another question");
        preview.source = UpdateSource::Profile { item: CollectionId::new(), profile: None };
        assert_eq!(conflicts_title(&preview), "1 file was changed here");
        assert_eq!(conflicts_text(&preview), "Keep a copy of a as it is now?");
        preview.conflicts.push(conflict(udm_api::ConflictReason::ModifiedLocally));
        assert_eq!(conflicts_text(&preview), "Keep copies of a and a as they are now?");
        preview.conflicts.push(conflict(udm_api::ConflictReason::ModifiedLocally));
        assert!(conflicts_text(&preview).ends_with("See Details for their names."));
        preview.conflicts.truncate(1);
        preview.conflicts.push(conflict(udm_api::ConflictReason::UntrackedInTheWay));
        assert_eq!(conflicts_title(&preview), "2 files of yours are in the way");
        assert_eq!(conflicts_text(&preview), "a and a");
    }

    #[test]
    fn what_cannot_be_put_back_is_said_with_what_helps() {
        assert_eq!(not_restored_title(1), "1 file cannot be put back as it was");
        assert_eq!(not_restored_title(3), "3 files cannot be put back as they were");
        assert!(not_restored_help(Some("Steam")).contains("Let Steam check"));
        assert!(not_restored_help(None).contains("repair or reinstall the program"));
    }

    #[test]
    fn keeping_the_previous_version_counts_against_the_space() {
        let preview = preview();
        assert_eq!(blocker(&preview, choices(true)), Some(Blocker::Space));
        assert_eq!(blocker(&preview, choices(false)), None);
    }

    #[test]
    fn restoring_loses_edits_and_replacing_does_so_when_asked() {
        let mut preview = preview();
        let overwrite = Choices { keep_previous: true, conflicts: ConflictChoice::Overwrite };
        assert!(!loses_edits(&preview, overwrite), "there is nothing to replace");
        preview.conflicts = vec![udm_api::Conflict {
            path: udm_api::RelPath::parse("a").expect("valid"),
            reason: udm_api::ConflictReason::ModifiedLocally,
        }];
        assert!(loses_edits(&preview, overwrite));
        assert!(!loses_edits(&preview, Choices { conflicts: ConflictChoice::KeepCopies, ..overwrite }));

        preview.conflicts.clear();
        preview.source = UpdateSource::Restore { item: CollectionId::new() };
        assert!(loses_edits(&preview, choices(true)), "a restore keeps nothing");
    }

    #[test]
    fn a_way_out_is_suggested_only_where_it_can_be_chosen() {
        let mut preview = preview();
        let suggests = |preview: &UpdatePreview| {
            space_shortage(preview, true).is_some_and(|text| text.contains("Not keeping the previous version"))
        };
        assert!(suggests(&preview));
        assert_eq!(space_shortage(&preview, false), None);
        preview.source = UpdateSource::Restore { item: CollectionId::new() };
        assert!(space_shortage(&preview, true).is_some());
        assert!(!suggests(&preview));
    }

    #[test]
    fn an_empty_folder_has_no_previous_version() {
        let mut preview = preview();
        assert!(can_choose_history(&preview));
        preview.from = None;
        assert!(!can_choose_history(&preview));
        assert_eq!(relationship_line(&preview), None);
        assert_eq!(action_label(&preview, None), "Get it");
        assert_eq!(now_line(&preview, None), "The folder is empty");
    }

    #[test]
    fn running_programs_missing_data_and_conflicts_block() {
        let mut blocked = preview();
        blocked.blocked_by = vec!["game.exe".into()];
        assert_eq!(blocker(&blocked, choices(false)), Some(Blocker::Programs));
        let mut missing = preview();
        missing.unavailable_bytes = 10;
        assert_eq!(blocker(&missing, choices(false)), Some(Blocker::Unavailable));
        let mut conflicted = preview();
        conflicted.conflicts = vec![udm_api::Conflict {
            path: udm_api::RelPath::parse("a").expect("valid"),
            reason: udm_api::ConflictReason::ModifiedLocally,
        }];
        assert_eq!(blocker(&conflicted, choices(false)), Some(Blocker::Conflicts));
        let keep = Choices { keep_previous: false, conflicts: ConflictChoice::KeepCopies };
        assert_eq!(blocker(&conflicted, keep), None);
    }

    #[test]
    fn only_evidence_makes_something_newer() {
        let mut preview = preview();
        assert_eq!(action_label(&preview, None), "Get it");
        assert_eq!(title(&preview, None), "Get V1.4.2");
        assert_eq!(relationship_line(&preview).as_deref(), Some("It is not known which of these is newer."));
        preview.download_bytes = 0;
        assert_eq!((action_label(&preview, None), title(&preview, None)), ("Switch", "Switch to V1.4.2".into()));
        preview.relationship = Relationship::Older(udm_core::version::RelationBasis::Person);
        assert_eq!((action_label(&preview, None), title(&preview, None)), ("Go back", "Go back to V1.4.2".into()));
        preview.relationship = Relationship::Newer(udm_core::version::RelationBasis::ReleaseHistory);
        assert_eq!((action_label(&preview, None), title(&preview, None)), ("Update", "Update to V1.4.2".into()));
        assert_eq!(now_line(&preview, None), "Meridian is V1.4.1 now");
        assert_eq!(becomes_line(&preview), "Meridian becomes V1.4.2");
        assert_eq!(done_title(&preview), "Meridian is now V1.4.2");
        assert_eq!(keep_label(&preview), "Keep V1.4.1 so I can come back (50 B)");
        assert_eq!(not_kept_line(&preview), "Without this, V1.4.1 is gone from this PC.");
        preview.to.title = None;
        assert_eq!(title(&preview, None), "Update");
    }

    #[test]
    fn a_profile_switch_names_the_profile() {
        let mut preview = preview();
        preview.source = UpdateSource::Profile { item: CollectionId::new(), profile: None };
        assert_eq!(title(&preview, None), "Go back to original files");
        assert_eq!(relationship_line(&preview), None);

        let profile = |id, name: &str, is_active| ProfileInfo {
            id,
            name: name.into(),
            packages: Vec::new(),
            is_active,
            needs_apply: false,
            overlaps: Vec::new(),
        };
        let (photo, textures) = (ProfileId::new(), ProfileId::new());
        let profiles = [profile(photo, "Photo mode", false), profile(textures, "HD textures", true)];
        let switch = Switch::between(&profiles, Some(photo));
        assert_eq!(switch, Switch { from: "HD textures".into(), to: "Photo mode".into(), within: false });
        preview.source = UpdateSource::Profile { item: CollectionId::new(), profile: Some(photo) };
        assert_eq!(title(&preview, Some(&switch)), "Switch to Photo mode");
        assert_eq!(now_line(&preview, Some(&switch)), "Meridian uses HD textures now");
        let none = Switch { from: ORIGINAL.into(), to: ORIGINAL.into(), within: false };
        assert_eq!(Switch::between(&profiles[..1], None), none);

        // An add-on switched off in the profile in use is not a switch of profile.
        let switch = Switch::between(&profiles, Some(textures));
        preview.source = UpdateSource::Profile { item: CollectionId::new(), profile: Some(textures) };
        preview.modified.count = 34;
        assert_eq!(title(&preview, Some(&switch)), "Apply changes to HD textures");
        assert_eq!(action_label(&preview, Some(&switch)), "Apply");
        assert!(now_line(&preview, Some(&switch)).ends_with("files change in Meridian"));
    }

    #[test]
    fn the_bar_always_adds_up_to_the_full_size() {
        let mut preview = preview();
        assert_eq!(plan(&preview), Plan { here: 900, download: 100, from_file: 0 });
        preview.download_bytes = 5000;
        assert_eq!(plan(&preview), Plan { here: 0, download: 1000, from_file: 0 });
        preview.source = UpdateSource::Patch { file: "a.udmpatch".into(), folder: "D:/x".into() };
        assert_eq!(plan(&preview), Plan { here: 900, download: 0, from_file: 100 });
    }

    #[test]
    fn sizes_are_said_honestly() {
        assert_eq!(size_change(-2048), "2.0 KB smaller");
        assert_eq!(size_change(0), "the same size");
    }

    #[test]
    fn one_notice_is_shown_and_the_most_urgent_one() {
        let mut preview = preview();
        preview.dropped_packages = vec!["Old HUD".into()];
        assert_eq!(issue(&preview, choices(false)), Some(Issue::DroppedAddons));
        preview.conflicts = vec![udm_api::Conflict {
            path: udm_api::RelPath::parse("a").expect("valid"),
            reason: udm_api::ConflictReason::ModifiedLocally,
        }];
        let keep = Choices { keep_previous: false, conflicts: ConflictChoice::KeepCopies };
        assert_eq!(issue(&preview, keep), Some(Issue::Conflicts), "the choice stays in view");
        assert_eq!(issue(&preview, choices(true)), Some(Issue::Space));
        preview.blocked_by = vec!["game.exe".into()];
        assert_eq!(issue(&preview, choices(true)), Some(Issue::Programs));
    }
}
