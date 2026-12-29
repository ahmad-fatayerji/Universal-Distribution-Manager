//! What the interface needs beyond the everyday paths: reviewing an add-on,
//! removing one kept version, jobs that are tried again or removed, and the
//! states that are hard to come by.

use std::path::PathBuf;

use udm_api::*;

use super::DemoBackend;
use super::tests::{demo, find, finished, preview, version_preview};
use crate::cli::DemoState;

fn import_preview(backend: &DemoBackend, item: CollectionId, from: PackageSource) -> ImportPreview {
    let job = backend.preview_import(item, from).unwrap();
    match finished(backend, job) {
        JobState::Completed(JobOutcome::ImportPreview(preview)) => *preview,
        other => panic!("no preview: {other:?}"),
    }
}

fn job(backend: &DemoBackend, id: JobId) -> JobInfo {
    backend.jobs().unwrap().into_iter().find(|job| job.id == id).unwrap()
}

fn events(receiver: &mut EventReceiver) -> Vec<Event> {
    std::iter::from_fn(|| receiver.try_recv().ok()).collect()
}

#[test]
fn every_source_of_an_add_on_is_reviewed_first() {
    let backend = demo();
    let meridian = find(&backend, "Project Meridian").id;
    let folder = import_preview(&backend, meridian, PackageSource::Folder("D:/Mods/Sky".into()));
    assert_eq!(folder.suggested_name, "Sky");
    assert_eq!(folder.files.iter().filter(|file| file.looks_private).count(), 2);
    assert!(folder.files.is_sorted_by(|a, b| a.path < b.path));
    let copy = import_preview(&backend, meridian, PackageSource::ModifiedCopy("D:/Copy".into()));
    for change in [ImportChange::Added, ImportChange::Replaced, ImportChange::Removed] {
        assert!(copy.files.iter().any(|file| file.change == change), "{change:?}");
    }
    assert!(import_preview(&backend, meridian, PackageSource::CurrentChanges).files.is_empty());
    let same = PackageSource::Folder("D:/Unchanged".into());
    assert!(import_preview(&backend, meridian, same).files.is_empty());
    let hollow = find(&backend, "Hollow Reach").id;
    let mut changed = import_preview(&backend, hollow, PackageSource::CurrentChanges).files;
    changed.retain(|file| file.change == ImportChange::Replaced);
    let id = backend.check_files(hollow).unwrap();
    let JobState::Completed(JobOutcome::Checked(report)) = finished(&backend, id) else { panic!("not checked") };
    let mut modified = report.modified;
    modified.sort();
    assert_eq!(changed.into_iter().map(|file| file.path).collect::<Vec<_>>(), modified, "both tell the same");
    let file = import_preview(&backend, meridian, PackageSource::File("D:/Sky.udmaddon".into()));
    assert!(!file.files.is_empty() && file.files.iter().all(|file| !file.looks_private));
}

#[test]
fn what_is_left_out_is_not_captured() {
    let backend = demo();
    let meridian = find(&backend, "Project Meridian").id;
    let from = PackageSource::ModifiedCopy("D:/Copy".into());
    let preview = import_preview(&backend, meridian, from.clone());
    let leave_out = preview.files.iter().filter(|file| file.looks_private).map(|file| file.path.clone()).collect();
    let request = ImportPackage { item: meridian, name: "Sky".into(), from, leave_out };
    let id = backend.import_package(request).unwrap();
    let JobState::Completed(JobOutcome::PackageImported(id)) = finished(&backend, id) else { panic!("not added") };
    let package = backend.packages(meridian).unwrap().into_iter().find(|p| p.id == id).unwrap();
    assert_eq!(package.added + package.replaced + package.removed, preview.files.len() as u64 - 2);
}

#[test]
fn one_kept_version_is_removed_and_stays_in_the_history() {
    let backend = demo();
    let meridian = find(&backend, "Project Meridian").id;
    let version = |title: &str| backend.versions(meridian).unwrap().into_iter().find(|v| v.title() == title).unwrap();
    let installed = backend.remove_kept_version(meridian, version("V1.4.1").build).unwrap_err();
    assert_eq!(installed.kind(), ErrorKind::Busy);
    let (kept, count) = (version("V1.4.0"), backend.versions(meridian).unwrap().len());
    assert!(kept.pinned && kept.kept_bytes > 0);
    let before = find(&backend, "Project Meridian").history_bytes;
    let id = backend.remove_kept_version(meridian, kept.build).unwrap();
    let state = finished(&backend, id);
    assert!(
        matches!(state, JobState::Completed(JobOutcome::CleanedUp { freed_bytes }) if freed_bytes == kept.kept_bytes)
    );
    let removed = version("V1.4.0");
    assert_eq!((removed.kept_bytes, removed.pinned, removed.availability), (0, false, Availability::Unavailable));
    assert_eq!(backend.versions(meridian).unwrap().len(), count);
    assert_eq!(find(&backend, "Project Meridian").history_bytes, before - kept.kept_bytes);
    // Nobody has it, so it cannot be installed any more.
    let back = version_preview(&backend, "V1.4.0");
    assert!(back.unavailable_bytes > 0 && !back.can_install(false));
}

#[test]
fn a_version_that_was_not_kept_cannot_be_gone_back_to_without_its_files() {
    for (keep_previous, available) in [(false, Availability::Unavailable), (true, Availability::Offline)] {
        let backend = demo();
        let next = version_preview(&backend, "V1.4.2");
        let request = InstallRequest { preview: next.id, keep_previous, conflicts: ConflictChoice::Stop };
        let id = backend.install(request).unwrap();
        finished(&backend, id);
        let item = find(&backend, "Project Meridian").id;
        let left = backend.versions(item).unwrap().into_iter().find(|v| v.title() == "V1.4.1").unwrap();
        assert_eq!(left.availability, available);
        assert_eq!(version_preview(&backend, "V1.4.1").can_install(false), keep_previous);
    }
}

#[test]
fn only_a_change_of_version_keeps_the_previous_one() {
    let backend = demo();
    let hollow = find(&backend, "Hollow Reach").id;
    let restore = preview(&backend, UpdateSource::Restore { item: hollow });
    let request = InstallRequest { preview: restore.id, keep_previous: true, conflicts: ConflictChoice::Stop };
    let id = backend.install(request).unwrap();
    let JobState::Completed(JobOutcome::Installed(summary)) = finished(&backend, id) else { panic!("not restored") };
    assert!(!summary.kept_previous);
}

#[test]
fn a_failed_job_is_tried_again_in_its_place_and_can_be_removed() {
    let backend = demo();
    let failed = backend.jobs().unwrap().into_iter().find(|j| matches!(j.state, JobState::Failed(_))).unwrap();
    assert!(failed.can_retry && failed.update.is_some());
    let mut receiver = backend.subscribe();
    let again = backend.retry_job(failed.id).unwrap();
    assert!(events(&mut receiver).iter().any(|e| matches!(e, Event::JobsRemoved(ids) if ids == &[failed.id])));
    assert!(!backend.jobs().unwrap().iter().any(|job| job.id == failed.id));
    assert!(matches!(finished(&backend, again), JobState::Completed(JobOutcome::Installed(_))));
    assert!(!job(&backend, again).can_retry);
    assert_eq!(backend.retry_job(again).unwrap_err().kind(), ErrorKind::Unsupported);
    backend.dismiss_job(again).unwrap();
    assert!(!backend.jobs().unwrap().iter().any(|job| job.id == again));
    assert!(matches!(&events(&mut receiver)[..], [.., Event::JobsRemoved(ids)] if ids == &[again]));
    backend.clear_finished_jobs().unwrap();
    assert!(matches!(&events(&mut receiver)[..], [Event::JobsRemoved(_)]));
}

#[test]
fn an_install_that_would_differ_is_not_started_by_itself() {
    let backend = demo();
    let preview = version_preview(&backend, "V1.4.2");
    let request = InstallRequest { preview: preview.id, keep_previous: true, conflicts: ConflictChoice::Stop };
    let id = backend.install(request).unwrap();
    backend.cancel_job(id).unwrap();
    assert!(job(&backend, id).can_retry);
    // The version was installed by another way in the meantime.
    let other = version_preview(&backend, "V1.4.2");
    let request = InstallRequest { preview: other.id, keep_previous: true, conflicts: ConflictChoice::Stop };
    let done = backend.install(request).unwrap();
    finished(&backend, done);
    let again = backend.retry_job(id).unwrap();
    let JobState::Failed(failure) = job(&backend, again).state else { panic!("it started by itself") };
    assert_eq!(failure.kind, ErrorKind::SourceChanged);
}

#[test]
fn the_whole_job_never_goes_back_although_phases_start_again() {
    let backend = demo();
    let preview = version_preview(&backend, "V1.4.2");
    let request = InstallRequest { preview: preview.id, keep_previous: true, conflicts: ConflictChoice::Stop };
    let id = backend.install(request).unwrap();
    let mut seen = Vec::new();
    while let JobState::Running(live) = job(&backend, id).state {
        seen.push((live.progress.phase, live.progress.done_bytes, live.overall.unwrap()));
        backend.advance(0.5);
    }
    assert!(seen.is_sorted_by(|a, b| a.2 <= b.2));
    assert!(seen.windows(2).any(|pair| pair[0].0 != pair[1].0 && pair[1].1 < pair[0].1));
}

#[test]
fn space_is_judged_by_what_is_asked_for_and_history_is_the_real_amount() {
    let backend = demo();
    let tight = version_preview(&backend, "V1.3.9");
    assert!(!tight.disk.is_sufficient(true) && tight.disk.is_sufficient(false));
    let keep = |keep_previous| InstallRequest { preview: tight.id, keep_previous, conflicts: ConflictChoice::Stop };
    assert_eq!(backend.install(keep(true)).unwrap_err().kind(), ErrorKind::InsufficientSpace);
    assert!(backend.install(keep(false)).is_ok());
    // Keeping is off by default for this folder, and still the amount is told.
    let single = find(&backend, "studio-reference.mkv").id;
    let build = backend.versions(single).unwrap()[1].build;
    let with_copies = preview(&backend, UpdateSource::Version { item: single, build });
    assert!(with_copies.keep_previous_default, "whoever wants copies wants to go back");
    backend.set_keep_copy(single, false).unwrap();
    let older = preview(&backend, UpdateSource::Version { item: single, build });
    assert!(!older.keep_previous_default && older.disk.kept_history > 0);
    let restore = preview(&backend, UpdateSource::Restore { item: single });
    assert_eq!(restore.disk.kept_history, 0);
}

#[test]
fn a_program_that_holds_files_blocks_one_preview() {
    let backend = demo();
    let single = find(&backend, "studio-reference.mkv").id;
    let source = UpdateSource::Version { item: single, build: backend.versions(single).unwrap()[1].build };
    let blocked = preview(&backend, source.clone());
    assert_eq!(blocked.blocked_by, ["VLC media player"]);
    let request = |preview| InstallRequest { preview, keep_previous: false, conflicts: ConflictChoice::Stop };
    assert_eq!(backend.install(request(blocked.id)).unwrap_err().kind(), ErrorKind::FileInUse);
    let free = preview(&backend, source);
    assert!(free.blocked_by.is_empty());
    assert!(backend.install(request(free.id)).is_ok());
}

#[test]
fn a_check_finds_damage_that_nothing_else_shows() {
    let backend = demo();
    let single = find(&backend, "studio-reference.mkv");
    assert!(!matches!(single.status, ItemStatus::ChangedLocally));
    let id = backend.check_files(single.id).unwrap();
    let JobState::Completed(JobOutcome::Checked(report)) = finished(&backend, id) else { panic!("not checked") };
    assert!(!report.is_healthy());
}

#[test]
fn a_share_and_an_invitation_can_fail_after_a_while() {
    let backend = demo();
    let kit = find(&backend, "Brand Design Kit").id;
    let preview = backend.preview_share(kit, None).unwrap();
    assert!(preview.shared_with.is_empty() && !preview.uploads_allowed);
    let request = ShareRequest {
        item: kit,
        audience: preview.audiences[..1].to_vec(),
        version: VersionEdit::default(),
        follows: Vec::new(),
        channel: Channel::Stable,
        allow_uploads: true,
    };
    let id = backend.share(request.clone()).unwrap();
    backend.advance(2.0);
    assert!(matches!(job(&backend, id).state, JobState::Failed(_)));
    assert!(backend.preview_share(kit, None).unwrap().shared_with.is_empty());
    let again = backend.retry_job(id).unwrap();
    assert!(matches!(finished(&backend, again), JobState::Completed(_)));
    let shared = backend.preview_share(kit, None).unwrap();
    assert_eq!((shared.shared_with, shared.uploads_allowed), (request.audience, true));

    let id = backend.accept_invitation("udm1-lost").unwrap();
    backend.advance(1.0);
    assert!(job(&backend, id).state.is_active());
    assert!(matches!(finished(&backend, id), JobState::Failed(_)));
}

#[test]
fn paths_patches_and_new_folders_say_what_they_are() {
    let backend = demo();
    let inspect = |path: &str| backend.inspect_path(&PathBuf::from(path));
    assert_eq!(inspect("D:/Missing/Game").unwrap_err().kind(), ErrorKind::NotFound);
    assert!(inspect("D:/Games/New folder").unwrap().is_empty);
    assert!(!inspect("D:/Games/Racer").unwrap().is_empty);
    let publisher = |name: &str| backend.inspect_patch(&PathBuf::from(name)).unwrap().publisher;
    assert_eq!(publisher("a.udmpatch").unwrap().name, "Robin");
    assert_eq!(publisher("stranger.udmpatch").unwrap().name, "");
    assert_eq!(publisher("unsigned.udmpatch"), None);

    let shared = backend.shared_items().unwrap().remove(0);
    let target = LinkTarget::NewFolder("D:/Games/Workshop".into());
    backend.link_shared_item(shared.collection, target).unwrap();
    let source = UpdateSource::Version { item: shared.collection, build: shared.versions[0].build };
    assert_eq!(preview(&backend, source).from, None);
}

#[test]
fn a_patch_may_lead_to_a_version_that_is_here_or_be_identical() {
    let backend = DemoBackend::manual(DemoState::Full);
    let item = backend.library().expect("library")[0].id;
    let versions = backend.versions(item).expect("versions");
    let current = versions.iter().find(|v| v.is_current).expect("installed").build;
    let kept = versions.iter().find(|v| !v.is_current && v.kept_bytes > 0).expect("kept").build;
    let gone = versions.iter().find(|v| !v.is_current && v.kept_bytes == 0).expect("not kept").build;
    let patch = |new, base| CreatePatch {
        new,
        base,
        output: "D:/Out/a.udmpatch".into(),
        preset: Preset::Balanced,
        label: None,
        notes: String::new(),
    };
    let known = |build| PatchTarget::KnownVersion { item, build };
    let old = |build| PatchBase::KnownVersion { item, build };
    let outcome = |request: CreatePatch| {
        let job = backend.create_patch(request).expect("started");
        backend.advance(20.0);
        let jobs = backend.jobs().expect("jobs");
        jobs.into_iter().find(|j| j.id == job).expect("listed").state
    };
    assert!(matches!(outcome(patch(known(current), old(kept))), JobState::Completed(JobOutcome::PatchCreated(_))));
    assert!(matches!(outcome(patch(known(kept), old(kept))), JobState::Completed(JobOutcome::NothingToPatch)));
    let folder = backend.library().expect("library")[0].path.clone();
    let same = patch(PatchTarget::Folder(folder.clone()), PatchBase::OldFolder(folder));
    assert!(matches!(outcome(same), JobState::Completed(JobOutcome::NothingToPatch)));
    for request in [patch(known(gone), old(kept)), patch(known(current), old(gone))] {
        let refused = backend.create_patch(request).expect_err("its files are not here");
        assert_eq!(refused.kind(), ErrorKind::MissingData);
    }
}

#[test]
fn there_is_a_world_without_sharing_and_one_without_friends() {
    let private = DemoBackend::manual(DemoState::Private);
    assert!(!private.settings().unwrap().sharing_enabled);
    assert!(!private.library().unwrap().is_empty());
    let alone = DemoBackend::manual(DemoState::Alone);
    assert!(alone.settings().unwrap().sharing_enabled);
    assert!(alone.friends().unwrap().is_empty() && alone.groups().unwrap().is_empty());
    assert!(alone.library().unwrap().iter().all(|item| item.shared_with == 0));
}
