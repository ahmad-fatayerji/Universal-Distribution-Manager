//! Use cases shared by the desktop app and the command line.
//!
//! [`Engine`] implements [`udm_api::Backend`] by handing every call to the
//! module of its use case; see `crates/engine/README.md`.
//!
//! **Locks.** No lock is held during file, network or hashing work, so that
//! nobody waits for a drive or a peer without having asked for it. Where more
//! than one is taken the order is: job table, then one job's progress, then the
//! event hub. `sharing` has an order of its own, described there. All other
//! locks (item memory, caches) are leaves: nothing is called while they are
//! held. A `Database::batch` closure must not take engine locks or use the
//! chunk store.
//!
//! Exceptions are locks whose purpose is that something happens once or in
//! turn: opening the chunk store, creating the device's key, starting the network
//! node, and writing the small files with the sharing records and the state of
//! an app update.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use udm_api::*;
use udm_core::{InvitationId, Result};
use udm_manifest::SqliteScanCache;
use udm_storage::{ChunkStore, Database};

mod app_update;
mod config;
mod diagnostics;
mod differences;
mod files;
mod items;
mod jobs;
mod keeping;
mod packages;
mod patches;
mod settings;
mod sharing;
mod target;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod update;
mod versions;

pub use app_update::AppStart;
pub use config::{AppUpdateConfig, EngineConfig};
pub use diagnostics::start_logging;

/// The engine. Clones share everything; dropping the last one closes it.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
    _closer: Arc<Closer>,
}

struct Closer(Arc<Inner>);

impl Drop for Closer {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// What every use case works with. Jobs and background threads hold this and
/// not an [`Engine`], so that they never keep the engine open.
pub(crate) struct Inner {
    pub(crate) config: EngineConfig,
    pub(crate) db: Database,
    pub(crate) cache: Option<SqliteScanCache>,
    store: config::Store,
    events: EventHub,
    pub(crate) jobs: jobs::Jobs,
    pub(crate) items: items::State,
    pub(crate) versions: versions::State,
    // State of the other use cases, defined in their own modules.
    pub(crate) update: update::State,
    pub(crate) packages: packages::State,
    pub(crate) keeping: keeping::State,
    pub(crate) sharing: sharing::State,
    pub(crate) app_update: app_update::State,
    closed: AtomicBool,
    instance_lock: Mutex<Option<File>>,
}

impl Inner {
    /// Kept versions, add-ons and downloaded data.
    pub(crate) fn store(&self) -> Result<Arc<ChunkStore>> {
        let folder = self.settings()?.history_folder.unwrap_or_else(|| self.config.default_history_dir());
        self.store.get(&folder, &self.db)
    }

    /// Gives up a folder for kept versions that is gone for good, and begins an
    /// empty one.
    pub(crate) fn start_store_over(&self, folder: &Path) -> Result<()> {
        self.store.start_over(folder, &self.db)?;
        self.emit(Event::StorageChanged);
        keeping::copy::look_at_all(self)
    }

    /// The saved settings, or the defaults.
    pub(crate) fn settings(&self) -> Result<Settings> {
        self.db.load_settings()
    }

    /// Tells subscribers, after dropping what the change makes outdated. Emit
    /// [`Event::StorageChanged`] whenever the chunk store's content changed.
    pub(crate) fn emit(&self, event: Event) {
        if matches!(event, Event::StorageChanged) {
            self.items.forget_usage();
            self.versions.forget();
            sharing::storage_changed(self);
        }
        self.events.emit(event);
    }

    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        // Watching first, so that nothing new is queued; jobs before the
        // network, so that downloads stop at a safe point.
        items::observe::stop(self);
        jobs::shutdown(self);
        sharing::shutdown(self);
        self.store.close();
        self.instance_lock.lock().take();
    }
}

impl Engine {
    /// Opens the app's data and starts what runs in the background.
    ///
    /// [`ErrorKind::Busy`] while another engine has the data open. A damaged or
    /// newer database is reported and left as it is.
    pub fn open(config: EngineConfig) -> Result<Arc<Engine>> {
        let instance_lock = config::lock_instance(&config.data_dir)?;
        let db = Database::open(&config.database_path())?;
        let inner = Arc::new(Inner {
            cache: config::open_cache(&config),
            store: config::Store::default(),
            events: EventHub::new(),
            jobs: jobs::Jobs::default(),
            items: items::State::default(),
            versions: versions::State::default(),
            update: update::State::default(),
            packages: packages::State::default(),
            keeping: keeping::State::default(),
            sharing: sharing::State::default(),
            app_update: app_update::State::default(),
            closed: AtomicBool::new(false),
            instance_lock: Mutex::new(Some(instance_lock)),
            db,
            config,
        });
        let engine = Engine { _closer: Arc::new(Closer(inner.clone())), inner };
        let inner = &engine.inner;
        jobs::open(inner)?;
        // None of these is worth keeping the user from the library.
        let started = [
            ("updates", update::on_open(inner)),
            ("keeping versions", keeping::on_open(inner)),
            ("watching", items::observe::start(inner)),
            ("sharing", sharing::on_open(inner)),
            ("app updates", app_update::on_open(inner)),
        ];
        for (what, result) in started {
            if let Err(error) = result {
                tracing::error!(%error, "could not start {what}");
            }
        }
        Ok(Arc::new(engine))
    }

    /// Tells the updater that this version works. For the app, once, when its
    /// window is there; until then the updater is ready to bring the previous
    /// version back.
    pub fn confirm_started(&self) -> Result<AppStart> {
        app_update::confirm_started(&self.inner)
    }

    /// After [`Engine::close`]: what to run to install a downloaded version of
    /// the app. Start it and exit.
    pub fn app_handoff(&self) -> Option<std::process::Command> {
        app_update::handoff(&self.inner)
    }

    /// Stops watching and networking, cancels jobs and waits until each has
    /// reached a safe point. Safe to call more than once.
    pub fn close(&self) {
        self.inner.close();
    }
}

pub(crate) fn now_unix() -> UnixTime {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs() as UnixTime)
}

impl Backend for Engine {
    fn subscribe(&self) -> EventReceiver {
        self.inner.events.subscribe()
    }

    fn library(&self) -> Result<Vec<LibraryItem>> {
        items::library(&self.inner)
    }
    fn item(&self, id: CollectionId) -> Result<ItemDetail> {
        items::detail(&self.inner, id)
    }
    fn inspect_path(&self, path: &Path) -> Result<FolderSuggestion> {
        items::add::inspect_path(&self.inner, path)
    }
    fn free_space(&self, path: &Path) -> Result<u64> {
        udm_platform::free_space(path)
    }
    fn add_folder(&self, request: AddFolder) -> Result<(CollectionId, JobId)> {
        items::add::add_folder(&self.inner, request)
    }
    fn rename_item(&self, id: CollectionId, name: &str) -> Result<()> {
        items::add::rename(&self.inner, id, name)
    }
    fn relocate_item(&self, id: CollectionId, path: &Path) -> Result<JobId> {
        items::add::relocate(&self.inner, id, path)
    }
    fn remove_item(&self, id: CollectionId) -> Result<()> {
        items::add::remove(&self.inner, id)
    }
    fn check_files(&self, id: CollectionId) -> Result<JobId> {
        items::scan::check_files(&self.inner, id)
    }
    fn scan(&self, id: CollectionId) -> Result<JobId> {
        items::scan::scan(&self.inner, id)
    }
    fn file_scope(&self, id: CollectionId) -> Result<FileScope> {
        items::scan::file_scope(&self.inner, id)
    }
    fn set_exclusions(&self, id: CollectionId, patterns: Vec<String>) -> Result<JobId> {
        items::scan::set_exclusions(&self.inner, id, patterns)
    }

    fn leave_out(&self, id: CollectionId, patterns: Vec<String>) -> Result<JobId> {
        items::leave_out::start(&self.inner, id, patterns)
    }
    fn discover_games(&self) -> Result<Vec<DiscoveredGame>> {
        items::add::discover_games(&self.inner)
    }

    fn preview_update(&self, source: UpdateSource) -> Result<JobId> {
        update::preview(&self.inner, source)
    }
    fn install(&self, request: InstallRequest) -> Result<JobId> {
        update::install(&self.inner, request)
    }
    fn interrupted_updates(&self) -> Result<Vec<InterruptedUpdate>> {
        update::interrupted_updates(&self.inner)
    }
    fn resolve_interrupted(&self, id: TransactionId, action: RecoveryAction) -> Result<JobId> {
        update::resolve_interrupted(&self.inner, id, action)
    }

    fn create_patch(&self, request: CreatePatch) -> Result<JobId> {
        patches::create_patch(&self.inner, request)
    }
    fn inspect_patch(&self, path: &Path) -> Result<PatchInfo> {
        patches::inspect_patch(&self.inner, path)
    }
    fn export_file_list(&self, id: CollectionId, output: &Path) -> Result<JobId> {
        patches::export_file_list(&self.inner, id, output)
    }

    fn versions(&self, id: CollectionId) -> Result<Vec<VersionInfo>> {
        versions::list(&self.inner, id)
    }
    fn edit_version(&self, id: CollectionId, build: BuildId, edit: VersionEdit) -> Result<()> {
        let overruled = versions::edit::edit_version(&self.inner, id, build, edit)?;
        sharing::renew_release(&self.inner, id, build)?;
        overruled.answer()
    }
    fn relate_versions(
        &self,
        id: CollectionId,
        subject: BuildId,
        choice: RelationChoice,
        object: BuildId,
    ) -> Result<()> {
        versions::edit::relate_versions(&self.inner, id, subject, choice, object)
    }
    fn follow(&self, id: CollectionId, following: Following) -> Result<()> {
        update::follow(&self.inner, id, following)
    }
    fn set_retention(&self, id: CollectionId, policy: RetentionPolicy) -> Result<()> {
        keeping::set_retention(&self.inner, id, policy)
    }

    fn keep_copy_needs(&self, id: CollectionId) -> Result<CopyNeeds> {
        keeping::copy::needs(&self.inner, id)
    }

    fn set_keep_copy(&self, id: CollectionId, keep: bool) -> Result<()> {
        keeping::copy::set_keep(&self.inner, id, keep)
    }

    fn set_version_pinned(&self, id: CollectionId, build: BuildId, pinned: bool) -> Result<()> {
        keeping::set_version_pinned(&self.inner, id, build, pinned)
    }
    fn storage_overview(&self) -> Result<StorageOverview> {
        keeping::storage_overview(&self.inner)
    }
    fn preview_cleanup(&self, id: Option<CollectionId>) -> Result<CleanupPreview> {
        keeping::preview_cleanup(&self.inner, id)
    }
    fn clean_up(&self, id: Option<CollectionId>) -> Result<JobId> {
        keeping::clean_up(&self.inner, id)
    }

    fn remove_kept_version(&self, id: CollectionId, build: BuildId) -> Result<JobId> {
        keeping::remove_kept_version(&self.inner, id, build)
    }

    fn preview_import(&self, item: CollectionId, from: PackageSource) -> Result<JobId> {
        packages::preview_import(&self.inner, item, from)
    }
    fn packages(&self, id: CollectionId) -> Result<Vec<PackageInfo>> {
        packages::packages(&self.inner, id)
    }
    fn import_package(&self, request: ImportPackage) -> Result<JobId> {
        packages::import_package(&self.inner, request)
    }
    fn export_package(&self, id: PackageId, output: &Path) -> Result<JobId> {
        packages::export_package(&self.inner, id, output)
    }
    fn delete_package(&self, id: PackageId) -> Result<()> {
        packages::delete_package(&self.inner, id)
    }
    fn profiles(&self, id: CollectionId) -> Result<Vec<ProfileInfo>> {
        packages::profiles(&self.inner, id)
    }
    fn create_profile(&self, id: CollectionId, name: &str, members: &[PackageId]) -> Result<ProfileId> {
        packages::create_profile(&self.inner, id, name, members)
    }
    fn set_profile_packages(&self, id: ProfileId, members: Vec<(PackageId, bool)>) -> Result<()> {
        packages::set_profile_packages(&self.inner, id, members)
    }
    fn duplicate_profile(&self, id: ProfileId, name: &str) -> Result<ProfileId> {
        packages::duplicate_profile(&self.inner, id, name)
    }
    fn rename_profile(&self, id: ProfileId, name: &str) -> Result<()> {
        packages::rename_profile(&self.inner, id, name)
    }
    fn delete_profile(&self, id: ProfileId) -> Result<()> {
        packages::delete_profile(&self.inner, id)
    }

    fn my_device(&self) -> Result<MyDevice> {
        sharing::my_device(&self.inner)
    }
    fn set_display_name(&self, name: &str) -> Result<()> {
        sharing::set_display_name(&self.inner, name)
    }
    fn friends(&self) -> Result<Vec<Friend>> {
        sharing::friends(&self.inner)
    }
    fn groups(&self) -> Result<Vec<GroupInfo>> {
        sharing::groups(&self.inner)
    }
    fn create_group(&self, name: &str) -> Result<GroupId> {
        sharing::create_group(&self.inner, name)
    }
    fn create_invitation(&self, group: Option<GroupId>, role: Role) -> Result<Invitation> {
        sharing::create_invitation(&self.inner, group, role)
    }
    fn invitations(&self) -> Result<Vec<IssuedInvitation>> {
        sharing::invitations(&self.inner)
    }

    fn invitation(&self, id: InvitationId) -> Result<Invitation> {
        sharing::invitation(&self.inner, id)
    }

    fn withdraw_invitation(&self, id: InvitationId) -> Result<()> {
        sharing::withdraw_invitation(&self.inner, id)
    }

    fn inspect_invitation(&self, text: &str) -> Result<InvitationInfo> {
        sharing::inspect_invitation(&self.inner, text)
    }
    fn accept_invitation(&self, text: &str) -> Result<JobId> {
        sharing::accept_invitation(&self.inner, text)
    }
    fn set_role(&self, group: GroupId, device: DeviceId, role: Role) -> Result<()> {
        sharing::set_role(&self.inner, group, device, role)
    }
    fn remove_member(&self, group: GroupId, device: DeviceId) -> Result<()> {
        sharing::remove_member(&self.inner, group, device)
    }
    fn leave_group(&self, group: GroupId) -> Result<()> {
        sharing::leave_group(&self.inner, group)
    }
    fn remove_friend(&self, device: DeviceId) -> Result<()> {
        sharing::remove_friend(&self.inner, device)
    }
    fn set_blocked(&self, device: DeviceId, blocked: bool) -> Result<()> {
        sharing::set_blocked(&self.inner, device, blocked)
    }
    fn preview_share(&self, id: CollectionId, build: Option<BuildId>) -> Result<SharePreview> {
        sharing::preview_share(&self.inner, id, build)
    }
    fn share(&self, request: ShareRequest) -> Result<JobId> {
        sharing::share(&self.inner, request)
    }
    fn stop_sharing(&self, id: CollectionId, audience: Audience) -> Result<()> {
        sharing::stop_sharing(&self.inner, id, audience)
    }
    fn shared_items(&self) -> Result<Vec<SharedItem>> {
        sharing::shared_items(&self.inner)
    }
    fn link_shared_item(&self, collection: CollectionId, target: LinkTarget) -> Result<()> {
        sharing::link_shared_item(&self.inner, collection, target)
    }

    fn offer(&self, request: OfferRequest) -> Result<OfferId> {
        sharing::offer(&self.inner, request)
    }
    fn withdraw_offer(&self, id: OfferId) -> Result<()> {
        sharing::withdraw_offer(&self.inner, id)
    }
    fn offers(&self) -> Result<Vec<Offer>> {
        sharing::offers(&self.inner)
    }
    fn incoming_offers(&self) -> Result<Vec<IncomingOffer>> {
        sharing::incoming_offers(&self.inner)
    }
    fn answer_offer(&self, id: OfferId, answer: OfferAnswer) -> Result<()> {
        sharing::answer_offer(&self.inner, id, answer)
    }
    fn friend_versions(&self, id: CollectionId) -> Result<Vec<FriendVersion>> {
        sharing::friend_versions(&self.inner, id)
    }
    fn estimate_patch(&self, base: PatchBase, new: PatchTarget) -> Result<Option<PatchEstimate>> {
        patches::estimate::estimate(&self.inner, base, new)
    }

    fn jobs(&self) -> Result<Vec<JobInfo>> {
        Ok(jobs::list(&self.inner))
    }
    fn pause_job(&self, id: JobId) -> Result<()> {
        jobs::pause(&self.inner, id)
    }
    fn resume_job(&self, id: JobId) -> Result<()> {
        jobs::resume(&self.inner, id)
    }
    fn cancel_job(&self, id: JobId) -> Result<()> {
        jobs::cancel(&self.inner, id)
    }
    fn retry_job(&self, id: JobId) -> Result<JobId> {
        jobs::retry(&self.inner, id)
    }
    fn dismiss_job(&self, id: JobId) -> Result<()> {
        jobs::dismiss(&self.inner, id)
    }
    fn clear_finished_jobs(&self) -> Result<()> {
        jobs::clear_finished(&self.inner)
    }

    fn settings(&self) -> Result<Settings> {
        settings::settings(&self.inner)
    }
    fn save_settings(&self, value: Settings) -> Result<()> {
        settings::save_settings(&self.inner, value)
    }
    fn app_update(&self) -> Result<AppUpdateStatus> {
        app_update::status(&self.inner)
    }
    fn check_for_app_update(&self) -> Result<JobId> {
        app_update::check(&self.inner)
    }
    fn install_app_update(&self) -> Result<JobId> {
        app_update::install(&self.inner)
    }
    fn export_diagnostics(&self, output: &Path) -> Result<()> {
        diagnostics::export(&self.inner, output)
    }
}
