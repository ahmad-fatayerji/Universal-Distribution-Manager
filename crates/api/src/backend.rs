use std::path::Path;

use crate::*;

/// Every use case of the product.
pub trait Backend: Send + Sync + 'static {
    /// Events from now on. Each subscriber gets its own copy of every event.
    fn subscribe(&self) -> EventReceiver;

    // --- Library -----------------------------------------------------------

    fn library(&self) -> Result<Vec<LibraryItem>>;
    fn item(&self, id: CollectionId) -> Result<ItemDetail>;
    /// Quick look at a path the user picked: suggested name, detected launcher,
    /// whether it is already in the library. Does not scan content.
    fn inspect_path(&self, path: &Path) -> Result<FolderSuggestion>;
    /// How much is free on the drive of a path, which need not exist yet.
    fn free_space(&self, path: &Path) -> Result<u64>;
    /// Registers in place and starts the first scan. Moves and copies nothing.
    fn add_folder(&self, request: AddFolder) -> Result<(CollectionId, JobId)>;
    fn rename_item(&self, id: CollectionId, name: &str) -> Result<()>;
    /// Points an item at the folder's new location after the user moved it.
    fn relocate_item(&self, id: CollectionId, path: &Path) -> Result<JobId>;
    /// Forgets the item and its kept history. Never touches the user's files.
    fn remove_item(&self, id: CollectionId) -> Result<()>;
    /// "Check files": reads everything and compares it with the installed version.
    /// Completes with [`JobOutcome::Checked`].
    fn check_files(&self, id: CollectionId) -> Result<JobId>;
    /// Records the folder's current content as a version, e.g. after a launcher
    /// updated it. The same content always gives the same version. Completes with [`JobOutcome::Scanned`].
    fn scan(&self, id: CollectionId) -> Result<JobId>;
    fn file_scope(&self, id: CollectionId) -> Result<FileScope>;
    fn set_exclusions(&self, id: CollectionId, patterns: Vec<String>) -> Result<JobId>;
    /// Leaves out what a program writes for itself: the installed version loses
    /// the files that `patterns`, which replace the rules, now leave out, and
    /// keeps what is known about it. Unlike [`Self::set_exclusions`] the folder is
    /// not taken as a new version: what else differs stays different. With the
    /// patterns that were there before the last call, and nothing recorded since,
    /// that version is back exactly. No file in the folder is changed.
    fn leave_out(&self, id: CollectionId, patterns: Vec<String>) -> Result<JobId>;
    /// Installed games found by read-only launcher discovery.
    fn discover_games(&self) -> Result<Vec<DiscoveredGame>>;

    // --- Updates -----------------------------------------------------------

    /// Works out what an update would do. Completes with [`JobOutcome::Preview`].
    fn preview_update(&self, source: UpdateSource) -> Result<JobId>;
    /// Installs exactly what was previewed. Fails with
    /// [`ErrorKind::SourceChanged`] if the folder changed since then.
    fn install(&self, request: InstallRequest) -> Result<JobId>;
    /// Updates that stopped halfway, except where a job is at work on the folder
    /// right now. Also those with a damaged record:
    ///
    /// * The folder's journal cannot be read: neither
    ///   [`InterruptedUpdate::can_continue`] nor
    ///   [`InterruptedUpdate::can_restore`]. The item can still be removed from
    ///   the library, which leaves the folder as it is.
    /// * The app's own record cannot be read and the folder is halfway: only
    ///   [`InterruptedUpdate::can_restore`].
    /// * The same, but the folder is whole: only
    ///   [`InterruptedUpdate::can_continue`], which takes what the folder holds
    ///   as the version of the item.
    fn interrupted_updates(&self) -> Result<Vec<InterruptedUpdate>>;
    fn resolve_interrupted(&self, id: TransactionId, action: RecoveryAction) -> Result<JobId>;

    // --- Offline patches ---------------------------------------------------

    /// Completes with [`JobOutcome::PatchCreated`]. The file appears once it is
    /// finished, and never in place of one that exists.
    fn create_patch(&self, request: CreatePatch) -> Result<JobId>;
    fn inspect_patch(&self, path: &Path) -> Result<PatchInfo>;
    /// Writes the item's version information to a file for a publisher.
    fn export_file_list(&self, id: CollectionId, output: &Path) -> Result<JobId>;

    // --- Versions and storage ---------------------------------------------

    /// Every known version of an item, one entry per distinct content: the
    /// installed one, kept ones, ones offered by others, and ones of which only
    /// the description is left. Newest first where the order is known.
    fn versions(&self, id: CollectionId) -> Result<Vec<VersionInfo>>;
    /// Names, dates and notes describe a version; they never change its content
    /// or identity. Also used to correct values and to settle conflicts.
    ///
    /// A value signed by another publisher of the item stays in use over what
    /// the user enters. The entry is stored all the same, and the call fails with
    /// [`ErrorKind::NotPossible`] and a message that says so. What the user
    /// published is corrected here at once, and for others with the next share.
    fn edit_version(&self, id: CollectionId, build: BuildId, edit: VersionEdit) -> Result<()>;
    /// States that `subject` is newer, older, ... than `object`. Fails with
    /// [`ErrorKind::Conflict`] if that contradicts what is already known.
    fn relate_versions(
        &self,
        id: CollectionId,
        subject: BuildId,
        choice: RelationChoice,
        object: BuildId,
    ) -> Result<()>;
    /// Follow a publisher's future versions, or stop with [`FollowMode::Off`].
    fn follow(&self, id: CollectionId, following: Following) -> Result<()>;
    /// Which earlier versions to keep. Removes nothing by itself: what the
    /// policy no longer asks for goes with the next update of the item, or when
    /// the user frees up space after [`Self::preview_cleanup`] has named it.
    /// Pinned versions stay.
    fn set_retention(&self, id: CollectionId, policy: RetentionPolicy) -> Result<()>;
    /// Keeps a version whatever the retention setting says, or lets the setting
    /// decide again. A pinned version is kept when this app replaces it. When
    /// another program replaces files, it is only kept if the item has a safety
    /// copy; a version of which files were lost that way is no longer shown as
    /// pinned.
    fn set_version_pinned(&self, id: CollectionId, build: BuildId, pinned: bool) -> Result<()>;
    /// What turning on the safety copy of an item would take now.
    fn keep_copy_needs(&self, id: CollectionId) -> Result<CopyNeeds>;
    /// "Keep a copy so that I can go back after another program changes it".
    /// Off at the start. On: everything of the installed version is stored, in
    /// a task in the background, and again whenever another state is recorded.
    /// [`ErrorKind::InsufficientSpace`] if it does not fit. Turning it off
    /// removes nothing; *Free up space* does.
    fn set_keep_copy(&self, id: CollectionId, keep: bool) -> Result<()>;
    /// Deletes the kept files of one version, pinned or not. Its description
    /// stays in the history. Fails with [`ErrorKind::Busy`] for the installed
    /// version. Completes with [`JobOutcome::CleanedUp`].
    fn remove_kept_version(&self, id: CollectionId, build: BuildId) -> Result<JobId>;
    fn storage_overview(&self) -> Result<StorageOverview>;
    /// "Free up space", for one item or for everything.
    fn preview_cleanup(&self, id: Option<CollectionId>) -> Result<CleanupPreview>;
    fn clean_up(&self, id: Option<CollectionId>) -> Result<JobId>;

    // --- Profiles and add-ons ---------------------------------------------

    fn packages(&self, id: CollectionId) -> Result<Vec<PackageInfo>>;
    /// Works out which files an add-on would consist of, for the user to review.
    /// Stores nothing. Completes with [`JobOutcome::ImportPreview`].
    fn preview_import(&self, item: CollectionId, from: PackageSource) -> Result<JobId>;
    /// Stores an add-on without enabling it. Completes with
    /// [`JobOutcome::PackageImported`].
    fn import_package(&self, request: ImportPackage) -> Result<JobId>;
    fn export_package(&self, id: PackageId, output: &Path) -> Result<JobId>;
    /// Fails with [`ErrorKind::Busy`] while the active profile uses it.
    fn delete_package(&self, id: PackageId) -> Result<()>;

    fn profiles(&self, id: CollectionId) -> Result<Vec<ProfileInfo>>;
    fn create_profile(&self, id: CollectionId, name: &str, packages: &[PackageId]) -> Result<ProfileId>;
    /// Changes which add-ons a profile uses and in which order. Files change
    /// only when the profile is applied through a preview, like any update.
    fn set_profile_packages(&self, id: ProfileId, packages: Vec<(PackageId, bool)>) -> Result<()>;
    fn duplicate_profile(&self, id: ProfileId, name: &str) -> Result<ProfileId>;
    fn rename_profile(&self, id: ProfileId, name: &str) -> Result<()>;
    /// Fails with [`ErrorKind::Busy`] for the active profile. Add-ons stay.
    fn delete_profile(&self, id: ProfileId) -> Result<()>;

    // --- Friends, groups and sharing --------------------------------------

    fn my_device(&self) -> Result<MyDevice>;
    fn set_display_name(&self, name: &str) -> Result<()>;
    fn friends(&self) -> Result<Vec<Friend>>;
    fn groups(&self) -> Result<Vec<GroupInfo>>;
    fn create_group(&self, name: &str) -> Result<GroupId>;
    /// `None` invites someone as a friend; otherwise into a group.
    fn create_invitation(&self, group: Option<GroupId>, role: Role) -> Result<Invitation>;
    /// Invitations made here that have not expired or been withdrawn, the
    /// newest first, used ones too.
    fn invitations(&self) -> Result<Vec<IssuedInvitation>>;
    /// An open invitation once more, with the same text.
    fn invitation(&self, id: InvitationId) -> Result<Invitation>;
    /// Makes an open invitation worthless and ends the offers that wait for it.
    fn withdraw_invitation(&self, id: InvitationId) -> Result<()>;
    /// Reads an invitation without contacting or changing anything. `text` may
    /// be a whole chat message that holds one, up to [`MAX_INVITATION_MESSAGE`];
    /// [`ErrorKind::LimitExceeded`] beyond that.
    fn inspect_invitation(&self, text: &str) -> Result<InvitationInfo>;
    /// Completes with [`JobOutcome::Done`] once the other side confirmed. Fails
    /// at once, changing nothing, unless the invitation is
    /// [`InvitationStanding::Acceptable`] and has not expired.
    fn accept_invitation(&self, text: &str) -> Result<JobId>;
    /// Only for members with a lower role than one's own, up to the one below it.
    /// The owner can make somebody else the owner and is an administrator then.
    fn set_role(&self, group: GroupId, device: DeviceId, role: Role) -> Result<()>;
    fn remove_member(&self, group: GroupId, device: DeviceId) -> Result<()>;
    /// The owner has to make somebody else the owner first.
    fn leave_group(&self, group: GroupId) -> Result<()>;
    fn remove_friend(&self, device: DeviceId) -> Result<()>;
    fn set_blocked(&self, device: DeviceId, blocked: bool) -> Result<()>;
    /// Exactly what would become visible to whom, before anything is shared.
    /// `None` is the installed version.
    fn preview_share(&self, id: CollectionId, build: Option<BuildId>) -> Result<SharePreview>;
    /// "Share my version". Adds to those who have access already; only
    /// [`Self::stop_sharing`] takes access away.
    fn share(&self, request: ShareRequest) -> Result<JobId>;
    fn stop_sharing(&self, id: CollectionId, audience: Audience) -> Result<()>;
    /// Items offered by friends and groups that have no local folder yet.
    fn shared_items(&self) -> Result<Vec<SharedItem>>;
    /// Remembers which local folder a shared item corresponds to.
    fn link_shared_item(&self, collection: CollectionId, target: LinkTarget) -> Result<()>;

    // --- Offers ------------------------------------------------------------

    /// Offers one version to friends and groups. Whoever it is for may download
    /// that version and is told when reachable. It replaces an earlier offer of
    /// the same folder to the same people and stays until it is taken back or
    /// everyone has answered. A folder offered to a group is added to what the
    /// group shares.
    fn offer(&self, request: OfferRequest) -> Result<OfferId>;
    /// Takes an offer back, and with it the access that only it gave, also in
    /// the middle of a download. Also removes an answered one from the list.
    fn withdraw_offer(&self, id: OfferId) -> Result<()>;
    /// What was offered from here, newest first.
    fn offers(&self) -> Result<Vec<Offer>>;
    /// What others offer to this PC, newest first.
    fn incoming_offers(&self) -> Result<Vec<IncomingOffer>>;
    fn answer_offer(&self, id: OfferId, answer: OfferAnswer) -> Result<()>;
    /// What friends and group members have installed of a folder that this PC
    /// and theirs share, as far as their devices said. Somebody who was only
    /// offered a version appears after getting it.
    fn friend_versions(&self, id: CollectionId) -> Result<Vec<FriendVersion>>;
    /// The size of a patch before it is made. `None` if a file list is not at
    /// hand, as for a folder that was never scanned. Quick enough to follow a
    /// choice in a list.
    fn estimate_patch(&self, base: PatchBase, new: PatchTarget) -> Result<Option<PatchEstimate>>;

    // --- Jobs ("Transfers") ------------------------------------------------

    /// Active jobs first, then finished ones, newest first.
    fn jobs(&self) -> Result<Vec<JobInfo>>;
    fn pause_job(&self, id: JobId) -> Result<()>;
    fn resume_job(&self, id: JobId) -> Result<()>;
    fn cancel_job(&self, id: JobId) -> Result<()>;
    /// Does the work of a failed or cancelled job again as a new job, which
    /// replaces it in the list. An install is worked out afresh and goes on by
    /// itself only if it would do the same as before and download no more than
    /// was shown; otherwise it fails with [`ErrorKind::SourceChanged`].
    fn retry_job(&self, id: JobId) -> Result<JobId>;
    /// Removes one finished job from the list.
    fn dismiss_job(&self, id: JobId) -> Result<()>;
    fn clear_finished_jobs(&self) -> Result<()>;

    // --- Settings, app updates, diagnostics -------------------------------

    fn settings(&self) -> Result<Settings>;
    fn save_settings(&self, settings: Settings) -> Result<()>;
    fn app_update(&self) -> Result<AppUpdateStatus>;
    fn check_for_app_update(&self) -> Result<JobId>;
    fn install_app_update(&self) -> Result<JobId>;
    /// A log bundle with local paths, names and keys removed.
    fn export_diagnostics(&self, output: &Path) -> Result<()>;
}
