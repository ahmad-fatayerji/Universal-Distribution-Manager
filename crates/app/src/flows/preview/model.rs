//! What a preview means in words, and whether it can go ahead.

use udm_api::{
    ConflictChoice, DiskNeeds, ProfileId, ProfileInfo, Relationship, UpdatePreview, UpdateSource, VersionLabel,
    basis_label, format, peer_names,
};

use crate::flows::run::Plan;

/// Names that do not fit in a button.
const LONG_TITLE: usize = 22;

/// What the user decided on the preview.
#[derive(Debug, Clone, Copy)]
pub struct Choices {
    pub keep_previous: bool,
    pub conflicts: ConflictChoice,
}

/// Why the main button cannot be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    Unavailable,
    Space,
    Programs,
    Conflicts,
}

impl Blocker {
    /// Said beside the disabled button.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Unavailable => "Waiting for the missing data",
            Self::Space => "Not enough free space",
            Self::Programs => "Close the programs first",
            Self::Conflicts => "Choose what happens to your files",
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
}

impl Switch {
    pub fn between(profiles: &[ProfileInfo], to: Option<ProfileId>) -> Self {
        let name = |found: Option<&ProfileInfo>, otherwise: &str| {
            found.map_or_else(|| otherwise.to_string(), |profile| profile.name.clone())
        };
        Self {
            from: name(profiles.iter().find(|profile| profile.is_active), ORIGINAL),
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

/// The main button: a verb that says what happens.
pub fn action_label(preview: &UpdatePreview, switch: Option<&Switch>) -> String {
    let named = preview.to.title.as_deref().filter(|title| title.chars().count() <= LONG_TITLE);
    let with_title = |verb: &str, fallback: &str| match named {
        Some(title) => format!("{verb} {title}"),
        None => fallback.to_string(),
    };
    match (&preview.source, preview.relationship) {
        (UpdateSource::Profile { profile: None, .. }, _) => "Go back to original files".into(),
        (UpdateSource::Profile { .. }, _) => match switch.filter(|switch| switch.to.chars().count() <= LONG_TITLE) {
            Some(switch) => format!("Switch to {}", switch.to),
            None => "Switch profile".into(),
        },
        (UpdateSource::Restore { .. }, _) => "Restore my files".into(),
        (UpdateSource::Version { .. }, _) if preview.from.is_none() => "Receive this version".into(),
        (_, Relationship::Older(_)) => with_title("Go back to", "Go back to this version"),
        (_, Relationship::Newer(_)) => with_title("Update to", "Update"),
        (UpdateSource::Patch { .. }, _) => "Apply patch".into(),
        (UpdateSource::Version { .. }, _) if preview.download_bytes > 0 => "Receive this version".into(),
        (UpdateSource::Version { .. }, _) => with_title("Change to", "Change to this version"),
    }
}

/// The headline once it is done.
pub fn done_title(preview: &UpdatePreview, switch: Option<&Switch>) -> String {
    let item = &preview.item_name;
    match (&preview.source, switch, &preview.to.title) {
        (UpdateSource::Profile { profile: Some(_), .. }, Some(switch), _) => format!("{item} now uses {}", switch.to),
        (UpdateSource::Profile { .. }, ..) => format!("{item} has its original files again"),
        (UpdateSource::Restore { .. }, ..) => format!("The files of {item} are restored"),
        (_, _, Some(title)) => format!("{item} is now {title}"),
        (_, _, None) => format!("{item} has the version you chose"),
    }
}

/// How the new version is put together.
pub fn plan(preview: &UpdatePreview) -> Plan {
    Plan::of(&preview.source, preview.full_size, preview.download_bytes, preview.reused_bytes)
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

/// What the change downloads, compared honestly with the full size.
pub fn saving_line(preview: &UpdatePreview) -> String {
    let download = preview.download_bytes;
    if download == 0 {
        return match preview.source {
            UpdateSource::Patch { .. } => "The patch brings everything that is missing. Nothing to download.".into(),
            _ => {
                let written = preview.added.bytes.saturating_add(preview.modified.bytes);
                let effort = match written {
                    0 => String::new(),
                    bytes if bytes < preview.full_size => {
                        format!(" Only {} of {} is written.", format::bytes(bytes), format::bytes(preview.full_size))
                    }
                    bytes => format!(" {} is written.", format::bytes(bytes)),
                };
                format!("Everything needed is already on this PC. Nothing to download.{effort}")
            }
        };
    }
    match format::saved_percent(download, preview.full_size) {
        Some(percent) => format!(
            "You download {} instead of {}, {percent}% less.",
            format::bytes(download),
            format::bytes(preview.full_size)
        ),
        None => format!("This needs a download of almost the full size, {}.", format::bytes(download)),
    }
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
        0 => "The same size".into(),
        change if change > 0 => format!("{amount} larger"),
        _ => format!("{amount} smaller"),
    }
}

/// Who has the data that nobody reachable offers.
pub fn unavailable_advice(preview: &UpdatePreview) -> String {
    let amount = format::bytes(preview.unavailable_bytes);
    if preview.sources.is_empty() {
        return format!("{amount} of this version is not on this PC and nobody offers it. Ask for an offline patch.");
    }
    let who = peer_names(&preview.sources);
    let (has, is) = if preview.sources.len() == 1 { ("has", "is") } else { ("have", "are") };
    format!(
        "{who} {has} the {amount} you need but {is} not reachable. Try again when they are online, or ask for an \
         offline patch."
    )
}

/// The profile view of the direction: the version stays, the add-ons change.
pub fn stays_line(version: &VersionLabel, source: &UpdateSource) -> String {
    let title = version.title.as_deref().unwrap_or("an unknown version");
    match source {
        UpdateSource::Restore { .. } => format!("Your local changes are undone and the files go back to {title}."),
        _ => format!("The version stays {title}. Only add-on files change."),
    }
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
        assert_eq!(action_label(&preview, None), "Receive this version");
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
        assert_eq!(action_label(&preview, None), "Receive this version");
        assert_eq!(relationship_line(&preview).as_deref(), Some("It is not known which of these is newer."));
        preview.relationship = Relationship::Older(udm_core::version::RelationBasis::Person);
        assert_eq!(action_label(&preview, None), "Go back to V1.4.2");
        preview.relationship = Relationship::Newer(udm_core::version::RelationBasis::ReleaseHistory);
        assert_eq!(action_label(&preview, None), "Update to V1.4.2");
        preview.to = label("Experimental Multiplayer Build");
        assert_eq!(action_label(&preview, None), "Update");
    }

    #[test]
    fn a_profile_switch_names_the_profile() {
        let mut preview = preview();
        preview.source = UpdateSource::Profile { item: CollectionId::new(), profile: None };
        assert_eq!(action_label(&preview, None), "Go back to original files");
        assert_eq!(relationship_line(&preview), None);
        assert_eq!(done_title(&preview, None), "Meridian has its original files again");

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
        assert_eq!(switch, Switch { from: "HD textures".into(), to: "Photo mode".into() });
        preview.source = UpdateSource::Profile { item: CollectionId::new(), profile: Some(photo) };
        assert_eq!(action_label(&preview, Some(&switch)), "Switch to Photo mode");
        assert_eq!(done_title(&preview, Some(&switch)), "Meridian now uses Photo mode");
        assert_eq!(Switch::between(&profiles[..1], None), Switch { from: ORIGINAL.into(), to: ORIGINAL.into() });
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
    fn savings_and_sizes_are_said_honestly() {
        let mut preview = preview();
        assert_eq!(saving_line(&preview), "You download 100 B instead of 1000 B, 90% less.");
        preview.download_bytes = 1000;
        assert!(saving_line(&preview).contains("almost the full size"));
        preview.download_bytes = 0;
        preview.modified = ChangeList { count: 2, bytes: 40, examples: Vec::new() };
        assert!(saving_line(&preview).ends_with("Only 40 B of 1000 B is written."));
        assert_eq!(size_change(-2048), "2.0 KB smaller");
        assert_eq!(size_change(0), "The same size");
    }
}
