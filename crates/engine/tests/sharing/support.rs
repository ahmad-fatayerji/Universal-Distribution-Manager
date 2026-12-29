use std::path::Path;
use std::time::Duration;

use udm_api::{
    Audience, Backend, Channel, ConflictChoice, InstallRequest, InstallSummary, JobOutcome, JobState, LinkTarget, Role,
    ShareRequest, SharedItem, UpdatePreview, UpdateSource, VersionEdit, VersionInfo,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_core::{BuildId, CalendarDate, CollectionId, DeviceId, GroupId};
use udm_engine::testing::{TestEngine, wait_for};

/// An engine that stays online, with a name others see. It waits for others as
/// long as the app does, so that a slow computer does not pass for a lost one.
pub fn person(name: &str) -> TestEngine {
    let test = TestEngine::with(|_| ());
    test.engine.set_display_name(name).unwrap();
    test
}

/// Starts the app again, and from here on it soon gives up on others. Only for
/// what must end without them: on a slow computer they can be there and still
/// be too late.
pub fn reopen_impatient(test: &mut TestEngine) {
    let network = test.config.network.as_mut().expect("tests set their own network");
    network.connect_timeout = Duration::from_secs(1);
    network.stall_timeout = Duration::from_secs(1);
    test.reopen();
}

/// The same with the time that it has at first.
pub fn reopen_patient(test: &mut TestEngine) {
    let network = test.config.network.as_mut().expect("tests set their own network");
    let usual = udm_network::Settings::default();
    (network.connect_timeout, network.stall_timeout) = (usual.connect_timeout, usual.stall_timeout);
    test.reopen();
}

pub fn id_of(test: &TestEngine) -> DeviceId {
    test.engine.my_device().unwrap().id
}

/// A small game: several files with several blocks each.
pub fn game(seed: u64) -> Tree {
    Tree::new()
        .file("game.exe", random_bytes(seed, 40_000))
        .file("data/levels.pak", random_bytes(seed + 1, 120_000))
        .file("data/sound.pak", random_bytes(seed + 2, 60_000))
}

/// The same with one file replaced.
pub fn patched(tree: &Tree, seed: u64) -> Tree {
    tree.clone().file("data/sound.pak", random_bytes(seed, 60_000))
}

/// `guest` accepts an invitation of `host`.
pub fn befriend(host: &TestEngine, guest: &TestEngine) {
    let invitation = host.engine.create_invitation(None, Role::Member).unwrap();
    guest.done(guest.engine.accept_invitation(&invitation.text).unwrap());
}

pub fn join(host: &TestEngine, guest: &TestEngine, group: GroupId, role: Role) {
    let invitation = host.engine.create_invitation(Some(group), role).unwrap();
    guest.done(guest.engine.accept_invitation(&invitation.text).unwrap());
}

pub fn friend(test: &TestEngine) -> Audience {
    Audience::Friend { id: id_of(test), name: String::new() }
}

pub fn date(year: u16, month: u8, day: u8) -> CalendarDate {
    CalendarDate::new(year, month, day).unwrap()
}

/// "Share my version", named `name`.
pub fn share(test: &TestEngine, item: CollectionId, audience: Vec<Audience>, name: &str, follows: &[BuildId]) {
    let version = VersionEdit { number: Some(name.to_owned()), ..VersionEdit::default() };
    let request = ShareRequest {
        item,
        audience,
        version,
        follows: follows.to_vec(),
        channel: Channel::Stable,
        allow_uploads: true,
    };
    test.done(test.engine.share(request).unwrap());
}

pub fn current(test: &TestEngine, item: CollectionId) -> VersionInfo {
    let detail = test.engine.item(item).unwrap();
    detail.versions.into_iter().find(|version| version.is_current).expect("a current version")
}

/// Waits until a shared item with this name is offered.
#[track_caller]
pub fn offered(test: &TestEngine, name: &str) -> SharedItem {
    wait_for(&format!("the shared item {name}"), || {
        test.engine.shared_items().unwrap().into_iter().find(|item| item.name == name)
    })
}

/// Waits until the item lists a version with this number that someone offers.
#[track_caller]
pub fn version(test: &TestEngine, item: CollectionId, number: &str) -> VersionInfo {
    wait_for(&format!("version {number}"), || {
        let detail = test.engine.item(item).unwrap();
        let wanted = |v: &VersionInfo| v.number.as_ref().is_some_and(|n| n.value == number) && !v.peers.is_empty();
        detail.versions.into_iter().find(wanted)
    })
}

#[track_caller]
pub fn preview(test: &TestEngine, item: CollectionId, build: BuildId) -> UpdatePreview {
    let job = test.engine.preview_update(UpdateSource::Version { item, build }).unwrap();
    match test.done(job) {
        JobOutcome::Preview(preview) => *preview,
        other => panic!("no preview: {other:?}"),
    }
}

#[track_caller]
pub fn install(test: &TestEngine, item: CollectionId, build: BuildId) -> InstallSummary {
    switch(test, UpdateSource::Version { item, build })
}

/// Previews and installs.
#[track_caller]
pub fn switch(test: &TestEngine, source: UpdateSource) -> InstallSummary {
    let JobOutcome::Preview(preview) = test.done(test.engine.preview_update(source).unwrap()) else {
        panic!("no preview")
    };
    let request = InstallRequest {
        preview: preview.id,
        keep_previous: preview.keep_previous_default,
        conflicts: ConflictChoice::Stop,
    };
    match test.done(test.engine.install(request).unwrap()) {
        JobOutcome::Installed(summary) => summary,
        other => panic!("not installed: {other:?}"),
    }
}

/// Takes a shared item into a new folder and installs its offered version.
#[track_caller]
pub fn receive(test: &TestEngine, name: &str, folder: &Path) -> CollectionId {
    let shared = offered(test, name);
    test.engine.link_shared_item(shared.collection, LinkTarget::NewFolder(folder.to_owned())).unwrap();
    install(test, shared.collection, shared.versions[0].build);
    shared.collection
}

/// Waits until this version is installed and nothing is being done any more.
#[track_caller]
pub fn installed(test: &TestEngine, item: CollectionId, number: &str) {
    wait_for(&format!("version {number} to be installed"), || {
        let jobs = test.engine.jobs().unwrap();
        let mut jobs = jobs.iter().filter(|job| job.collection == Some(item));
        let failed = jobs.clone().find(|job| matches!(job.state, JobState::Failed(_)));
        assert!(failed.is_none(), "version {number} is not installed: {failed:?}");
        let busy = jobs.any(|job| job.state.is_active());
        let version = current(test, item).number.map(|number| number.value);
        (!busy && version.as_deref() == Some(number)).then_some(())
    });
}
