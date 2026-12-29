use std::path::PathBuf;

use udm_api::*;

use super::DemoBackend;
use crate::cli::DemoState;

pub(super) fn demo() -> DemoBackend {
    DemoBackend::manual(DemoState::Full)
}

pub(super) fn find(backend: &DemoBackend, name: &str) -> LibraryItem {
    backend.library().unwrap().into_iter().find(|i| i.name == name).unwrap()
}

pub(super) fn finished(backend: &DemoBackend, id: JobId) -> JobState {
    backend.advance(600.0);
    backend.jobs().unwrap().into_iter().find(|j| j.id == id).unwrap().state
}

pub(super) fn preview(backend: &DemoBackend, source: UpdateSource) -> UpdatePreview {
    let job = backend.preview_update(source).unwrap();
    match finished(backend, job) {
        JobState::Completed(JobOutcome::Preview(preview)) => *preview,
        other => panic!("no preview: {other:?}"),
    }
}

pub(super) fn version_preview(backend: &DemoBackend, title: &str) -> UpdatePreview {
    let item = find(backend, "Project Meridian").id;
    let build = backend.versions(item).unwrap().into_iter().find(|v| v.title() == title).unwrap().build;
    preview(backend, UpdateSource::Version { item, build })
}

#[test]
fn previews_cover_every_situation() {
    let backend = demo();
    assert!(version_preview(&backend, "V1.4.2").can_install(true));
    assert!(!version_preview(&backend, "December Update").conflicts.is_empty());
    assert!(version_preview(&backend, "Experimental Multiplayer Build").unavailable_bytes > 0);
    assert!(!version_preview(&backend, "V1.3.9").disk.is_sufficient(true));
    assert!(matches!(version_preview(&backend, "V1.4.0").relationship, Relationship::Older(_)));
    let same = version_preview(&backend, "V1.4.1");
    assert!(same.is_same_version());
    assert_eq!(same.download_bytes, 0);
}

#[test]
fn installing_changes_the_current_version_and_says_so() {
    let backend = demo();
    let mut events = backend.subscribe();
    let preview = version_preview(&backend, "V1.4.2");
    let request = InstallRequest { preview: preview.id, keep_previous: true, conflicts: ConflictChoice::Stop };
    let job = backend.install(request).unwrap();
    assert!(matches!(finished(&backend, job), JobState::Completed(JobOutcome::Installed(_))));
    assert_eq!(find(&backend, "Project Meridian").version.unwrap().title(), "V1.4.2");
    let mut library_changed = false;
    while let Ok(event) = events.try_recv() {
        library_changed |= matches!(event, Event::LibraryChanged);
    }
    assert!(library_changed);
}

#[test]
fn conflicts_stop_an_install_until_a_choice_is_made() {
    let backend = demo();
    let preview = version_preview(&backend, "December Update");
    let request = |conflicts| InstallRequest { preview: preview.id, keep_previous: false, conflicts };
    let error = backend.install(request(ConflictChoice::Stop)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Conflict);
    assert!(backend.install(request(ConflictChoice::KeepCopies)).is_ok());
}

#[test]
fn paused_jobs_do_not_advance_and_cancelled_ones_end() {
    let backend = demo();
    let running =
        |backend: &DemoBackend| backend.jobs().unwrap().into_iter().find(|j| j.subject == "Orbital Sandbox").unwrap();
    let done = |job: JobInfo| match job.state {
        JobState::Running(live) | JobState::Paused(live) => live.progress.done_bytes,
        other => panic!("not active: {other:?}"),
    };
    let id = running(&backend).id;
    backend.pause_job(id).unwrap();
    let before = done(running(&backend));
    backend.advance(10.0);
    assert_eq!(done(running(&backend)), before);
    backend.resume_job(id).unwrap();
    backend.advance(10.0);
    assert!(done(running(&backend)) > before);
    backend.cancel_job(id).unwrap();
    assert!(matches!(running(&backend).state, JobState::Cancelled));
}

#[test]
fn a_new_folder_is_prepared_and_then_ready() {
    let backend = demo();
    let request = AddFolder { path: PathBuf::from("D:/New/Stuff"), name: "Stuff".into(), exclude: vec![] };
    let (_, job) = backend.add_folder(request).unwrap();
    assert_eq!(find(&backend, "Stuff").status, ItemStatus::Preparing);
    finished(&backend, job);
    let item = find(&backend, "Stuff");
    assert_eq!(item.status, ItemStatus::Ready);
    assert_eq!(item.version.unwrap().title(), UNKNOWN_VERSION);
}

#[test]
fn the_running_download_ends_with_the_new_version_in_place() {
    let backend = demo();
    let mut events = backend.subscribe();
    assert_eq!(find(&backend, "Orbital Sandbox").status, ItemStatus::Busy);
    backend.advance(600.0);
    let item = find(&backend, "Orbital Sandbox");
    assert_eq!(item.version.unwrap().title(), "Milestone 12");
    assert_eq!(item.status, ItemStatus::Ready);
    // While time went by, a followed friend offered something new.
    let mut offers = 0;
    while let Ok(event) = events.try_recv() {
        offers += usize::from(matches!(event, Event::VersionOffered { .. }));
    }
    assert_eq!(offers, 1);
    assert!(matches!(find(&backend, "Brand Design Kit").status, ItemStatus::OtherVersionAvailable { .. }));
}

#[test]
fn a_busy_folder_refuses_other_work() {
    let backend = demo();
    let item = find(&backend, "Orbital Sandbox").id;
    assert_eq!(backend.check_files(item).unwrap_err().kind(), ErrorKind::Busy);
}

fn addons(backend: &DemoBackend) -> (Vec<PackageInfo>, ProfileInfo) {
    let item = find(backend, "Project Meridian").id;
    let active = backend.profiles(item).unwrap().into_iter().find(|p| p.is_active).unwrap();
    (backend.packages(item).unwrap(), active)
}

#[test]
fn add_ons_that_do_not_fit_or_touch_protected_files_cannot_be_enabled() {
    let backend = demo();
    let (packages, active) = addons(&backend);
    let mut refused = Vec::new();
    for package in packages.iter().filter(|p| p.fit != PackageFit::Fits) {
        refused.push(backend.set_profile_packages(active.id, vec![(package.id, true)]).unwrap_err().kind());
    }
    assert_eq!(refused, [ErrorKind::IncompatibleBase, ErrorKind::ProtectedComponent]);
}

#[test]
fn overlaps_follow_the_order_and_what_is_switched_on() {
    let backend = demo();
    let (packages, active) = addons(&backend);
    let (textures, lighting) = (packages[0].id, packages[1].id);
    assert_eq!(active.overlaps[0].used, lighting);
    backend.set_profile_packages(active.id, vec![(lighting, true), (textures, true)]).unwrap();
    let (_, active) = addons(&backend);
    assert_eq!(active.overlaps[0].used, textures);
    assert!(active.needs_apply);
    backend.set_profile_packages(active.id, vec![(lighting, false), (textures, true)]).unwrap();
    assert!(addons(&backend).1.overlaps.is_empty());
}

#[test]
fn an_update_switches_off_add_ons_that_no_longer_fit() {
    let backend = demo();
    let preview = version_preview(&backend, "V1.4.2");
    assert_eq!(preview.dropped_packages, ["Better Lighting"]);
    install(&backend, &preview);
    let (packages, active) = addons(&backend);
    let lighting = packages.iter().find(|p| p.name == "Better Lighting").unwrap();
    assert!(matches!(lighting.fit, PackageFit::DoesNotFit { .. }));
    let entry = active.packages.iter().find(|e| e.package == lighting.id).unwrap();
    assert!(!entry.enabled && entry.switched_off_by_update);
    // Nothing is left to drop, and the way back needs no download.
    let back = version_preview(&backend, "V1.4.1");
    assert!(back.dropped_packages.is_empty());
    assert_eq!(back.download_bytes, 0);
}

fn install(backend: &DemoBackend, preview: &UpdatePreview) {
    let request = InstallRequest { preview: preview.id, keep_previous: true, conflicts: ConflictChoice::KeepCopies };
    let job = backend.install(request).unwrap();
    assert!(matches!(finished(backend, job), JobState::Completed(JobOutcome::Installed(_))));
}

#[test]
fn a_shared_folder_can_be_received_into_a_new_one() {
    let backend = demo();
    let shared = backend.shared_items().unwrap().remove(0);
    let target = LinkTarget::NewFolder(PathBuf::from("D:/Games/Voxel Workshop"));
    backend.link_shared_item(shared.collection, target).unwrap();
    let source = UpdateSource::Version { item: shared.collection, build: shared.versions[0].build };
    let preview = preview(&backend, source);
    assert_eq!(preview.download_bytes, preview.full_size);
    install(&backend, &preview);
    let versions = backend.versions(shared.collection).unwrap();
    assert_eq!(versions.len(), shared.versions.len());
    let current: Vec<_> = versions.iter().filter(|version| version.is_current).map(|version| version.build).collect();
    assert_eq!(current, [shared.versions[0].build]);
}

#[test]
fn a_cleanup_frees_what_was_announced_and_then_nothing_more() {
    let backend = demo();
    let announced = backend.preview_cleanup(None).unwrap().freed_bytes;
    assert_eq!(backend.storage_overview().unwrap().reclaimable_bytes, announced);
    let id = backend.clean_up(None).unwrap();
    // Not long enough for the running download, which would keep one version more.
    backend.advance(5.0);
    let state = backend.jobs().unwrap().into_iter().find(|job| job.id == id).unwrap().state;
    let JobState::Completed(JobOutcome::CleanedUp { freed_bytes }) = state else {
        panic!("the cleanup did not finish: {state:?}")
    };
    assert_eq!(freed_bytes, announced);
    assert_eq!(backend.preview_cleanup(None).unwrap().freed_bytes, 0);
}

#[test]
fn invitations_lead_to_a_friend_or_a_group_unless_they_expired() {
    let backend = demo();
    let accept = |text: &str| {
        let job = backend.accept_invitation(text).unwrap();
        finished(&backend, job)
    };
    assert!(matches!(accept("udm1-friend"), JobState::Completed(_)));
    assert!(backend.friends().unwrap().iter().any(|f| f.name == "Morgan"));
    assert!(matches!(accept("udm1-group"), JobState::Completed(_)));
    assert!(backend.groups().unwrap().iter().any(|g| g.name == "Weekend Builders"));
    assert!(matches!(accept("udm1-expired"), JobState::Failed(_)));
    assert!(backend.accept_invitation("hello").is_err());
}

#[test]
fn withdrawing_a_name_leaves_the_number_or_nothing() {
    let backend = demo();
    let item = find(&backend, "Project Meridian").id;
    let title = |build| backend.versions(item).unwrap().into_iter().find(|v| v.build == build).unwrap().title;
    let latest = backend.versions(item).unwrap()[0].build;
    let edit = |name: &str| VersionEdit { name: Some(name.into()), ..VersionEdit::default() };
    backend.edit_version(item, latest, edit("Harbour fix")).unwrap();
    assert_eq!(title(latest).as_deref(), Some("Harbour fix"));
    backend.edit_version(item, latest, edit("")).unwrap();
    assert_eq!(title(latest).as_deref(), Some("V1.4.2"));
}

#[test]
fn the_world_has_every_item_state_and_the_asked_for_alternatives() {
    let statuses: Vec<_> = demo().library().unwrap().into_iter().map(|i| i.status).collect();
    for wanted in [
        ItemStatus::Preparing,
        ItemStatus::Ready,
        ItemStatus::ChangedLocally,
        ItemStatus::NeedsRecovery,
        ItemStatus::Missing,
        ItemStatus::Busy,
    ] {
        assert!(statuses.contains(&wanted), "{wanted:?}");
    }
    assert!(DemoBackend::manual(DemoState::Empty).library().unwrap().is_empty());
    let error = DemoBackend::manual(DemoState::Error).library().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Database);
}

#[test]
fn a_changed_folder_says_what_differs() {
    let demo = demo();
    let changed = demo.library().unwrap().into_iter().find(|item| item.status == ItemStatus::ChangedLocally).unwrap();
    let changes = demo.item(changed.id).unwrap().changes.unwrap();
    assert_eq!((changes.files.count, changes.updated_by.as_deref()), (3, Some("Steam")));
    let ready = demo.library().unwrap().into_iter().find(|item| item.status == ItemStatus::Ready).unwrap();
    assert!(demo.item(ready.id).unwrap().changes.is_none());
}
