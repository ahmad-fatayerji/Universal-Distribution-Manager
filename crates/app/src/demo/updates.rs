//! Previews and installs in the sample world. Which version is asked for
//! decides which situation is shown: conflicts, too little space, missing data,
//! going back, or nothing to do.

use std::path::Path;

use udm_api::*;

use super::seed::{self, DISK_FREE, GB, Item, MB, NOW, Trouble, path};
use super::state::{State, not_found, offered_or_gone, title_of};

fn changes(count: u64, bytes: u64, examples: &[&str]) -> ChangeList {
    ChangeList { count, bytes, examples: examples.iter().map(|text| path(text)).collect() }
}

/// A few files whose local content would be lost.
fn conflicts() -> Vec<Conflict> {
    vec![
        Conflict { path: path("data/settings.ini"), reason: ConflictReason::ModifiedLocally },
        Conflict { path: path("mods/readme.txt"), reason: ConflictReason::UntrackedInTheWay },
    ]
}

/// The version that the sample patch files lead to.
pub fn patched_version() -> VersionInfo {
    seed::version(0, 1, Some("V1.4.2"), 48 * GB + 600 * MB)
}

/// A patch with "other" in its name starts from a version that no folder has now.
pub fn for_nobody(patch: &Path) -> bool {
    title_of(patch).to_lowercase().contains("other")
}

impl State {
    pub fn preview(&mut self, source: UpdateSource) -> Result<UpdatePreview> {
        // A patch also works on a folder that is not in the library.
        let item = self.target(&source);
        let blocked_by = item.and_then(|id| self.item_mut(id).ok()?.blocked_by.take());
        let item = item.map(|id| self.index(id)).transpose()?.map(|at| &self.items[at]);
        if matches!(&source, UpdateSource::Patch { file, .. } if for_nobody(file)) {
            return Err(Error::new(ErrorKind::IncompatibleBase, "the patch starts from another version"));
        }
        let known = |build| item.and_then(|item| item.versions.iter().find(|v| v.build == build)).cloned();
        let target = match &source {
            UpdateSource::Version { build, .. } => Some(known(*build).ok_or_else(not_found)?),
            UpdateSource::Patch { .. } => {
                let patched = match item {
                    Some(item) if item.info.name == "Hollow Reach" => {
                        seed::version(1, 1, Some("Build 2240"), item.info.size + 200 * MB)
                    }
                    _ => patched_version(),
                };
                Some(known(patched.build).unwrap_or(patched))
            }
            UpdateSource::Profile { .. } | UpdateSource::Restore { .. } => None,
        };
        let installed = item.and_then(Item::current).map(VersionInfo::label);
        let from = match item {
            // An empty or new folder has no version yet.
            Some(item) => installed.filter(|_| item.info.size > 0),
            None => Some(seed::version(0, 0, None, 48 * GB).label()),
        };
        let name = match (item, &source) {
            (Some(item), _) => item.info.name.clone(),
            (None, UpdateSource::Patch { folder, .. }) => title_of(folder),
            (None, _) => String::new(),
        };
        let installed_bytes = item.map_or(48 * GB, |item| item.info.size);
        let is_new_folder = item.is_some_and(|item| item.info.size == 0);
        let keep_previous =
            item.is_some_and(|item| item.retention != RetentionPolicy::LatestOnly || self.keeps_copy(item));

        self.next_preview += 1;
        let mut preview = UpdatePreview {
            id: PreviewId(self.next_preview),
            source: source.clone(),
            item_name: name,
            to: match &target {
                Some(version) => version.label(),
                None => from.clone().ok_or_else(not_found)?,
            },
            from,
            relationship: target.as_ref().map_or(Relationship::Unknown, |v| v.relationship),
            notes: target.as_ref().and_then(|v| v.notes.as_ref().map(|n| n.value.clone())),
            sources: Vec::new(),
            download_bytes: 0,
            full_size: target.as_ref().map_or(installed_bytes, |v| v.full_size),
            reused_bytes: 0,
            estimated_seconds: None,
            disk: DiskNeeds { available: DISK_FREE, ..DiskNeeds::default() },
            added: ChangeList::default(),
            modified: ChangeList::default(),
            removed: ChangeList::default(),
            moved: ChangeList::default(),
            not_restored: ChangeList::default(),
            dropped_packages: Vec::new(),
            conflicts: Vec::new(),
            blocked_by: blocked_by.into_iter().map(Into::into).collect(),
            keep_previous_default: keep_previous && !is_new_folder,
            unavailable_bytes: 0,
        };

        match (&source, &target) {
            (_, Some(version)) if version.is_current => {
                preview.relationship = Relationship::Same;
                preview.reused_bytes = preview.full_size;
                return Ok(preview);
            }
            (UpdateSource::Profile { profile, .. }, _) => {
                preview.modified = changes(34, 180 * MB, &["textures/fog.dds"]);
                match profile {
                    // Back to the original files: two originals are lost, and those
                    // files are not changed.
                    None => {
                        preview.modified = changes(32, 168 * MB, &["textures/fog.dds"]);
                        preview.not_restored = changes(2, 12 * MB, &["textures/sky.dds", "textures/road.dds"]);
                    }
                    // A file that an add-on's program wrote to since.
                    Some(active) if item.is_some_and(|item| item.is_waiting(*active)) => {
                        preview.conflicts = vec![Conflict {
                            path: path("shaders/lighting.ini"),
                            reason: ConflictReason::ModifiedLocally,
                        }];
                    }
                    Some(_) => {}
                }
                // A switch is about its own files.
                preview.full_size = preview.modified.bytes;
            }
            // A single file is the item: there is nothing else to restore.
            (UpdateSource::Restore { .. }, _) => match item {
                Some(item) if item.info.file_count == 1 => {
                    preview.modified = changes(1, 90 * MB, &[item.info.name.as_str()]);
                }
                _ => preview.modified = changes(2, 6 * MB, &["data/settings.ini", "data/levels/harbour.map"]),
            },
            (_, Some(version)) if is_new_folder => {
                preview.sources = version.peers.clone();
                preview.download_bytes = version.full_size;
                preview.added = changes(version.file_count, version.full_size, &["readme.txt", "bin/start.exe"]);
            }
            (_, Some(version)) if version.file_count == 1 => {
                preview.modified =
                    changes(1, version.download_bytes.unwrap_or(version.full_size), &[&preview.item_name]);
                if version.kept_bytes == 0 {
                    preview.download_bytes = version.download_bytes.unwrap_or(0);
                    preview.sources = version.peers.clone();
                }
                if version.availability == Availability::Unavailable {
                    preview.unavailable_bytes = preview.download_bytes;
                }
            }
            (_, Some(version)) => {
                preview.added = changes(12, 420 * MB, &["maps/harbour_night.map", "audio/rain.ogg"]);
                preview.modified = changes(37, GB * 14 / 10, &["bin/game.exe", "data/levels/harbour.map"]);
                preview.removed = changes(3, 60 * MB, &["maps/old_test.map"]);
                preview.moved = changes(5, 110 * MB, &["textures/shared/water.dds"]);
                preview.dropped_packages = item.map_or_else(Vec::new, |item| item.dropped_by(version.build));
                // A patch brings the data along; so does a version that was kept.
                if matches!(source, UpdateSource::Version { .. }) && version.kept_bytes == 0 {
                    preview.download_bytes = version.download_bytes.unwrap_or(0);
                    preview.sources = version.peers.clone();
                }
                if version.availability == Availability::Unavailable {
                    preview.unavailable_bytes = preview.download_bytes;
                }
                if version.title() == "December Update" {
                    preview.conflicts = conflicts();
                }
                // The version with the disputed date also needs too much space.
                if !version.conflicts.is_empty() {
                    preview.disk.available = 6 * GB;
                    preview.modified.bytes = 4 * GB;
                }
            }
            (_, None) => return Err(not_found()),
        }
        let written = preview.added.bytes + preview.modified.bytes;
        preview.reused_bytes = preview.full_size.saturating_sub(written);
        preview.estimated_seconds = Some(preview.download_bytes / (24 * MB) + written / (200 * MB) + 5);
        preview.disk.peak_temporary = preview.download_bytes + written;
        preview.disk.final_change = match &source {
            // Files of the same size take the place of others.
            UpdateSource::Profile { .. } => 0,
            _ => preview.full_size as i64 - installed_bytes as i64,
        };
        // The real amount whether or not keeping is the default. A restore or a
        // change of profile keeps nothing: the originals are stored already.
        let replaces_version = matches!(source, UpdateSource::Version { .. } | UpdateSource::Patch { .. });
        preview.disk.kept_history = if replaces_version && !is_new_folder { preview.modified.bytes } else { 0 };
        Ok(preview)
    }

    pub fn install(&mut self, id: PreviewId, keep_previous: bool, events: &mut Vec<Event>) -> Result<InstallSummary> {
        let preview = self
            .previews
            .remove(&id.0)
            .ok_or_else(|| Error::new(ErrorKind::SourceChanged, "this preview is no longer current"))?;
        let summary = InstallSummary {
            downloaded_bytes: preview.download_bytes,
            reused_bytes: preview.reused_bytes,
            full_size: preview.full_size,
            seconds: preview.estimated_seconds.unwrap_or(5),
            // Zero where nothing is kept: a new folder, a restore, a profile.
            kept_previous: keep_previous && preview.disk.kept_history > 0,
        };
        match &preview.source {
            UpdateSource::Version { item, build } => {
                self.item_mut(*item)?.activate(*build, preview.relationship, keep_previous);
            }
            UpdateSource::Patch { folder, .. } => {
                // Outside the library only the folder changes, and nothing here.
                if let Some(id) = self.at_path(folder) {
                    let item = self.item_mut(id)?;
                    if !item.versions.iter().any(|v| v.build == preview.to.build) {
                        item.versions.push(patched_version());
                    }
                    item.activate(preview.to.build, preview.relationship, keep_previous);
                }
            }
            UpdateSource::Profile { item, profile } => {
                let item = self.item_mut(*item)?;
                for candidate in &mut item.profiles {
                    candidate.is_active = Some(candidate.id) == *profile;
                }
                item.apply_addons();
                item.refresh_addons();
            }
            UpdateSource::Restore { item } => {
                let item = self.item_mut(*item)?;
                item.trouble = Trouble::None;
                item.damaged = false;
            }
        }
        events.push(Event::LibraryChanged);
        events.push(Event::StorageChanged);
        Ok(summary)
    }
}

impl Item {
    /// Makes `build` the installed version. `relationship` is what it was to the
    /// one installed until now.
    fn activate(&mut self, build: BuildId, relationship: Relationship, keep_previous: bool) {
        let previous = self.current().map(|v| v.build);
        let order_from = self.versions.iter().find(|v| v.build == build).and_then(|v| v.order_from.clone());
        // An empty folder is not a version worth remembering.
        self.versions.retain(|v| !v.is_current || v.full_size > 0);
        for version in &mut self.versions {
            // The order of the others was known relative to the previous one: what
            // came before it comes before everything newer, and the other way round.
            version.relationship = match (relationship, version.relationship) {
                (Relationship::Newer(basis), _) if Some(version.build) == previous => Relationship::Older(basis),
                (Relationship::Older(basis), _) if Some(version.build) == previous => Relationship::Newer(basis),
                (other, _) if Some(version.build) == previous => other,
                (Relationship::Newer(_), known @ Relationship::Older(_))
                | (Relationship::Older(_), known @ Relationship::Newer(_)) => known,
                _ => Relationship::Unknown,
            };
            if Some(version.build) == previous {
                version.order_from = order_from.clone();
            } else if version.relationship == Relationship::Unknown {
                version.order_from = None;
            }
            if version.is_current {
                version.is_current = false;
                offered_or_gone(version);
                if keep_previous {
                    version.kept_bytes = 2 * GB;
                    version.download_bytes = Some(0);
                    version.availability = Availability::Offline;
                }
            }
            if version.build == build {
                version.is_current = true;
                version.relationship = Relationship::Same;
                version.order_from = None;
                version.availability = Availability::Installed;
                version.dates.installed = Some(NOW);
                self.info.size = version.full_size;
                self.info.file_count = version.file_count;
                self.info.version = Some(version.label());
            }
        }
        self.info.history_bytes = self.versions.iter().map(|v| v.kept_bytes).sum();
        self.info.last_changed = NOW;
        self.trouble = Trouble::None;
        self.refit_addons(build);
        self.apply_addons();
    }
}
