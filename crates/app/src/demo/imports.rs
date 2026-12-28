//! What an add-on would consist of, and capturing it. Which source is picked,
//! and what its path is called, decides what is shown.

use std::path::Path;

use udm_api::*;

use super::seed::{self, MB, Trouble};
use super::state::{State, not_found, title_of};

/// Path, what happens to it, size, and whether it looks private.
type Sample = (&'static str, ImportChange, u64, bool);

/// Files laid over the original ones: additions and replacements only.
const LAID_OVER: [Sample; 7] = [
    ("config/settings.ini", ImportChange::Replaced, 6 << 10, true),
    ("data/levels/harbour.map", ImportChange::Replaced, 38 * MB, false),
    ("readme.txt", ImportChange::Added, 4 << 10, false),
    ("saves/slot1.sav", ImportChange::Added, 2 * MB, true),
    ("textures/night/stars.dds", ImportChange::Added, 22 * MB, false),
    ("textures/sky.dds", ImportChange::Replaced, 180 * MB, false),
    ("ui/hud.pak", ImportChange::Replaced, 14 * MB, false),
];

/// A whole copy also shows what is missing from it.
const MISSING: Sample = ("maps/intro.bik", ImportChange::Removed, 96 * MB, false);

/// The same files that a check of a changed folder reports.
const CHANGED_HERE: [Sample; 3] = [
    ("data/levels/harbour.map", ImportChange::Replaced, 38 * MB, false),
    ("data/settings.ini", ImportChange::Replaced, 6 << 10, true),
    ("saves/slot1.sav", ImportChange::Added, 2 * MB, true),
];

const INSIDE_A_FILE: [Sample; 2] = [
    ("textures/clouds.dds", ImportChange::Added, 24 * MB, false),
    ("textures/sky.dds", ImportChange::Replaced, 180 * MB, false),
];

fn files(samples: impl IntoIterator<Item = Sample>) -> Vec<ImportFile> {
    let mut files: Vec<ImportFile> = samples
        .into_iter()
        .map(|(path, change, bytes, looks_private)| ImportFile { path: seed::path(path), change, bytes, looks_private })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// A folder or copy called "unchanged" holds nothing that is different.
fn unchanged(folder: &Path) -> bool {
    title_of(folder).to_lowercase().contains("unchanged")
}

fn stem(path: &Path) -> String {
    path.file_stem().map_or_else(|| title_of(path), |stem| stem.to_string_lossy().into_owned())
}

impl State {
    pub(super) fn import_preview(&mut self, item: CollectionId, from: PackageSource) -> Result<ImportPreview> {
        let here = &self.items[self.index(item)?];
        let (suggested_name, files) = match &from {
            PackageSource::Folder(path) if !unchanged(path) => (stem(path), files(LAID_OVER)),
            PackageSource::ModifiedCopy(path) if !unchanged(path) => {
                (stem(path), files(LAID_OVER.into_iter().chain([MISSING])))
            }
            PackageSource::Folder(path) | PackageSource::ModifiedCopy(path) => (stem(path), Vec::new()),
            PackageSource::CurrentChanges => {
                let changed = match here.trouble {
                    Trouble::Changed => files(CHANGED_HERE),
                    _ if here.damaged => vec![ImportFile {
                        path: seed::path(&here.info.name),
                        change: ImportChange::Replaced,
                        bytes: here.info.size,
                        looks_private: false,
                    }],
                    _ => Vec::new(),
                };
                ("My changes".into(), changed)
            }
            PackageSource::File(path) => {
                if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("udmaddon")) {
                    return Err(Error::new(ErrorKind::Malformed, "not an add-on file"));
                }
                (stem(path), files(INSIDE_A_FILE))
            }
        };
        Ok(ImportPreview { item, from, suggested_name, files })
    }

    /// Stores what the preview shows, without what was left out.
    pub(super) fn import(&mut self, request: ImportPackage, events: &mut Vec<Event>) -> Result<PackageId> {
        let mut preview = self.import_preview(request.item, request.from)?;
        // An add-on file is taken as it is.
        if !matches!(preview.from, PackageSource::File(_)) {
            preview.files.retain(|file| !request.leave_out.contains(&file.path));
        }
        if preview.files.is_empty() {
            return Err(Error::new(ErrorKind::Malformed, "there is nothing to put into the add-on"));
        }
        let count = |change| preview.files.iter().filter(|file| file.change == change).count() as u64;
        let stored = preview.files.iter().filter(|file| file.change != ImportChange::Removed);
        let package = PackageInfo {
            id: PackageId::new(),
            name: request.name,
            version: None,
            notes: String::new(),
            added: count(ImportChange::Added),
            replaced: count(ImportChange::Replaced),
            removed: count(ImportChange::Removed),
            stored_bytes: stored.map(|file| file.bytes).sum(),
            fit: PackageFit::Fits,
            used_by: Vec::new(),
        };
        let id = package.id;
        let item = self.items.iter_mut().find(|item| item.info.id == request.item).ok_or_else(not_found)?;
        item.packages.push(package);
        item.refresh_addons();
        events.push(Event::StorageChanged);
        Ok(id)
    }
}
