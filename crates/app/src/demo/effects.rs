//! What finishing a job does to the sample world.

use udm_api::*;

use super::jobs::Effect;
use super::seed::{self, GB, NOW, Trouble, path};
use super::state::{State, is_removable, not_found, offered_or_gone};

impl State {
    pub(super) fn apply(&mut self, effect: Effect, events: &mut Vec<Event>) -> Result<JobOutcome> {
        Ok(match effect {
            Effect::Preview(source) => {
                let preview = self.preview(*source)?;
                self.previews.insert(preview.id.0, preview.clone());
                JobOutcome::Preview(Box::new(preview))
            }
            Effect::Install { preview, keep_previous } => {
                let item = self.previews.get(&preview.0).and_then(|preview| self.target(&preview.source));
                let summary = self.install(preview, keep_previous, events)?;
                self.copies.is_due = item;
                JobOutcome::Installed(summary)
            }
            Effect::Scan(id) => {
                let copied = self.has_copy(&self.items[self.index(id)?]);
                let item = self.item_mut(id)?;
                let changed = item.trouble == Trouble::Changed || item.trouble == Trouble::Preparing;
                if changed {
                    // What a launcher replaced is gone unless it was copied.
                    let launcher = item.trouble == Trouble::Changed && item.info.origin.is_some();
                    let size = item.info.size;
                    for version in &mut item.versions {
                        let was_current = version.is_current;
                        version.is_current = false;
                        version.availability = Availability::Offline;
                        // Nobody has said how what was just found compares with any.
                        (version.relationship, version.order_from) = (Relationship::Unknown, None);
                        if launcher && was_current {
                            match copied {
                                true => version.kept_bytes = size,
                                false => version.availability = Availability::Unavailable,
                            }
                        }
                    }
                    let index = item.versions.len() as u8;
                    let mut recorded = seed::version(100, index, None, item.info.size);
                    recorded.is_current = true;
                    recorded.relationship = Relationship::Same;
                    recorded.availability = Availability::Installed;
                    recorded.dates.first_seen = NOW;
                    recorded.dates.scanned = Some(NOW);
                    item.info.version = Some(recorded.label());
                    item.versions.insert(0, recorded);
                }
                (item.trouble, item.wrote) = (Trouble::None, None);
                item.last_checked = Some(NOW);
                item.info.history_bytes = item.versions.iter().map(|v| v.kept_bytes).sum();
                let build = item.current().map_or(seed::build(0, 0), |v| v.build);
                self.copies.is_due = Some(id);
                JobOutcome::Scanned { changed, build }
            }
            Effect::LeaveOut(id, patterns) => {
                let item = self.item_mut(id)?;
                item.patterns = patterns;
                if let Some(pattern) = item.wrote.and_then(|wrote| wrote.pattern) {
                    let out = item.patterns.iter().any(|known| known == pattern);
                    item.trouble = if out { Trouble::None } else { Trouble::Changed };
                }
                item.last_checked = Some(NOW);
                JobOutcome::Done
            }
            Effect::Check(id) => {
                let item = self.item_mut(id)?;
                item.last_checked = Some(NOW);
                let (modified, extra) = match item.trouble {
                    Trouble::Changed => (
                        vec![path("data/settings.ini"), path("data/levels/harbour.map")],
                        vec![path("saves/slot1.sav")],
                    ),
                    // Damage that nothing but a full check finds.
                    _ if item.damaged => (vec![path(&item.info.name)], Vec::new()),
                    _ => Default::default(),
                };
                JobOutcome::Checked(CheckReport {
                    checked_files: item.info.file_count,
                    checked_bytes: item.info.size,
                    modified,
                    missing: Vec::new(),
                    extra,
                })
            }
            Effect::Relocate(id, new_path) => {
                let item = self.item_mut(id)?;
                item.info.path = new_path;
                item.trouble = Trouble::None;
                JobOutcome::Done
            }
            Effect::Recover(transaction) => {
                let at = self
                    .interrupted
                    .iter()
                    .position(|u| u.id == transaction)
                    .ok_or_else(|| Error::new(ErrorKind::NotFound, "no such interrupted update"))?;
                if let Some(id) = self.interrupted.remove(at).item {
                    self.item_mut(id)?.trouble = Trouble::None;
                }
                events.push(Event::LibraryChanged);
                JobOutcome::Done
            }
            Effect::Patch(request) if self.identical(&request) => JobOutcome::NothingToPatch,
            Effect::Patch(request) => {
                // Whoever opens it reads what was typed.
                self.patched.push((request.output.clone(), request.label, request.notes));
                JobOutcome::PatchCreated(PatchSummary {
                    path: request.output,
                    patch_bytes: GB * 14 / 10,
                    full_size: 48 * GB,
                    changed_files: 37,
                })
            }
            Effect::PreviewImport(item, from) => JobOutcome::ImportPreview(Box::new(self.import_preview(item, from)?)),
            Effect::Import(request) => JobOutcome::PackageImported(self.import(request, events)?),
            Effect::Export(output) => JobOutcome::Exported(output),
            Effect::Share(id, audiences) => {
                let item = self.item_mut(id)?;
                item.uploads_allowed = true;
                for audience in audiences {
                    if !item.audiences.contains(&audience) {
                        item.audiences.push(audience);
                    }
                }
                events.push(Event::SharingChanged);
                events.push(Event::LibraryChanged);
                JobOutcome::Done
            }
            Effect::CleanUp(only) => {
                let freed_bytes = self.cleanup(only).freed_bytes;
                for item in self.items.iter_mut().filter(|item| only.is_none_or(|id| id == item.info.id)) {
                    for version in item.versions.iter_mut().filter(|v| is_removable(v)) {
                        offered_or_gone(version);
                    }
                    item.info.history_bytes = item.versions.iter().map(|v| v.kept_bytes).sum();
                }
                self.remove_left_copies(only);
                if only.is_none() {
                    self.temporary_bytes = 0;
                }
                events.push(Event::StorageChanged);
                events.push(Event::LibraryChanged);
                JobOutcome::CleanedUp { freed_bytes }
            }
            Effect::RemoveKept(id, build) => {
                let item = self.item_mut(id)?;
                let version = item.versions.iter_mut().find(|v| v.build == build).ok_or_else(not_found)?;
                let freed_bytes = version.kept_bytes;
                offered_or_gone(version);
                version.pinned = false;
                item.info.history_bytes = item.versions.iter().map(|v| v.kept_bytes).sum();
                events.push(Event::StorageChanged);
                events.push(Event::LibraryChanged);
                JobOutcome::CleanedUp { freed_bytes }
            }
            Effect::KeepCopy(id) => {
                self.copied(id);
                let version = self.items[self.index(id)?].current().ok_or_else(not_found)?;
                JobOutcome::CopyKept(version.label())
            }
            Effect::Invitation(invitation) => {
                self.accept(invitation)?;
                events.push(Event::SharingChanged);
                JobOutcome::Done
            }
            Effect::AppCheck => {
                self.app_update.last_checked = Some(NOW);
                self.app_update.state = AppUpdateState::Available {
                    version: "0.2.0".into(),
                    notes: "Faster comparing of large folders.".into(),
                    bytes: 18 * seed::MB,
                };
                events.push(Event::AppUpdateChanged);
                JobOutcome::Done
            }
            Effect::AppInstall => {
                self.app_update.state = AppUpdateState::ReadyToInstall {
                    version: "0.2.0".into(),
                    notes: "Faster comparing of large folders.".into(),
                };
                events.push(Event::AppUpdateChanged);
                JobOutcome::Done
            }
            Effect::Summary(summary) => JobOutcome::Installed(summary),
            Effect::Nothing => JobOutcome::Done,
        })
    }
}
