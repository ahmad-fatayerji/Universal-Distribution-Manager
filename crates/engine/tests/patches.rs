//! Creating, inspecting and using patch files and version information.

mod updates_support;

use std::path::PathBuf;

use udm_api::{
    Backend, CreatePatch, JobOutcome, PackageSource, PatchBase, PatchTarget, Preset, RelationChoice, UpdateSource,
    VersionEdit,
};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::version::{MetadataSource, VersionClaim, VersionFact};
use udm_core::{Confidence, DeviceId, ErrorKind, OpContext, RelPath};
use udm_delta::{Effort, OldData};
use udm_engine::testing::{TestEngine, assert_folder};
use updates_support::*;

fn big(seed: u64) -> Vec<u8> {
    let mut bytes = random_bytes(1, 600_000);
    for at in (0..bytes.len()).step_by(100_000) {
        bytes[at..at + 16].copy_from_slice(&random_bytes(seed, 16));
    }
    bytes
}

fn releases(number: u64) -> Tree {
    version(number).file("assets.bin", big(number))
}

#[test]
fn a_patch_is_made_from_an_old_folder_exported_information_or_a_known_version() {
    let t = TestEngine::new();
    let (one, two) = (releases(1), releases(2));
    let id = item(&t, &one);
    let list = t.path("app.udmlist");
    t.done(t.engine.export_file_list(id, &list).unwrap());
    let exported = udm_manifest::file_list::read(&list).unwrap();
    assert!(exported.sections.contains_key("signatures"));
    let new = t.folder("new", &two);
    let bases = [
        PatchBase::FileList(list),
        PatchBase::OldFolder(t.folder("old", &one)),
        PatchBase::KnownVersion { item: id, build: build(&one) },
    ];
    for (number, base) in bases.into_iter().enumerate() {
        let output = t.path(&format!("{number}.udmpatch"));
        create(&t, new.clone(), base, &output);
        let info = t.engine.inspect_patch(&output).unwrap();
        assert_eq!((info.from_build, info.to_build), (build(&one), build(&two)));
        assert_eq!((info.matches, info.publisher), (vec![id], None::<udm_api::PeerRef>));
        assert!(info.modified >= 2, "{}", info.modified);
        assert!(info.patch_bytes < info.full_size / 2, "{number}: {}", info.patch_bytes);
    }
    let output = t.path("2.udmpatch");
    let shown = preview(&t, UpdateSource::Patch { file: output, folder: t.path("App") });
    install(&t, &shown);
    assert_folder(&t.path("App"), &two);
}

#[test]
fn what_is_said_about_a_version_travels_with_its_patch() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    item(&t, &one);
    let output = t.path("named.udmpatch");
    let request = CreatePatch {
        new: PatchTarget::Folder(t.folder("new", &two)),
        base: PatchBase::OldFolder(t.folder("old", &one)),
        output: output.clone(),
        preset: Preset::MaximumSavings,
        label: Some("December Update".into()),
        notes: "New maps.".into(),
    };
    t.done(t.engine.create_patch(request.clone()).unwrap());
    let info = t.engine.inspect_patch(&output).unwrap();
    assert_eq!((info.label.as_deref(), info.notes.as_str()), (Some("December Update"), "New maps."));
    let shown = preview(&t, UpdateSource::Patch { file: output, folder: t.path("App") });
    assert_eq!(shown.to.title.as_deref(), Some("December Update"));
    assert_eq!(shown.notes.as_deref(), Some("New maps."));
    install(&t, &shown);
    let id = t.engine.library().unwrap()[0].id;
    assert_eq!(t.item(id).version.unwrap().title.as_deref(), Some("December Update"));

    let new = t.path("new");
    let inside = CreatePatch { output: new.join("in.udmpatch"), ..request.clone() };
    assert_eq!(t.engine.create_patch(inside).unwrap_err().kind(), ErrorKind::NotPossible);
    let taken = t.engine.create_patch(request.clone()).unwrap_err();
    assert_eq!(taken.kind(), ErrorKind::NotPossible, "a file is never replaced");
    let none = t.path("none.udmpatch");
    let same = CreatePatch { base: PatchBase::OldFolder(new), output: none.clone(), ..request };
    let job = t.engine.create_patch(same).unwrap();
    assert!(matches!(t.done(job), JobOutcome::NothingToPatch));
    assert!(!none.exists());
}

/// A patch as anybody could make one, with whatever claims.
fn forged(t: &TestEngine, name: &str, claims: Vec<VersionClaim>) -> PathBuf {
    let new = t.folder(&format!("{name}-new"), &version(2));
    let output = t.path(&format!("{name}.udmpatch"));
    let inputs = udm_patch::PatchInputs {
        base: &version(1).manifest(TEST_CHUNKING),
        target: &version(2).manifest(TEST_CHUNKING),
        target_files: &udm_platform::SafeRoot::open(&new).unwrap(),
        old: OldData::None,
        effort: Effort::Fast,
        claims,
        release: None,
        collection: None,
    };
    udm_patch::create(inputs, &output, &OpContext::detached()).unwrap();
    output
}

fn claim(fact: VersionFact, source: MetadataSource, contributor: Option<DeviceId>, at: i64) -> VersionClaim {
    let build = build(&version(2));
    VersionClaim { build, fact, source, confidence: Confidence::UserConfirmed, contributor, recorded_unix: at }
}

#[test]
fn a_patch_file_cannot_speak_for_a_friend_or_for_a_release() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let friend = DeviceId([7; 32]);
    let name = |text: &str| VersionFact::Name(text.into());
    let far_future = i64::MAX / 4;
    let claims = vec![claim(name("Trust me"), MetadataSource::Release, Some(friend), far_future)];
    let file = forged(&t, "forged", claims);
    assert_eq!(t.engine.inspect_patch(&file).unwrap().publisher, None);
    let shown = preview(&t, UpdateSource::Patch { file, folder: t.path("App") });
    assert_eq!(shown.to.title.as_deref(), Some("Trust me"), "what it says is shown");
    install(&t, &shown);
    let now = || t.engine.versions(id).unwrap().into_iter().find(|version| version.is_current).unwrap();
    let said = now().custom_name.unwrap();
    assert_ne!(said.contributor, Some(friend));
    assert!(said.contributor.is_some(), "it is not the user's word either");
    assert_eq!(said.source, MetadataSource::Person);
    let list = t.path("app.udmlist");
    t.done(t.engine.export_file_list(id, &list).unwrap());
    let recorded = udm_manifest::file_list::read(&list).unwrap().claims[0].recorded_unix;
    assert!(recorded < far_future, "it was not said in the future");
    let edit = VersionEdit { name: Some("Mine".into()), ..VersionEdit::default() };
    t.engine.edit_version(id, build(&version(2)), edit).unwrap();
    assert_eq!(now().title.as_deref(), Some("Mine"));
}

#[test]
fn a_patch_file_that_says_too_much_is_still_installed_and_recorded() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let source = |number| MetadataSource::Executable(RelPath::parse(&format!("bin/{number}.exe")).unwrap());
    for round in 0..3 {
        let claims = (0..256)
            .map(|number| {
                claim(VersionFact::Number(format!("{round}.{number}")), source(round * 1000 + number), None, 1)
            })
            .collect();
        let file = forged(&t, &format!("flood{round}"), claims);
        install(&t, &preview(&t, UpdateSource::Patch { file, folder: t.path("App") }));
        assert_folder(&t.path("App"), &version(2));
        assert_eq!(current(&t, id), build(&version(2)));
        install(&t, &preview(&t, kept_version(id, &version(1))));
    }
    assert_folder(&t.path("App"), &version(1));
}

/// A patch and a file list may go to anybody.
#[test]
fn what_others_said_goes_into_files_without_who_said_it() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let said = claim(VersionFact::Name("From a friend".into()), MetadataSource::Person, None, 5);
    let file = forged(&t, "named", vec![said]);
    install(&t, &preview(&t, UpdateSource::Patch { file, folder: t.path("App") }));
    let list = t.path("app.udmlist");
    t.done(t.engine.export_file_list(id, &list).unwrap());
    let exported = udm_manifest::file_list::read(&list).unwrap();
    let onward = t.path("onward.udmpatch");
    let base = PatchBase::KnownVersion { item: id, build: build(&version(1)) };
    create(&t, t.path("App"), base, &onward);
    let patch = udm_patch::PatchFile::open(&onward).unwrap();
    for claims in [&exported.claims, &patch.header().claims] {
        assert!(claims.iter().all(|claim| claim.contributor.is_none()));
        let named = |claim: &&VersionClaim| claim.fact == VersionFact::Name("From a friend".into());
        assert_eq!(claims.iter().find(named).unwrap().recorded_unix, 5);
    }
    let text = t.temp.path().to_string_lossy().into_owned();
    for file in [&list, &onward] {
        let bytes = std::fs::read(file).unwrap();
        assert!(!bytes.windows(text.len()).any(|part| part == text.as_bytes()), "a path of this computer");
    }
}

/// The publisher of an update and the one who has the old version need not be
/// the same: all that travels between them is a small file.
#[test]
fn version_information_of_another_computer_makes_a_small_patch_for_it() {
    let (publisher, player) = (TestEngine::new(), TestEngine::new());
    let id = item(&player, &releases(1));
    let list = publisher.path("player.udmlist");
    std::fs::create_dir_all(publisher.path("")).unwrap();
    player.done(player.engine.export_file_list(id, &list).unwrap());
    let output = publisher.path("for-player.udmpatch");
    create(&publisher, publisher.folder("new", &releases(2)), PatchBase::FileList(list.clone()), &output);
    let made = std::fs::metadata(&output).unwrap().len();
    let without_signatures = publisher.path("plain.udmlist");
    let read = udm_manifest::file_list::read(&list).unwrap();
    udm_manifest::file_list::write(&without_signatures, &read.manifest, &[], &Default::default()).unwrap();
    let larger = publisher.path("larger.udmpatch");
    create(&publisher, publisher.path("new"), PatchBase::FileList(without_signatures), &larger);
    let larger = std::fs::metadata(&larger).unwrap().len();
    assert!(made + 20_000 < larger, "{made} is not much smaller than {larger}");
    let shown = preview(&player, UpdateSource::Patch { file: output, folder: player.path("App") });
    install(&player, &shown);
    assert_folder(&player.path("App"), &releases(2));
}

#[test]
fn a_patch_never_contains_the_users_own_add_ons_and_never_lands_in_its_folders() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let overlay = t.folder("overlay", &Tree::new().file("mods/private.dat", "mine"));
    let package = import(&t, id, "Private", PackageSource::Folder(overlay));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    switch(&t, id, Some(with));
    let make = |new_folder: PathBuf, base: PatchBase, output: PathBuf| {
        let request = CreatePatch {
            new: PatchTarget::Folder(new_folder),
            base,
            output,
            preset: Preset::Fast,
            label: None,
            notes: String::new(),
        };
        t.engine.create_patch(request)
    };
    let other = t.folder("other", &version(2));
    let out = t.path("out.udmpatch");
    // The folder with add-ons on stands for the version without them, on either side.
    for (new, old, expected) in [(t.path("App"), other.clone(), version(1)), (other.clone(), t.path("App"), version(2))]
    {
        let output = t.path(&format!("{}.udmpatch", build(&expected)));
        t.done(make(new, PatchBase::OldFolder(old), output.clone()).unwrap());
        let patch = udm_patch::PatchFile::open(&output).unwrap();
        assert_eq!(patch.header().target, build(&expected));
        assert!(patch.base_plan().files.iter().all(|file| !file.path().as_str().contains("private")));
    }
    let refused = |result: udm_core::Result<_>| assert_eq!(result.unwrap_err().kind(), ErrorKind::NotPossible);
    let known = PatchBase::KnownVersion { item: id, build: build(&version(1)) };
    // However the folder is spelled.
    let inside = PathBuf::from(other.to_string_lossy().to_uppercase()).join("..").join("OTHER").join("x.udmpatch");
    refused(make(other.clone(), known.clone(), inside));
    t.done(make(other, known, out.clone()).unwrap());
    let patch = udm_patch::PatchFile::open(&out).unwrap();
    assert!(patch.base_plan().files.iter().all(|file| !file.path().as_str().contains("private")));
    let list = PathBuf::from(t.path("App").to_string_lossy().to_uppercase()).join("x.udmlist");
    assert_eq!(t.engine.export_file_list(id, &list).unwrap_err().kind(), ErrorKind::NotPossible);
}

/// What somebody says about the order is what is shown, and nothing else.
#[test]
fn the_relationship_of_a_patch_is_what_the_user_said_about_its_versions() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let source = from_patch(&t, "up", &version(1), &version(2));
    let relationship = || preview(&t, source.clone()).relationship;
    assert_eq!(relationship(), udm_api::Relationship::Unknown);
    install(&t, &preview(&t, source.clone()));
    install(&t, &preview(&t, kept_version(id, &version(1))));
    let (one, two) = (build(&version(1)), build(&version(2)));
    assert_eq!(relationship(), udm_api::Relationship::Unknown, "installing it later says nothing");
    for (choice, expected) in [
        (RelationChoice::Newer, "Newer"),
        (RelationChoice::Older, "Older"),
        (RelationChoice::Divergent, "Divergent"),
        (RelationChoice::Clear, "Unknown"),
    ] {
        t.engine.relate_versions(id, two, choice, one).unwrap();
        let shown = format!("{:?}", relationship());
        assert!(shown.starts_with(expected), "{choice:?} is shown as {shown}");
    }
}

/// Makes a patch, and if the two differ, applies it to a folder that holds the
/// old version.
#[track_caller]
fn patch_between(t: &TestEngine, name: &str, new: (PatchTarget, &Tree), old: (PatchBase, &Tree)) {
    let output = t.path(&format!("{name}.udmpatch"));
    let (new, expected) = new;
    let (base, held) = old;
    let request =
        CreatePatch { new, base, output: output.clone(), preset: Preset::Balanced, label: None, notes: String::new() };
    let outcome = t.done(t.engine.create_patch(request).unwrap());
    if build(expected) == build(held) {
        assert!(matches!(outcome, JobOutcome::NothingToPatch), "{name}: {outcome:?}");
        assert!(!output.exists(), "{name}");
        return;
    }
    assert!(matches!(outcome, JobOutcome::PatchCreated(_)), "{name}: {outcome:?}");
    let header = udm_patch::PatchFile::open(&output).unwrap();
    assert_eq!((header.header().base, header.header().target), (build(held), build(expected)), "{name}");
    let folder = t.folder(&format!("{name}-applied"), held);
    let shown = preview(t, UpdateSource::Patch { file: output, folder: folder.clone() });
    install(t, &shown);
    assert_folder(&folder, expected);
}

fn file_list_of(t: &TestEngine, name: &str, tree: &Tree) -> PathBuf {
    let path = t.path(&format!("{name}.udmlist"));
    let list = tree.manifest(TEST_CHUNKING);
    udm_manifest::file_list::write(&path, &list, &[], &Default::default()).unwrap();
    path
}

#[test]
fn a_patch_is_made_between_any_two_versions_in_both_directions() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    let id = item(&t, &one);
    // Installed: two. Kept: one.
    let update = from_patch(&t, "setup", &one, &two);
    install(&t, &preview(&t, update));
    let app = t.path("App");
    let outside = t.folder("outside", &one);
    let targets = [
        ("folder", PatchTarget::Folder(outside.clone()), &one),
        ("library folder", PatchTarget::Folder(app.clone()), &two),
        ("installed", PatchTarget::KnownVersion { item: id, build: build(&two) }, &two),
        ("kept", PatchTarget::KnownVersion { item: id, build: build(&one) }, &one),
    ];
    let bases = [
        ("folder", PatchBase::OldFolder(outside), &one),
        ("library folder", PatchBase::OldFolder(app.clone()), &two),
        ("installed", PatchBase::KnownVersion { item: id, build: build(&two) }, &two),
        ("kept", PatchBase::KnownVersion { item: id, build: build(&one) }, &one),
        ("list of one", PatchBase::FileList(file_list_of(&t, "one", &one)), &one),
        ("list of two", PatchBase::FileList(file_list_of(&t, "two", &two)), &two),
    ];
    for (new_name, new, expected) in &targets {
        for (old_name, old, held) in &bases {
            let name = format!("{new_name} from {old_name}");
            patch_between(&t, &name, (new.clone(), expected), (old.clone(), held));
        }
    }
    assert_folder(&app, &two);
    assert_eq!(t.engine.library().unwrap().len(), 1, "nothing was added to the library");
}

#[test]
fn a_patch_of_a_changed_folder_holds_exactly_the_chosen_version_or_is_not_made() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    let id = item(&t, &one);
    let update = from_patch(&t, "setup", &one, &two);
    install(&t, &preview(&t, update));
    std::fs::write(t.path("App").join("app.exe"), "changed by hand").unwrap();
    let kept = PatchTarget::KnownVersion { item: id, build: build(&one) };
    let installed = PatchTarget::KnownVersion { item: id, build: build(&two) };
    // What the folder no longer has was saved when the other version was kept.
    let list = PatchBase::FileList(file_list_of(&t, "two", &two));
    patch_between(&t, "kept", (kept, &one), (list.clone(), &two));
    // Nobody has the content that was just overwritten.
    let output = t.path("installed.udmpatch");
    let request = CreatePatch {
        new: installed,
        base: PatchBase::FileList(file_list_of(&t, "one", &one)),
        output: output.clone(),
        preset: Preset::Fast,
        label: None,
        notes: String::new(),
    };
    let job = t.engine.create_patch(request).unwrap();
    // Waiting for other programs or devices would not help.
    assert_eq!(failure(t.finish(job)), ErrorKind::NotPossible);
    assert!(!t.engine.jobs().unwrap().iter().any(|info| info.id == job && info.can_retry));
    assert!(!output.exists());
}

#[test]
fn versions_of_a_single_file_make_patches_too() {
    let t = TestEngine::new();
    let of = |seed| Tree::new().file("disk.img", big(seed));
    let (one, two) = (of(1), of(2));
    let folder = t.folder("single", &one);
    let id = t.add(&folder.join("disk.img"));
    t.engine.set_retention(id, udm_api::RetentionPolicy::KeepAll).unwrap();
    let update = patch(&t, "setup", &one, &two);
    install(&t, &preview(&t, UpdateSource::Patch { file: update, folder: folder.join("disk.img") }));
    let version = |tree: &Tree| (id, build(tree));
    for (name, new, old) in [("forward", &two, &one), ("back", &one, &two)] {
        let (item, wanted) = version(new);
        let target = PatchTarget::KnownVersion { item, build: wanted };
        let (item, held) = version(old);
        let base = PatchBase::KnownVersion { item, build: held };
        patch_between(&t, name, (target, new), (base, old));
    }
}

#[track_caller]
fn make(t: &TestEngine, new: PatchTarget, base: PatchBase, output: &std::path::Path) -> JobOutcome {
    let request =
        CreatePatch { new, base, output: output.to_owned(), preset: Preset::Fast, label: None, notes: String::new() };
    t.done(t.engine.create_patch(request).unwrap())
}

/// Nobody else knows a version with somebody's own files in it, and the files
/// are nobody's business.
#[test]
fn the_users_own_files_beside_a_version_never_get_into_its_patch() {
    let t = TestEngine::new();
    let (one, two) = (version(1), version(2));
    item(&t, &one);
    // Named like anything else, so that no rule leaves it out.
    let app = t.path("App");
    std::fs::write(app.join("my diary.dat"), "dear diary").unwrap();
    let update = from_patch(&t, "setup", &one, &two);
    install(&t, &preview(&t, update));
    let old = t.folder("old", &one);
    let output = t.path("out.udmpatch");
    make(&t, PatchTarget::Folder(app.clone()), PatchBase::OldFolder(old.clone()), &output);
    let patch = udm_patch::PatchFile::open(&output).unwrap();
    assert_eq!(patch.header().target, build(&two));
    let back = t.path("back.udmpatch");
    make(&t, PatchTarget::Folder(old), PatchBase::OldFolder(app.clone()), &back);
    assert_eq!(udm_patch::PatchFile::open(&back).unwrap().header().base, build(&two));
    assert_eq!(std::fs::read(app.join("my diary.dat")).unwrap(), b"dear diary");
}

/// What a folder holds is decided when its turn has come, not when the patch
/// was asked for.
#[test]
fn add_ons_that_are_just_being_switched_on_do_not_get_into_a_patch() {
    let t = TestEngine::new();
    let id = item(&t, &version(1));
    let overlay = t.folder("overlay", &Tree::new().file("mods/private.dat", random_bytes(9, 3_000_000)));
    let package = import(&t, id, "Private", PackageSource::Folder(overlay));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    let shown = preview(&t, UpdateSource::Profile { item: id, profile: Some(with) });
    let old = t.folder("old", &version(2));
    let output = t.path("out.udmpatch");
    let switching = t.engine.install(request(&shown, true, udm_api::ConflictChoice::Stop)).unwrap();
    make(&t, PatchTarget::Folder(t.path("App")), PatchBase::OldFolder(old), &output);
    t.done(switching);
    assert!(t.path("App").join("mods/private.dat").is_file());
    let patch = udm_patch::PatchFile::open(&output).unwrap();
    assert_eq!(patch.header().target, build(&version(1)));
}

#[test]
fn a_folder_with_an_interrupted_update_gives_no_patch() {
    let t = TestEngine::new();
    let setup = patch(&t, "setup", &version(1), &version(2));
    // Not in the library, so nothing but its journal tells.
    let folder = t.folder("elsewhere", &version(1));
    let shown = preview(&t, UpdateSource::Patch { file: setup, folder: folder.clone() });
    t.crash_in(udm_core::Phase::Installing);
    t.finish(t.engine.install(request(&shown, true, udm_api::ConflictChoice::Stop)).unwrap());
    let output = t.path("out.udmpatch");
    let request = CreatePatch {
        new: PatchTarget::Folder(folder),
        base: PatchBase::OldFolder(t.folder("old", &version(3))),
        output: output.clone(),
        preset: Preset::Fast,
        label: None,
        notes: String::new(),
    };
    let failed = t.finish(t.engine.create_patch(request).unwrap());
    assert_eq!(failure(failed), ErrorKind::RecoveryRequired);
    assert!(!output.exists());
}
