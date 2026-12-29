//! The sample world: what it holds at the start and the lookups on it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use udm_api::*;

use super::copies::Copies;
use super::invitations::SampleInvite;
use super::jobs::{Again, Effect, Job};
use super::seed::{self, DAY, GB, Item, MB, NOW, Trouble, id};
use crate::cli::DemoState;

pub struct State {
    pub(super) items: Vec<Item>,
    pub(super) shared: Vec<SharedItem>,
    pub(super) friends: Vec<Friend>,
    pub(super) groups: Vec<GroupInfo>,
    /// Invitations made from here, the newest first, and every text of them,
    /// which stays this PC's own after it was used.
    pub(super) invites: Vec<SampleInvite>,
    pub(super) own_texts: Vec<String>,
    /// Offers made from here and to here.
    pub(super) sent: Vec<Offer>,
    pub(super) incoming: Vec<IncomingOffer>,
    /// Seconds of progress that nobody has been told of yet.
    pub(super) offers_told: f32,
    pub(super) me: MyDevice,
    pub(super) interrupted: Vec<InterruptedUpdate>,
    pub(super) jobs: Vec<Job>,
    pub(super) previews: HashMap<u64, UpdatePreview>,
    pub(super) next_preview: u64,
    pub(super) settings: Settings,
    pub(super) app_update: AppUpdateStatus,
    /// Left over from earlier work, until a cleanup.
    pub(super) temporary_bytes: u64,
    pub(super) copies: Copies,
    /// Changed folders whose launcher says nothing about it.
    pub(super) silent_launchers: HashSet<CollectionId>,
    /// Patches made here, with the name and the notes that were typed for them.
    pub(super) patched: Vec<(PathBuf, Option<String>, String)>,
    /// Orders jobs started within the same instant, and numbers them.
    pub(super) clock: i64,
    /// Seconds of work until a followed friend offers something new.
    pub(super) offer_in: Option<f32>,
    /// The first share of the design kit breaks off halfway.
    pub(super) share_breaks: bool,
    pub(super) mode: DemoState,
}

pub(super) fn not_found() -> Error {
    Error::new(ErrorKind::NotFound, "not in the sample library")
}

/// The rules of a group do not allow it.
pub(super) fn may_not() -> Error {
    Error::new(ErrorKind::Unauthorized, "your role in this group does not allow this")
}

impl State {
    pub(super) fn new(mode: DemoState) -> Self {
        let empty = mode == DemoState::Empty;
        let groups = seed::groups();
        let connection = if empty { ConnectionState::Off } else { ConnectionState::Online };
        let mut state = Self {
            items: match mode {
                DemoState::Empty => Vec::new(),
                DemoState::Calm => seed::calm_items(&groups),
                _ => seed::items(&groups),
            },
            shared: if empty { Vec::new() } else { seed::shared_items(&groups) },
            friends: if empty { Vec::new() } else { seed::friends() },
            groups: if empty { Vec::new() } else { groups },
            invites: Vec::new(),
            own_texts: Vec::new(),
            sent: Vec::new(),
            incoming: Vec::new(),
            offers_told: 0.0,
            me: MyDevice { id: seed::device(9), display_name: "Jordan".into(), connection },
            interrupted: Vec::new(),
            jobs: Vec::new(),
            previews: HashMap::new(),
            next_preview: 0,
            settings: Settings { sharing_enabled: !empty, ..Settings::default() },
            app_update: AppUpdateStatus {
                current: env!("CARGO_PKG_VERSION").into(),
                early: env!("CARGO_PKG_VERSION").contains('-'),
                last_checked: Some(NOW - 3 * DAY),
                state: AppUpdateState::UpToDate,
            },
            temporary_bytes: if empty { 0 } else { 620 * MB },
            copies: Copies::default(),
            silent_launchers: HashSet::new(),
            patched: Vec::new(),
            clock: 0,
            offer_in: None,
            share_breaks: true,
            mode,
        };
        if !empty {
            state.seed_offers();
            state.seed_invitations();
        }
        match mode {
            DemoState::Private => state.settings.sharing_enabled = false,
            DemoState::Alone => {
                state.items.iter_mut().flat_map(|item| &mut item.versions).for_each(|version| version.peers.clear());
                state.friends.clear();
                state.groups.clear();
                state.shared.clear();
                state.invites.clear();
                state.sent.clear();
                state.incoming.clear();
                state.items.iter_mut().for_each(|item| {
                    item.audiences.clear();
                    item.info.shared_with = 0;
                });
            }
            _ => {}
        }
        match mode {
            DemoState::Empty => {}
            DemoState::Calm => state.seed_finished(),
            _ => {
                state.seed_activity();
                state.seed_copies_in_the_way();
                state.offer_in = (!matches!(mode, DemoState::Private | DemoState::Alone)).then_some(40.0);
            }
        }
        state
    }

    /// The folder of the sample library with this name.
    fn named(&self, name: &str) -> Option<(CollectionId, PathBuf)> {
        self.items.iter().find(|i| i.info.name == name).map(|i| (i.info.id, i.info.path.clone()))
    }

    /// One update that went well.
    fn seed_finished(&mut self) {
        let mut silent = Vec::new();
        let meridian = self.named("Project Meridian").map(|(id, _)| id);
        let done = InstallSummary {
            downloaded_bytes: 21 * GB / 10,
            reused_bytes: 46 * GB,
            full_size: 48 * GB,
            seconds: 214,
            kept_previous: true,
        };
        let update = meridian.and_then(|id| {
            let installed = self.items.iter().find(|item| item.info.id == id)?.current()?;
            Some(Box::new(JobUpdate {
                source: UpdateSource::Version { item: id, build: installed.build },
                to: installed.label(),
                download_bytes: done.downloaded_bytes,
                reused_bytes: done.reused_bytes,
                full_size: done.full_size,
            }))
        });
        self.start(
            JobKind::Download,
            meridian,
            "Project Meridian".into(),
            1.0,
            2 * GB,
            Effect::Summary(done),
            &mut silent,
        );
        self.jobs[0].info.update = update;
        self.advance(2.0, &mut silent);
    }

    /// An interrupted update and one job in every state.
    pub(super) fn seed_activity(&mut self) {
        let mut silent = Vec::new();
        if let Some((item, path)) = self.named("Skyline Racers") {
            self.interrupted.push(InterruptedUpdate {
                id: id(900),
                item: Some(item),
                item_name: "Skyline Racers".into(),
                path,
                started: NOW - 3_600,
                can_continue: true,
                can_restore: true,
            });
        }
        self.seed_finished();
        let meridian = self.named("Project Meridian").map(|(id, _)| id);
        if let Some((item, folder)) = self.named("Hollow Reach")
            && let Ok(preview) = self.preview(UpdateSource::Patch { file: folder.join("Build 2240.udmpatch"), folder })
        {
            self.previews.insert(preview.id.0, preview.clone());
            if self.start_install(&preview, true, &mut silent).is_ok() {
                let error = Error::new(ErrorKind::InsufficientSpace, "needs 4.2 GB more on C:");
                let job = &mut self.jobs[0];
                job.info.state = JobState::Failed(udm_api::explain::failure(&error));
                job.info.finished = Some(NOW - 600);
                job.info.can_retry = true;
                debug_assert_eq!(job.info.collection, Some(item));
            }
        }
        let anybody = self.settings.sharing_enabled && !self.friends.is_empty();
        if anybody {
            self.seed_transfers(meridian);
        }
        if let Some((id, _)) = self.named("Field Recordings") {
            self.start(JobKind::Scan, Some(id), "Field Recordings".into(), 45.0, 9 * GB, Effect::Scan(id), &mut silent);
        }
    }

    /// One upload that waits, and one download that runs.
    fn seed_transfers(&mut self, meridian: Option<CollectionId>) {
        let mut silent = Vec::new();
        let upload = self.start(
            JobKind::Upload,
            meridian,
            "Project Meridian".into(),
            240.0,
            3 * GB,
            Effect::Nothing,
            &mut silent,
        );
        self.jobs[0].info.person = Some(seed::peer(1));
        self.advance(95.0, &mut silent);
        if let Some(job) = self.jobs.iter_mut().find(|j| j.info.id == upload) {
            job.info.state = JobState::Paused(job.progress());
            job.again = Some(Again::Same(Box::new(Effect::Nothing)));
        }
        if let Some((id, _)) = self.named("Orbital Sandbox")
            && let Ok(preview) = self.preview(UpdateSource::Version { item: id, build: seed::build(9, 1) })
        {
            self.previews.insert(preview.id.0, preview.clone());
            let _ = self.start_install(&preview, true, &mut silent);
            self.jobs[0].duration = 90.0;
            let job = &mut self.jobs[0];
            job.elapsed = 30.0;
            job.info.state = JobState::Running(job.progress());
        }
    }

    /// The version of an item, if its files are on this PC.
    pub(super) fn version_here(&self, item: CollectionId, build: BuildId) -> Result<&VersionInfo> {
        let versions = &self.items[self.index(item)?].versions;
        let version = versions.iter().find(|v| v.build == build).ok_or_else(not_found)?;
        if !version.is_current && version.kept_bytes == 0 {
            return Err(Error::new(ErrorKind::MissingData, "the files of that version are not on this PC"));
        }
        Ok(version)
    }

    /// What a patch to this side is called.
    pub(super) fn patch_name(&self, to: &PatchTarget) -> Result<String> {
        match to {
            PatchTarget::Folder(folder) => Ok(title_of(folder)),
            PatchTarget::KnownVersion { item, build } => {
                self.version_here(*item, *build)?;
                Ok(self.items[self.index(*item)?].info.name.clone())
            }
        }
    }

    /// Whether both sides of a patch hold the same files.
    pub(super) fn identical(&self, request: &CreatePatch) -> bool {
        // A folder holds what is installed in the item that lives there, unless
        // something has changed it.
        let installed = |folder: &Path| {
            let item = self.items.iter().find(|item| item.info.path == folder && item.trouble != Trouble::Changed)?;
            Some((item.info.id, item.current()?.build))
        };
        let new = match &request.new {
            PatchTarget::Folder(folder) => installed(folder),
            PatchTarget::KnownVersion { item, build } => Some((*item, *build)),
        };
        match (&request.base, &request.new) {
            (PatchBase::OldFolder(old), PatchTarget::Folder(new)) if old == new => true,
            (PatchBase::OldFolder(old), _) => new.is_some() && installed(old) == new,
            (PatchBase::KnownVersion { item, build }, _) => new == Some((*item, *build)),
            (PatchBase::FileList(_), _) => false,
        }
    }

    /// The folder in the library that a preview would change.
    pub(super) fn target(&self, source: &UpdateSource) -> Option<CollectionId> {
        match source {
            UpdateSource::Version { item, .. }
            | UpdateSource::Profile { item, .. }
            | UpdateSource::Restore { item } => Some(*item),
            UpdateSource::Patch { folder, .. } => self.at_path(folder),
        }
    }

    pub(super) fn index(&self, id: CollectionId) -> Result<usize> {
        self.items.iter().position(|item| item.info.id == id).ok_or_else(not_found)
    }

    pub(super) fn item_mut(&mut self, id: CollectionId) -> Result<&mut Item> {
        self.items.iter_mut().find(|item| item.info.id == id).ok_or_else(not_found)
    }

    /// The work that keeps an item busy. Sending and comparing do not.
    fn busy_with(&self, id: CollectionId) -> Option<&Job> {
        self.jobs.iter().find(|job| {
            job.info.collection == Some(id)
                && job.info.state.is_active()
                && !matches!(job.info.kind, JobKind::Upload | JobKind::Preview | JobKind::Export | JobKind::KeepCopy)
        })
    }

    /// For work that needs the item's folder to itself.
    pub(super) fn idle_item(&mut self, id: CollectionId) -> Result<&mut Item> {
        if self.busy_with(id).is_some() {
            return Err(Error::new(ErrorKind::Busy, "another task is running on this folder"));
        }
        self.item_mut(id)
    }

    pub(super) fn at_path(&self, folder: &Path) -> Option<CollectionId> {
        self.items.iter().find(|item| item.info.path == folder).map(|item| item.info.id)
    }

    /// The versions of an item. Without sharing nobody can be reached.
    pub(super) fn versions_of(&self, item: &Item) -> Vec<VersionInfo> {
        let mut versions = item.versions.clone();
        for version in &mut versions {
            if !self.settings.sharing_enabled {
                version.peers.iter_mut().for_each(|peer| peer.presence = Presence::Offline);
            }
            let is_out_of_reach = version.peers.iter().all(|peer| peer.presence == Presence::Offline);
            if version.availability == Availability::NeedsDownload && is_out_of_reach {
                version.availability = Availability::Unavailable;
            }
            // What a launcher replaced is missing, unless it was copied.
            let replaced = version.is_current && item.trouble == Trouble::Changed && item.info.origin.is_some();
            if replaced && version.kept_bytes == 0 && !self.has_copy(item) {
                version.download_bytes = Some(40 * MB);
            }
        }
        versions
    }

    pub(super) fn library_item(&self, item: &Item) -> LibraryItem {
        let job = self.busy_with(item.info.id);
        LibraryItem {
            status: item.status(job.is_some()),
            active_job: job.map(|j| j.info.id),
            shared_with: item.audiences.len() as u32,
            ..item.info.clone()
        }
    }

    /// What a cleanup would remove, of one item or of everything.
    pub(super) fn cleanup(&self, only: Option<CollectionId>) -> CleanupPreview {
        let mut preview = CleanupPreview::default();
        if only.is_none() {
            preview.temporary_bytes = self.temporary_bytes;
            preview.freed_bytes = self.temporary_bytes;
        }
        for item in self.items.iter().filter(|item| only.is_none_or(|id| id == item.info.id)) {
            for version in item.versions.iter().filter(|v| is_removable(v)) {
                preview.freed_bytes += version.kept_bytes;
                preview.removed_versions.push((item.info.name.clone(), version.title().into()));
            }
        }
        for item in self.left_copies(only) {
            preview.freed_bytes += item.info.size;
            preview.removed_copies.push(item.info.name.clone());
        }
        preview
    }

    /// Without sharing nobody is reachable; everything local goes on.
    pub(super) fn set_sharing(&mut self, on: bool) {
        self.settings.sharing_enabled = on;
        self.me.connection = if on { ConnectionState::Online } else { ConnectionState::Off };
    }

    pub(super) fn visible_friends(&self) -> Vec<Friend> {
        let mut friends = self.friends.clone();
        if !self.settings.sharing_enabled {
            for friend in &mut friends {
                friend.presence = Presence::Offline;
            }
        }
        friends
    }

    /// Lets Robin share something new, once the app has been open for a while.
    pub(super) fn offer_something(&mut self, events: &mut Vec<Event>) {
        let Some(item) = self.items.iter_mut().find(|item| item.info.name == "Brand Design Kit") else { return };
        let offer = seed::spring_refresh();
        let (id, offered) = (item.info.id, offer.clone());
        events.push(Event::VersionOffered {
            collection: item.info.id,
            name: item.info.name.clone(),
            version: offer.label(),
            from: "Robin".into(),
        });
        events.push(Event::ItemChanged(item.info.id));
        item.versions.insert(0, offer);
        self.receive_offer(id, offered, events);
    }

    pub(super) fn profile_mut(&mut self, id: ProfileId) -> Result<(&mut Item, usize)> {
        self.items
            .iter_mut()
            .find_map(|item| {
                let at = item.profiles.iter().position(|p| p.id == id)?;
                Some((item, at))
            })
            .ok_or_else(not_found)
    }

    pub(super) fn group_mut(&mut self, id: GroupId) -> Result<&mut GroupInfo> {
        self.groups.iter_mut().find(|g| g.id == id).ok_or_else(not_found)
    }
}

/// Its kept files are gone. Whoever offers it still does; otherwise only the
/// description is left. Going to it needs those files from somebody again.
pub(super) fn offered_or_gone(version: &mut VersionInfo) {
    let gone = std::mem::take(&mut version.kept_bytes);
    if version.download_bytes.unwrap_or(0) == 0 {
        version.download_bytes = Some(gone.max(GB));
    }
    let offered = version.peers.iter().any(|peer| peer.presence != Presence::Offline);
    version.availability = if offered { Availability::NeedsDownload } else { Availability::Unavailable };
}

/// What a cleanup may remove: never the installed version, nor a pinned one.
pub(super) fn is_removable(version: &VersionInfo) -> bool {
    version.kept_bytes > 0 && !version.pinned && !version.is_current
}

pub(super) fn name_of(text: &str) -> Result<String> {
    match text.trim() {
        "" => Err(Error::new(ErrorKind::Malformed, "a name cannot be empty")),
        name => Ok(name.into()),
    }
}

pub(super) fn title_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}
