//! Taking folders that are here already into something shared.

use udm_api::{
    Availability, Backend, ErrorKind, ImportPackage, JobOutcome, LinkTarget, PackageSource, RetentionPolicy,
    UpdateSource,
};
use udm_core::testkit::{Tree, random_bytes};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};

use super::support::*;

#[test]
fn a_folder_much_like_the_shared_one_is_suggested_and_updated() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let first = game(500);
    let second = patched(&first, 963);
    let item = alex.add(&alex.folder("Game", &second));
    sam.add(&sam.folder("Photos", &Tree::new().file("a.jpg", random_bytes(502, 90_000))));
    let folder = sam.folder("My old copy", &first);
    let mine = sam.add(&folder);
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "2", &[]);
    offered(&sam, "Game");
    wait_for("a suggestion", || {
        (sam.engine.shared_items().unwrap()[0].suggested_match.as_deref()? == folder).then_some(())
    });
    sam.engine.link_shared_item(item, LinkTarget::ExistingFolder(folder.clone())).unwrap();
    assert!(sam.engine.item(mine).is_err());
    let summary = install(&sam, item, version(&sam, item, "2").build);
    assert_eq!(summary.downloaded_bytes, 60_000);
    assert_folder(&folder, &second);
}

#[test]
fn everything_an_item_has_here_goes_on_when_it_is_linked() {
    let (alex, eve, mut sam) = (person("Alex"), person("Eve"), person("Sam"));
    let first = game(510);
    let second = patched(&first, 964);
    let source = alex.folder("Game", &first);
    let theirs = alex.add(&source);
    befriend(&alex, &sam);
    share(&alex, theirs, vec![friend(&sam)], "1", &[]);
    let folder = sam.path("Game");
    receive(&sam, "Game", &folder);
    sam.engine.set_retention(theirs, RetentionPolicy::KeepAll).unwrap();
    let version_1 = current(&sam, theirs).build;
    second.write_to(&source);
    share(&alex, theirs, vec![friend(&sam)], "2", &[version_1]);
    install(&sam, theirs, version(&sam, theirs, "2").build);
    let kept = |sam: &TestEngine, item| {
        let versions = sam.engine.item(item).unwrap().versions;
        versions.into_iter().find(|version| version.build == version_1).unwrap()
    };
    assert_eq!(kept(&sam, theirs).availability, Availability::Offline, "the previous version is kept");

    let overlay =
        Tree::new().file("mods/extra.dat", random_bytes(512, 20_000)).file("game.exe", random_bytes(513, 9_000));
    let request = ImportPackage {
        item: theirs,
        name: "Extra".into(),
        from: PackageSource::Folder(sam.folder("overlay", &overlay)),
        leave_out: Vec::new(),
    };
    let JobOutcome::PackageImported(package) = sam.done(sam.engine.import_package(request).unwrap()) else {
        panic!("no add-on")
    };
    let profile = sam.engine.create_profile(theirs, "Modded", &[package]).unwrap();
    switch(&sam, UpdateSource::Profile { item: theirs, profile: Some(profile) });

    // Eve publishes the same game as an item of her own.
    let shared = eve.add(&eve.folder("Same game", &second));
    befriend(&eve, &sam);
    share(&eve, shared, vec![friend(&sam)], "two", &[]);
    let offer = offered(&sam, "Same game");
    assert_eq!(offer.suggested_match.as_deref(), Some(folder.as_path()));
    let before = Tree::read_from(&folder);
    sam.engine.link_shared_item(shared, LinkTarget::ExistingFolder(folder.clone())).unwrap();
    wait_for("the rules of the shared item", || {
        sam.engine.jobs().unwrap().iter().all(|job| !job.state.is_active()).then_some(())
    });
    assert_eq!(Tree::read_from(&folder), before);

    // With everybody gone, all of it still works from what is here.
    alex.engine.close();
    eve.engine.close();
    reopen_impatient(&mut sam);
    assert_eq!(kept(&sam, shared).availability, Availability::Offline);
    let detail = sam.engine.item(shared).unwrap();
    assert_eq!(detail.versions.iter().filter(|version| version.dates.installed.is_some()).count(), 2);
    let profiles = sam.engine.profiles(shared).unwrap();
    assert!(profiles.len() == 1 && profiles[0].is_active && !profiles[0].needs_apply, "{profiles:?}");
    assert_eq!(sam.engine.packages(shared).unwrap().len(), 1);
    switch(&sam, UpdateSource::Profile { item: shared, profile: None });
    assert_folder(&folder, &second);
    install(&sam, shared, version_1);
    assert_folder(&folder, &first);
}

#[test]
fn a_single_file_can_be_shared_and_linked_to_the_same_file_only() {
    let (alex, sam) = (person("Alex"), person("Sam"));
    let tool = |seed| Tree::new().file("tool.exe", random_bytes(seed, 50_000));
    let item = alex.add(&alex.folder("Tools", &tool(520)).join("tool.exe"));
    befriend(&alex, &sam);
    share(&alex, item, vec![friend(&sam)], "1", &[]);
    offered(&sam, "tool.exe");

    let folder = sam.folder("Bin", &tool(521).file("other.exe", "mine"));
    let game = sam.add(&sam.folder("Game", &game(522)));
    sam.add(&folder.join("tool.exe"));
    let refused = sam.engine.link_shared_item(item, LinkTarget::ExistingFolder(sam.path("Game"))).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::NotPossible);
    assert!(sam.engine.item(game).is_ok());
    // A failed attempt leaves no trust behind.
    assert_eq!(sam.engine.shared_items().unwrap()[0].versions[0].channel, None);

    sam.engine.link_shared_item(item, LinkTarget::ExistingFolder(folder.join("tool.exe"))).unwrap();
    install(&sam, item, version(&sam, item, "1").build);
    assert_folder(&folder, &tool(520).file("other.exe", "mine"));
}
