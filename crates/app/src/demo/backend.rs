//! [`Backend`] over the sample world. Longer rules are with the state they
//! change: `addons`, `history`, `updates`, `jobs`.

use std::path::{Path, PathBuf};

use udm_api::*;
use udm_core::version::{MetadataSource, Resolved};

use super::DemoBackend;
use super::jobs::Effect;
use super::seed::{self, GB, Item, MB, NOW, Trouble};
use super::state::{may_not, name_of, not_found, title_of};
use super::updates::for_nobody;

const OWN_PATTERN: &str = "saves/**";

/// What a game saved while it was played.
fn own_writing(item: &Item) -> LocalChanges {
    let examples = ["saves/profile.sav", "saves/slot1.sav", "saves/slot2.sav"].map(seed::path).to_vec();
    // Only a game's saves can be told from the rest here.
    let leave_out = if item.info.origin.is_none() || item.patterns.iter().any(|pattern| pattern == OWN_PATTERN) {
        Vec::new()
    } else {
        vec![OWN_PATTERN.to_owned()]
    };
    LocalChanges { files: ChangeList { count: 3, bytes: 4 * MB, examples }, leave_out, updated_by: None }
}

impl Backend for DemoBackend {
    fn subscribe(&self) -> EventReceiver {
        self.0.events.subscribe()
    }

    fn library(&self) -> Result<Vec<LibraryItem>> {
        self.read(|s| Ok(s.items.iter().map(|item| s.library_item(item)).collect()))
    }

    fn item(&self, id: CollectionId) -> Result<ItemDetail> {
        self.read(|s| {
            let item = &s.items[s.index(id)?];
            Ok(ItemDetail {
                item: s.library_item(item),
                retention: item.retention,
                copy: s.copy_state(item),
                versions: s.versions_of(item),
                profiles: item.profiles.clone(),
                shared_with: item.audiences.clone(),
                following: item.following,
                last_checked: item.last_checked,
                changes: (item.trouble == Trouble::Changed).then(|| {
                    if item.wrote {
                        own_writing(item)
                    } else {
                        LocalChanges {
                            files: ChangeList {
                                count: 3,
                                bytes: 40 * MB,
                                examples: ["data/levels/harbour.map", "data/settings.ini", "saves/slot1.sav"]
                                    .map(seed::path)
                                    .to_vec(),
                            },
                            leave_out: vec!["saves/**".into()],
                            updated_by: item.info.origin.clone(),
                        }
                    }
                }),
            })
        })
    }

    fn inspect_path(&self, path: &Path) -> Result<FolderSuggestion> {
        self.read(|s| {
            let text = path.to_string_lossy().to_ascii_lowercase();
            let already_added = s.items.iter().find(|i| i.info.path == path).map(|i| i.info.id);
            // The sample world has no disk: the name says what would be there.
            let name = title_of(path).to_lowercase();
            // Nor is anything where a folder that somebody shares could go.
            let to_come = s.shared.iter().any(|shared| {
                name.starts_with(&shared.name.to_lowercase()) && shared.suggested_match.as_deref() != Some(path)
            });
            if already_added.is_none() && (to_come || text.contains("missing") || text.contains("nowhere")) {
                return Err(Error::new(ErrorKind::NotFound, "nothing at this path"));
            }
            Ok(FolderSuggestion {
                path: path.to_path_buf(),
                name: title_of(path),
                is_file: path.extension().is_some(),
                origin: text.contains("steamapps").then(|| "Steam".into()),
                is_empty: already_added.is_none() && (name.contains("new") || name.contains("empty")),
                already_added,
                suggested_exclusions: vec!["*.log".into(), "saves/**".into()],
            })
        })
    }

    fn free_space(&self, path: &Path) -> Result<u64> {
        self.read(|_| Ok(if path.starts_with("E:/") { 12 * GB } else { 212 * GB }))
    }

    fn add_folder(&self, request: AddFolder) -> Result<(CollectionId, JobId)> {
        self.change(|s, events| {
            if s.items.iter().any(|i| i.info.path == request.path) {
                return Err(Error::new(ErrorKind::Conflict, "this folder is already in the library"));
            }
            let name = name_of(&request.name)?;
            let id = CollectionId::new();
            s.items.push(Item {
                info: LibraryItem {
                    id,
                    name: name.clone(),
                    path: request.path.clone(),
                    status: ItemStatus::Preparing,
                    version: None,
                    size: 2 * GB,
                    file_count: 420,
                    history_bytes: 0,
                    active_profile: None,
                    shared_with: 0,
                    origin: None,
                    active_job: None,
                    last_changed: NOW,
                },
                trouble: Trouble::Preparing,
                versions: Vec::new(),
                profiles: Vec::new(),
                packages: Vec::new(),
                applied: Vec::new(),
                retention: s.settings.default_retention,
                audiences: Vec::new(),
                following: None,
                patterns: request.exclude,
                last_checked: None,
                damaged: false,
                uploads_allowed: false,
                blocked_by: None,
                wrote: false,
            });
            events.push(Event::LibraryChanged);
            let job = s.start(JobKind::Scan, Some(id), name, 4.0, 2 * GB, Effect::Scan(id), events);
            Ok((id, job))
        })
    }

    fn rename_item(&self, id: CollectionId, name: &str) -> Result<()> {
        self.change(|s, events| {
            s.item_mut(id)?.info.name = name_of(name)?;
            events.push(Event::ItemChanged(id));
            Ok(())
        })
    }

    fn relocate_item(&self, id: CollectionId, path: &Path) -> Result<JobId> {
        self.change(|s, events| {
            let name = s.idle_item(id)?.info.name.clone();
            let effect = Effect::Relocate(id, path.to_path_buf());
            Ok(s.start(JobKind::Check, Some(id), name, 2.0, GB, effect, events))
        })
    }

    fn remove_item(&self, id: CollectionId) -> Result<()> {
        self.change(|s, events| {
            s.idle_item(id)?;
            if s.interrupted.iter().any(|update| update.item == Some(id)) {
                let message = "finish or undo the interrupted update before removing this item";
                return Err(Error::new(ErrorKind::RecoveryRequired, message));
            }
            for job in s.jobs.iter_mut().filter(|j| j.info.collection == Some(id) && j.info.state.is_active()) {
                job.cancel(events);
            }
            let at = s.index(id)?;
            s.items.remove(at);
            events.push(Event::LibraryChanged);
            Ok(())
        })
    }

    fn check_files(&self, id: CollectionId) -> Result<JobId> {
        self.change(|s, events| {
            let item = s.idle_item(id)?;
            let (name, size) = (item.info.name.clone(), item.info.size);
            Ok(s.start(JobKind::Check, Some(id), name, 5.0, size, Effect::Check(id), events))
        })
    }

    fn scan(&self, id: CollectionId) -> Result<JobId> {
        self.change(|s, events| {
            let item = s.idle_item(id)?;
            let (name, size) = (item.info.name.clone(), item.info.size);
            Ok(s.start(JobKind::Scan, Some(id), name, 4.0, size, Effect::Scan(id), events))
        })
    }

    fn file_scope(&self, id: CollectionId) -> Result<FileScope> {
        self.read(|s| {
            let item = &s.items[s.index(id)?];
            let excluded = ["saves/slot1.sav", "logs/game.log", "cache/shaders.bin"];
            Ok(FileScope {
                tracked_files: item.info.file_count,
                tracked_bytes: item.info.size,
                patterns: item.patterns.clone(),
                excluded_examples: excluded
                    .iter()
                    .filter(|_| !item.patterns.is_empty())
                    .filter_map(|p| RelPath::parse(p).ok())
                    .collect(),
                excluded_files: if item.patterns.is_empty() { 0 } else { 63 },
                unsupported: vec![("shortcut.lnk".into(), "Links are not followed".into())],
            })
        })
    }

    fn leave_out(&self, id: CollectionId, patterns: Vec<String>) -> Result<JobId> {
        self.change(|s, events| {
            let item = s.idle_item(id)?;
            item.patterns = patterns;
            // What the program wrote is all that differs in such a folder.
            if item.wrote {
                let out = item.patterns.iter().any(|pattern| pattern == OWN_PATTERN);
                item.trouble = if out { Trouble::None } else { Trouble::Changed };
            }
            events.push(Event::ItemChanged(id));
            events.push(Event::LibraryChanged);
            let (name, size) = (item.info.name.clone(), item.info.size);
            Ok(s.start(JobKind::Scan, Some(id), name, 1.0, size, Effect::Scan(id), events))
        })
    }

    fn set_exclusions(&self, id: CollectionId, patterns: Vec<String>) -> Result<JobId> {
        self.change(|s, events| {
            let item = s.idle_item(id)?;
            item.patterns = patterns;
            let (name, size) = (item.info.name.clone(), item.info.size);
            Ok(s.start(JobKind::Scan, Some(id), name, 3.0, size, Effect::Scan(id), events))
        })
    }

    fn discover_games(&self) -> Result<Vec<DiscoveredGame>> {
        self.read(|s| {
            let game = |name: &str| DiscoveredGame {
                name: name.into(),
                path: PathBuf::from(format!("C:\\Program Files (x86)\\Steam\\steamapps\\common\\{name}")),
                launcher: "Steam".into(),
                launcher_version: Some("Build 2231".into()),
                already_added: s.items.iter().any(|item| item.info.name == name),
            };
            Ok(["Hollow Reach", "Tidewater", "Ember Trail"].map(game).to_vec())
        })
    }

    fn preview_update(&self, source: UpdateSource) -> Result<JobId> {
        self.change(|s, events| {
            let item = s.target(&source);
            let name = item.and_then(|id| s.item_mut(id).ok()).map(|i| i.info.name.clone());
            let effect = Effect::Preview(Box::new(source));
            Ok(s.start(JobKind::Preview, item, name.unwrap_or_default(), 0.6, 0, effect, events))
        })
    }

    fn install(&self, request: InstallRequest) -> Result<JobId> {
        self.change(|s, events| {
            let preview = s
                .previews
                .get(&request.preview.0)
                .cloned()
                .ok_or_else(|| Error::new(ErrorKind::SourceChanged, "this preview is no longer current"))?;
            if !preview.conflicts.is_empty() && request.conflicts == ConflictChoice::Stop {
                return Err(Error::new(ErrorKind::Conflict, "local files were changed"));
            }
            if !preview.disk.is_sufficient(request.keep_previous) {
                return Err(Error::new(ErrorKind::InsufficientSpace, "not enough room on D:"));
            }
            if let Some(program) = preview.blocked_by.first() {
                return Err(Error::new(ErrorKind::FileInUse, format!("{program} holds files of this folder open")));
            }
            if preview.unavailable_bytes > 0 {
                return Err(Error::new(ErrorKind::MissingData, "no device offers the data"));
            }
            s.start_install(&preview, request.keep_previous, events)
        })
    }

    fn interrupted_updates(&self) -> Result<Vec<InterruptedUpdate>> {
        self.read(|s| Ok(s.interrupted.clone()))
    }

    fn resolve_interrupted(&self, id: TransactionId, action: RecoveryAction) -> Result<JobId> {
        self.change(|s, events| {
            let update = s.interrupted.iter().find(|u| u.id == id).ok_or_else(not_found)?;
            let (item, name) = (update.item, update.item_name.clone());
            // Continuing and restoring end the same way in the sample world.
            let _ = action;
            let effect = Effect::Recover(id);
            Ok(s.start(JobKind::Recovery, item, name, 4.0, GB, effect, events))
        })
    }

    fn create_patch(&self, request: CreatePatch) -> Result<JobId> {
        self.change(|s, events| {
            let name = s.patch_name(&request.new)?;
            if let PatchBase::KnownVersion { item, build } = &request.base {
                s.version_here(*item, *build)?;
            }
            let effect = Effect::Patch(request);
            Ok(s.start(JobKind::CreatePatch, None, name, 8.0, 14 * GB / 10, effect, events))
        })
    }

    fn inspect_patch(&self, path: &Path) -> Result<PatchInfo> {
        self.read(|s| {
            // So is a patch whose name says it is damaged.
            let damaged = title_of(path).to_lowercase().contains("damaged");
            if damaged || path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("udmpatch")) {
                return Err(Error::new(ErrorKind::Malformed, "not a patch file"));
            }
            // The file's name says who signed it: nobody, or a stranger.
            let file = title_of(path).to_lowercase();
            let publisher = (!file.contains("unsigned")).then(|| match file.contains("stranger") {
                true => PeerRef { id: seed::device(8), name: String::new(), presence: Presence::Offline },
                false => seed::peer(1),
            });
            let made = s.patched.iter().rev().find(|(made, ..)| made == path);
            let (label, notes) = match made {
                Some((_, label, notes)) => (label.clone().or_else(|| Some("V1.4.2".into())), notes.clone()),
                None => (Some("V1.4.2".into()), "Fixes the crash on the harbour map.".into()),
            };
            Ok(PatchInfo {
                path: path.to_path_buf(),
                patch_bytes: 14 * GB / 10,
                full_size: 48 * GB,
                label,
                notes,
                publisher,
                // What the first folder has, or V1.4.0.
                from_build: seed::build(0, if for_nobody(path) { 5 } else { 0 }),
                to_build: seed::build(0, 1),
                added: 12,
                modified: 37,
                removed: 3,
                moved: 5,
                matches: s.items.first().filter(|_| !for_nobody(path)).map(|i| i.info.id).into_iter().collect(),
            })
        })
    }

    fn export_file_list(&self, id: CollectionId, output: &Path) -> Result<JobId> {
        self.change(|s, events| {
            let name = s.item_mut(id)?.info.name.clone();
            let effect = Effect::Export(output.to_path_buf());
            Ok(s.start(JobKind::Export, Some(id), name, 1.0, MB, effect, events))
        })
    }

    fn versions(&self, id: CollectionId) -> Result<Vec<VersionInfo>> {
        self.read(|s| Ok(s.versions_of(&s.items[s.index(id)?])))
    }

    fn edit_version(&self, id: CollectionId, build: BuildId, edit: VersionEdit) -> Result<()> {
        self.change(|s, events| {
            let edited = s.edit_version(id, build, &edit);
            events.push(Event::ItemChanged(id));
            edited
        })
    }

    fn relate_versions(
        &self,
        id: CollectionId,
        subject: BuildId,
        choice: RelationChoice,
        object: BuildId,
    ) -> Result<()> {
        self.change(|s, events| {
            s.relate_versions(id, subject, choice, object)?;
            events.push(Event::ItemChanged(id));
            Ok(())
        })
    }

    fn follow(&self, id: CollectionId, following: Following) -> Result<()> {
        self.change(|s, events| {
            s.item_mut(id)?.following = (following.mode != FollowMode::Off).then_some(following);
            events.push(Event::ItemChanged(id));
            Ok(())
        })
    }

    fn set_retention(&self, id: CollectionId, policy: RetentionPolicy) -> Result<()> {
        self.change(|s, events| {
            s.item_mut(id)?.retention = policy;
            events.push(Event::ItemChanged(id));
            events.push(Event::StorageChanged);
            Ok(())
        })
    }

    fn keep_copy_needs(&self, id: CollectionId) -> Result<CopyNeeds> {
        self.read(|s| {
            let item = &s.items[s.index(id)?];
            let folder = s.settings.history_folder.clone().unwrap_or_else(|| "D:\\UDM".into());
            Ok(CopyNeeds { bytes: item.info.size, free_bytes: seed::DISK_FREE, folder })
        })
    }

    fn set_keep_copy(&self, id: CollectionId, keep: bool) -> Result<()> {
        self.change(|s, events| {
            s.item_mut(id)?;
            match keep {
                true => s.copies.insert(id),
                false => s.copies.remove(&id),
            };
            events.push(Event::ItemChanged(id));
            events.push(Event::StorageChanged);
            Ok(())
        })
    }

    fn set_version_pinned(&self, id: CollectionId, build: BuildId, pinned: bool) -> Result<()> {
        self.change(|s, events| {
            let item = s.item_mut(id)?;
            item.versions.iter_mut().find(|v| v.build == build).ok_or_else(not_found)?.pinned = pinned;
            events.push(Event::ItemChanged(id));
            Ok(())
        })
    }

    fn storage_overview(&self) -> Result<StorageOverview> {
        self.read(|s| {
            let items: Vec<ItemStorage> = s
                .items
                .iter()
                .map(|item| ItemStorage {
                    id: item.info.id,
                    name: item.info.name.clone(),
                    installed_bytes: item.info.size,
                    history_bytes: item.info.history_bytes,
                    profile_bytes: item.packages.iter().map(|p| p.stored_bytes).sum(),
                    // The sample stores nothing, so a copy takes its size.
                    copy_bytes: if s.copies.contains(&item.info.id) { item.info.size } else { 0 },
                    logical_history_bytes: item.versions.iter().filter(|v| v.kept_bytes > 0).map(|v| v.full_size).sum(),
                    kept_versions: item.versions.iter().filter(|v| v.kept_bytes > 0).count() as u32,
                })
                .collect();
            Ok(StorageOverview {
                items,
                database_bytes: 140 * MB,
                temporary_bytes: s.temporary_bytes,
                reclaimable_bytes: s.cleanup(None).freed_bytes,
                disk_free: seed::DISK_FREE,
                disk_total: 2_000 * GB,
            })
        })
    }

    fn preview_cleanup(&self, id: Option<CollectionId>) -> Result<CleanupPreview> {
        self.read(|s| Ok(s.cleanup(id)))
    }

    fn clean_up(&self, id: Option<CollectionId>) -> Result<JobId> {
        self.change(|s, events| {
            let effect = Effect::CleanUp(id);
            let bytes = s.cleanup(id).freed_bytes;
            let subject = match id {
                Some(id) => s.item_mut(id)?.info.name.clone(),
                None => "All folders".into(),
            };
            Ok(s.start(JobKind::CleanUp, id, subject, 3.0, bytes, effect, events))
        })
    }

    fn remove_kept_version(&self, id: CollectionId, build: BuildId) -> Result<JobId> {
        self.change(|s, events| {
            let item = s.idle_item(id)?;
            let name = item.info.name.clone();
            let version = item.versions.iter().find(|v| v.build == build).ok_or_else(not_found)?;
            if version.is_current {
                return Err(Error::new(ErrorKind::Busy, "the installed version cannot be removed"));
            }
            if version.kept_bytes == 0 {
                return Err(Error::new(ErrorKind::NotFound, "no files of this version are kept here"));
            }
            let bytes = version.kept_bytes;
            Ok(s.start(JobKind::CleanUp, Some(id), name, 1.5, bytes, Effect::RemoveKept(id, build), events))
        })
    }

    fn preview_import(&self, item: CollectionId, from: PackageSource) -> Result<JobId> {
        self.change(|s, events| {
            let name = s.item_mut(item)?.info.name.clone();
            let effect = Effect::PreviewImport(item, from);
            Ok(s.start(JobKind::Preview, Some(item), name, 0.8, 0, effect, events))
        })
    }

    fn packages(&self, id: CollectionId) -> Result<Vec<PackageInfo>> {
        self.read(|s| Ok(s.items[s.index(id)?].packages.clone()))
    }

    fn import_package(&self, request: ImportPackage) -> Result<JobId> {
        self.change(|s, events| {
            let item = Some(request.item);
            s.item_mut(request.item)?;
            let name = name_of(&request.name)?;
            Ok(s.start(JobKind::ImportPackage, item, name, 2.0, 64 * MB, Effect::Import(request), events))
        })
    }

    fn export_package(&self, id: PackageId, output: &Path) -> Result<JobId> {
        self.change(|s, events| {
            let name = s
                .items
                .iter()
                .flat_map(|i| &i.packages)
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
                .ok_or_else(not_found)?;
            let effect = Effect::Export(output.to_path_buf());
            Ok(s.start(JobKind::Export, None, name, 2.0, 64 * MB, effect, events))
        })
    }

    fn delete_package(&self, id: PackageId) -> Result<()> {
        self.change(|s, events| {
            events.push(Event::ItemChanged(s.delete_package(id)?));
            events.push(Event::StorageChanged);
            Ok(())
        })
    }

    fn profiles(&self, id: CollectionId) -> Result<Vec<ProfileInfo>> {
        self.read(|s| Ok(s.items[s.index(id)?].profiles.clone()))
    }

    fn create_profile(&self, id: CollectionId, name: &str, packages: &[PackageId]) -> Result<ProfileId> {
        self.change(|s, events| {
            let created = s.create_profile(id, name, packages)?;
            events.push(Event::ItemChanged(id));
            Ok(created)
        })
    }

    fn set_profile_packages(&self, id: ProfileId, packages: Vec<(PackageId, bool)>) -> Result<()> {
        self.change(|s, events| {
            events.push(Event::ItemChanged(s.set_profile_packages(id, packages)?));
            Ok(())
        })
    }

    fn duplicate_profile(&self, id: ProfileId, name: &str) -> Result<ProfileId> {
        self.change(|s, events| {
            let (item, created) = s.duplicate_profile(id, name)?;
            events.push(Event::ItemChanged(item));
            Ok(created)
        })
    }

    fn rename_profile(&self, id: ProfileId, name: &str) -> Result<()> {
        self.change(|s, events| {
            events.push(Event::ItemChanged(s.rename_profile(id, name)?));
            Ok(())
        })
    }

    fn delete_profile(&self, id: ProfileId) -> Result<()> {
        self.change(|s, events| {
            events.push(Event::ItemChanged(s.delete_profile(id)?));
            Ok(())
        })
    }

    fn my_device(&self) -> Result<MyDevice> {
        self.read(|s| Ok(s.me.clone()))
    }

    fn set_display_name(&self, name: &str) -> Result<()> {
        self.change(|s, events| {
            s.me.display_name = name_of(name)?;
            events.push(Event::SharingChanged);
            Ok(())
        })
    }

    fn friends(&self) -> Result<Vec<Friend>> {
        self.read(|s| Ok(s.visible_friends()))
    }

    fn groups(&self) -> Result<Vec<GroupInfo>> {
        self.read(|s| Ok(s.groups.clone()))
    }

    fn create_group(&self, name: &str) -> Result<GroupId> {
        self.change(|s, events| {
            let id = GroupId::new();
            s.groups.push(GroupInfo {
                id,
                name: name_of(name)?,
                my_role: Role::Owner,
                members: vec![GroupMember {
                    device: s.me.id,
                    name: "You".into(),
                    role: Role::Owner,
                    presence: Presence::Direct,
                    is_me: true,
                }],
                shared_items: Vec::new(),
            });
            events.push(Event::SharingChanged);
            Ok(id)
        })
    }

    fn create_invitation(&self, group: Option<GroupId>, role: Role) -> Result<Invitation> {
        self.change(|s, events| {
            let made = s.create_invitation(group, role)?;
            events.push(Event::SharingChanged);
            Ok(made)
        })
    }

    fn invitations(&self) -> Result<Vec<IssuedInvitation>> {
        self.read(|s| Ok(s.invitations()))
    }

    fn invitation(&self, id: InvitationId) -> Result<Invitation> {
        self.read(|s| s.invitation(id))
    }

    fn withdraw_invitation(&self, id: InvitationId) -> Result<()> {
        self.change(|s, events| {
            s.withdraw_invitation(id)?;
            events.push(Event::SharingChanged);
            events.push(Event::OffersChanged);
            Ok(())
        })
    }

    fn inspect_invitation(&self, text: &str) -> Result<InvitationInfo> {
        self.read(|s| s.read_invitation(text))
    }

    fn accept_invitation(&self, text: &str) -> Result<JobId> {
        self.change(|s, events| {
            let invitation = s.read_invitation(text)?;
            // An expired one is taken and fails, as one does whose expiry the
            // other side notices.
            if !invitation.is_expired {
                s.refusal(&invitation)?;
            }
            let subject = invitation.group.clone().unwrap_or_else(|| invitation.from.clone());
            // An invitation that starts with "lost" is accepted here and then
            // never answered.
            let lost = text.contains("udm1-lost");
            let effect = Effect::Invitation(invitation);
            let job = s.start(JobKind::Invitation, None, subject, 2.0, 0, effect, events);
            if lost {
                s.jobs[0].elapsed = -s.jobs[0].duration;
                s.jobs[0].fails = Some((ErrorKind::Network, "no answer from the other side"));
            }
            Ok(job)
        })
    }

    fn set_role(&self, group: GroupId, device: DeviceId, role: Role) -> Result<()> {
        self.change(|s, events| {
            let group = s.group_mut(group)?;
            let mine = group.my_role;
            let member = group.members.iter_mut().find(|m| m.device == device).ok_or_else(not_found)?;
            let gives = if role == Role::Owner { mine == Role::Owner } else { role < mine };
            if mine < Role::Admin || member.role >= mine || !gives {
                return Err(may_not());
            }
            member.role = role;
            // There is one owner, who hands the group on.
            if role == Role::Owner {
                group.my_role = Role::Admin;
                group.members.iter_mut().filter(|m| m.is_me).for_each(|me| me.role = Role::Admin);
            }
            events.push(Event::SharingChanged);
            Ok(())
        })
    }

    fn remove_member(&self, group: GroupId, device: DeviceId) -> Result<()> {
        self.change(|s, events| {
            let group = s.group_mut(group)?;
            let member = group.members.iter().find(|m| m.device == device).ok_or_else(not_found)?;
            if group.my_role < Role::Admin || member.role >= group.my_role {
                return Err(may_not());
            }
            group.members.retain(|m| m.device != device);
            events.push(Event::SharingChanged);
            Ok(())
        })
    }

    fn leave_group(&self, group: GroupId) -> Result<()> {
        self.change(|s, events| {
            let known = s.group_mut(group)?;
            if known.my_role == Role::Owner && known.members.len() > 1 {
                return Err(may_not());
            }
            s.groups.retain(|g| g.id != group);
            events.push(Event::SharingChanged);
            Ok(())
        })
    }

    fn remove_friend(&self, device: DeviceId) -> Result<()> {
        self.change(|s, events| {
            // A block outlives the friendship.
            s.friends.retain(|f| f.id != device || f.blocked);
            s.forget_used_by(device);
            events.push(Event::SharingChanged);
            Ok(())
        })
    }

    fn set_blocked(&self, device: DeviceId, blocked: bool) -> Result<()> {
        self.change(|s, events| {
            s.friends.iter_mut().find(|f| f.id == device).ok_or_else(not_found)?.blocked = blocked;
            events.push(Event::SharingChanged);
            Ok(())
        })
    }

    fn preview_share(&self, id: CollectionId) -> Result<SharePreview> {
        let scope = self.file_scope(id)?;
        self.read(|s| {
            let item = &s.items[s.index(id)?];
            let version = item.current().cloned().ok_or_else(not_found)?;
            let mut audiences: Vec<Audience> =
                s.groups.iter().map(|g| Audience::Group { id: g.id, name: g.name.clone() }).collect();
            audiences.extend(
                s.friends.iter().filter(|f| !f.blocked).map(|f| Audience::Friend { id: f.id, name: f.name.clone() }),
            );
            Ok(SharePreview {
                item: id,
                name: item.info.name.clone(),
                suggested_date: version.dates.released.clone().or_else(|| {
                    Some(Resolved {
                        value: CalendarDate::from_unix(item.info.last_changed)?,
                        confidence: Confidence::Estimate,
                        source: MetadataSource::FileTimes,
                        contributor: None,
                    })
                }),
                suggested_predecessor: item.versions.iter().find(|v| v.kept_bytes > 0).map(VersionInfo::label),
                version,
                scope,
                changed_files: (!item.audiences.is_empty()).then_some(57),
                changed_bytes: (!item.audiences.is_empty()).then_some(19 * GB / 10),
                sensitive: ["saves/slot1.sav", "logs/crash.log"]
                    .iter()
                    .filter_map(|p| RelPath::parse(p).ok())
                    .collect(),
                audiences,
                shared_with: item.audiences.clone(),
                uploads_allowed: item.uploads_allowed,
            })
        })
    }

    fn share(&self, request: ShareRequest) -> Result<JobId> {
        self.change(|s, events| {
            if request.audience.is_empty() || !request.allow_uploads {
                return Err(Error::new(ErrorKind::Unauthorized, "choose who and allow uploads"));
            }
            let item = s.item_mut(request.item)?;
            let (name, size) = (item.info.name.clone(), item.info.size);
            let installed = item.current().map(|v| v.build).ok_or_else(not_found)?;
            // What is official stays in use; sharing goes on with it.
            match s.edit_version(request.item, installed, &request.version) {
                Err(error) if error.kind() != ErrorKind::NotPossible => return Err(error),
                _ => {}
            }
            for version in s.item_mut(request.item)?.versions.iter_mut().filter(|v| v.build == installed) {
                version.channel = Some(request.channel);
            }
            for before in request.follows {
                s.relate_versions(request.item, before, RelationChoice::Older, installed)?;
            }
            if !s.settings.sharing_enabled {
                s.set_sharing(true);
                events.push(Event::SettingsChanged);
            }
            // The design kit is where a share breaks off halfway, once.
            let breaks = name == "Brand Design Kit" && std::mem::take(&mut s.share_breaks);
            let effect = Effect::Share(request.item, request.audience);
            let job = s.start(JobKind::Share, Some(request.item), name, 4.0, size, effect, events);
            if breaks {
                s.jobs[0].fails = Some((ErrorKind::Network, "the connection was lost while sharing"));
            }
            Ok(job)
        })
    }

    fn stop_sharing(&self, id: CollectionId, audience: Audience) -> Result<()> {
        self.change(|s, events| {
            s.item_mut(id)?.audiences.retain(|a| *a != audience);
            events.push(Event::SharingChanged);
            events.push(Event::ItemChanged(id));
            Ok(())
        })
    }

    fn shared_items(&self) -> Result<Vec<SharedItem>> {
        self.read(|s| Ok(s.shared.clone()))
    }

    fn link_shared_item(&self, collection: CollectionId, target: LinkTarget) -> Result<()> {
        self.change(|s, events| {
            let at = s.shared.iter().position(|i| i.collection == collection).ok_or_else(not_found)?;
            let shared = s.shared.remove(at);
            let mut versions = shared.versions;
            // A new folder starts empty: no version, and every offered one is a
            // download.
            let (path, here) = match target {
                LinkTarget::ExistingFolder(path) => {
                    let size = versions.first().map_or(0, |v| v.full_size);
                    let mut here = seed::version(30, 0, None, size);
                    here.is_current = true;
                    here.relationship = Relationship::Same;
                    here.availability = Availability::Installed;
                    (path, Some(here))
                }
                LinkTarget::NewFolder(path) => (path, None),
            };
            let (label, size, file_count) =
                here.as_ref().map_or((None, 0, 0), |v| (Some(v.label()), v.full_size, v.file_count));
            versions.extend(here);
            s.items.push(Item {
                info: LibraryItem {
                    id: collection,
                    name: shared.name,
                    path,
                    status: ItemStatus::Ready,
                    version: label,
                    size,
                    file_count,
                    history_bytes: 0,
                    active_profile: None,
                    shared_with: 0,
                    origin: None,
                    active_job: None,
                    last_changed: NOW,
                },
                trouble: Trouble::None,
                versions,
                profiles: Vec::new(),
                packages: Vec::new(),
                applied: Vec::new(),
                retention: s.settings.default_retention,
                // Receiving from somebody lets nobody receive from here.
                audiences: Vec::new(),
                following: None,
                patterns: Vec::new(),
                last_checked: None,
                damaged: false,
                uploads_allowed: false,
                blocked_by: None,
                wrote: false,
            });
            events.push(Event::LibraryChanged);
            events.push(Event::SharingChanged);
            Ok(())
        })
    }

    fn jobs(&self) -> Result<Vec<JobInfo>> {
        self.read(|s| {
            let mut jobs: Vec<JobInfo> = s.jobs.iter().map(|j| j.info.clone()).collect();
            jobs.sort_by_key(|j| (!j.state.is_active(), std::cmp::Reverse(j.started)));
            Ok(jobs)
        })
    }

    fn pause_job(&self, id: JobId) -> Result<()> {
        self.change(|s, events| {
            let job = s.jobs.iter_mut().find(|j| j.info.id == id).ok_or_else(not_found)?;
            if matches!(job.info.state, JobState::Running(_)) && job.info.can_pause {
                job.info.state = JobState::Paused(job.progress());
                events.push(Event::JobChanged(Box::new(job.info.clone())));
            }
            Ok(())
        })
    }

    fn resume_job(&self, id: JobId) -> Result<()> {
        self.change(|s, events| {
            let job = s.jobs.iter_mut().find(|j| j.info.id == id).ok_or_else(not_found)?;
            if matches!(job.info.state, JobState::Paused(_)) {
                job.info.state = JobState::Running(job.progress());
                events.push(Event::JobChanged(Box::new(job.info.clone())));
            }
            Ok(())
        })
    }

    fn cancel_job(&self, id: JobId) -> Result<()> {
        self.change(|s, events| {
            let job = s.jobs.iter_mut().find(|j| j.info.id == id).ok_or_else(not_found)?;
            if job.info.can_cancel {
                job.cancel(events);
            }
            Ok(())
        })
    }

    fn retry_job(&self, id: JobId) -> Result<JobId> {
        self.change(|s, events| s.retry(id, events))
    }

    fn dismiss_job(&self, id: JobId) -> Result<()> {
        self.change(|s, events| s.forget(Some(id), events))
    }

    fn clear_finished_jobs(&self) -> Result<()> {
        self.change(|s, events| s.forget(None, events))
    }

    fn settings(&self) -> Result<Settings> {
        Ok(self.state().settings.clone())
    }

    fn save_settings(&self, settings: Settings) -> Result<()> {
        self.change(|s, events| {
            let sharing = settings.sharing_enabled;
            s.settings = settings;
            s.set_sharing(sharing);
            events.push(Event::SettingsChanged);
            // Who can be reached decides what can be got.
            events.push(Event::LibraryChanged);
            events.push(Event::SharingChanged);
            Ok(())
        })
    }

    fn app_update(&self) -> Result<AppUpdateStatus> {
        self.read(|s| Ok(s.app_update.clone()))
    }

    fn check_for_app_update(&self) -> Result<JobId> {
        self.change(|s, events| Ok(s.start(JobKind::AppUpdate, None, "UDM".into(), 1.5, 0, Effect::AppCheck, events)))
    }

    fn install_app_update(&self) -> Result<JobId> {
        self.change(|s, events| {
            Ok(s.start(JobKind::AppUpdate, None, "UDM".into(), 5.0, 18 * MB, Effect::AppInstall, events))
        })
    }

    fn offer(&self, request: OfferRequest) -> Result<OfferId> {
        self.change(|s, events| {
            let id = s.offer(request)?;
            events.push(Event::OffersChanged);
            events.push(Event::SharingChanged);
            Ok(id)
        })
    }

    fn withdraw_offer(&self, id: OfferId) -> Result<()> {
        self.change(|s, events| {
            s.withdraw_offer(id)?;
            events.push(Event::OffersChanged);
            Ok(())
        })
    }

    fn offers(&self) -> Result<Vec<Offer>> {
        self.read(|s| Ok(s.offers()))
    }

    fn incoming_offers(&self) -> Result<Vec<IncomingOffer>> {
        self.read(|s| Ok(s.incoming_offers()))
    }

    fn answer_offer(&self, id: OfferId, answer: OfferAnswer) -> Result<()> {
        self.change(|s, events| {
            s.answer_offer(id, answer)?;
            events.push(Event::OffersChanged);
            Ok(())
        })
    }

    fn friend_versions(&self, item: CollectionId) -> Result<Vec<FriendVersion>> {
        self.read(|s| Ok(s.friend_versions(item)))
    }

    fn estimate_patch(&self, base: PatchBase, new: PatchTarget) -> Result<Option<PatchEstimate>> {
        self.read(|s| s.estimate_patch(&base, &new))
    }

    fn export_diagnostics(&self, _output: &Path) -> Result<()> {
        // Sample data only: nothing is written.
        self.read(|_| Ok(()))
    }
}
