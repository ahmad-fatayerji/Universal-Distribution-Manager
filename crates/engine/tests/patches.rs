//! Creating, inspecting and using patch files and version information.

mod updates_support;

use std::path::PathBuf;

use udm_api::{Backend, CreatePatch, PackageSource, PatchBase, Preset, RelationChoice, UpdateSource, VersionEdit};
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
        assert_eq!((info.matches, info.publisher), (vec![id], None));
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
        new_folder: t.folder("new", &two),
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

    let inside = CreatePatch { output: request.new_folder.join("in.udmpatch"), ..request.clone() };
    assert_eq!(t.engine.create_patch(inside).unwrap_err().kind(), ErrorKind::NotPossible);
    let same = CreatePatch { base: PatchBase::OldFolder(request.new_folder.clone()), ..request };
    let job = t.engine.create_patch(same).unwrap();
    assert_eq!(failure(t.finish(job)), ErrorKind::NotPossible);
}

/// A patch as anybody could make one, with whatever claims.
fn forged(t: &TestEngine, name: &str, claims: Vec<VersionClaim>) -> PathBuf {
    let new = t.folder(&format!("{name}-new"), &version(2));
    let output = t.path(&format!("{name}.udmpatch"));
    let inputs = udm_patch::PatchInputs {
        base: &version(1).manifest(TEST_CHUNKING),
        target: &version(2).manifest(TEST_CHUNKING),
        target_root: &new,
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
        let request = CreatePatch { new_folder, base, output, preset: Preset::Fast, label: None, notes: String::new() };
        t.engine.create_patch(request)
    };
    let other = t.folder("other", &version(2));
    let out = t.path("out.udmpatch");
    let refused = |result: udm_core::Result<_>| assert_eq!(result.unwrap_err().kind(), ErrorKind::NotPossible);
    refused(make(t.path("App"), PatchBase::OldFolder(other.clone()), out.clone()));
    refused(make(other.clone(), PatchBase::OldFolder(t.path("App")), out.clone()));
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
