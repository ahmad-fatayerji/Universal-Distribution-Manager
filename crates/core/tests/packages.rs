use udm_core::package::*;
use udm_core::testkit::{TEST_CHUNKING, Tree};
use udm_core::*;

fn v1() -> Tree {
    Tree::new().file("game.exe", "exe v1").file("data/textures.pak", "textures v1").file("data/intro.bik", "intro")
}

fn m(tree: &Tree) -> Manifest {
    tree.manifest(TEST_CHUNKING)
}

fn package(name: &str, base: &Tree, modified: &Tree) -> Package {
    Package::from_difference(name.into(), &m(base), &m(modified)).unwrap()
}

#[test]
fn composing_reproduces_the_modified_folder_and_nothing_else() {
    let modded = v1().file("data/textures.pak", "HD textures").file("mods/hud.dll", "hud").without("data/intro.bik");
    let package = package("HD pack", &v1(), &modded);
    assert_eq!(package.changes.len(), 3);
    let composed = compose(&m(&v1()), &[&package]).unwrap();
    assert_eq!(composed.manifest.build_id(), m(&modded).build_id());
    assert!(composed.overlaps.is_empty());
    assert_eq!(compose(&m(&v1()), &[]).unwrap().manifest.build_id(), m(&v1()).build_id());
}

#[test]
fn a_package_survives_an_update_that_does_not_touch_its_files() {
    let hud = package("HUD", &v1(), &v1().file("mods/hud.dll", "hud").without("data/intro.bik"));
    let v2 = v1().file("game.exe", "exe v2").file("data/new.pak", "new");
    let composed = compose(&m(&v2), &[&hud]).unwrap();
    assert_eq!(composed.manifest.build_id(), m(&v2.file("mods/hud.dll", "hud").without("data/intro.bik")).build_id());
}

#[test]
fn a_package_that_no_longer_fits_is_reported_not_applied() {
    let hd = package("HD", &v1(), &v1().file("data/textures.pak", "HD textures"));
    let hud = package("HUD", &v1(), &v1().file("mods/hud.dll", "hud"));
    let v2 = m(&v1().file("data/textures.pak", "textures v2"));
    let error = compose(&v2, &[&hud, &hd]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::IncompatibleBase);

    let (fit, unfit) = compatible(&v2, &[&hd, &hud]);
    assert_eq!(fit, [&hud]);
    assert_eq!(unfit[0].0.name, "HD");
    assert_eq!(unfit[0].1[0].kind, IssueKind::OriginalChanged);

    assert_eq!(hd.issues(&m(&v1().without("data/textures.pak")))[0].kind, IssueKind::OriginalMissing);
    assert_eq!(hud.issues(&m(&v1().file("mods/hud.dll", "official hud")))[0].kind, IssueKind::NowInBase);
    assert!(hud.issues(&m(&v1().file("mods/hud.dll", "hud"))).is_empty(), "the base adopted the same file");
}

#[test]
fn later_packages_win_and_overlaps_are_visible() {
    let a = package("A", &v1(), &v1().file("data/textures.pak", "A").file("a", "a"));
    let b = package("B", &v1(), &v1().file("data/textures.pak", "B"));
    let same_as_b = package("B again", &v1(), &v1().file("data/textures.pak", "B"));
    let composed = compose(&m(&v1()), &[&a, &b, &same_as_b]).unwrap();
    assert_eq!(composed.manifest.build_id(), m(&v1().file("data/textures.pak", "B").file("a", "a")).build_id());
    assert_eq!(composed.overlaps, [Overlap { path: "data/textures.pak".parse().unwrap(), loser: a.id, winner: b.id }]);
}

#[test]
fn overlays_never_remove_files() {
    let files = Tree::new().file("data/textures.pak", "HD").file("game.exe", "exe v1").file("mods/x", "x");
    let package = Package::from_overlay("Folder".into(), &m(&v1()), &m(&files)).unwrap();
    assert_eq!(package.changes.len(), 2, "the identical file is not a change");
    assert!(package.changes.iter().all(|c| c.entry().is_some()));
}

#[test]
fn protection_components_cannot_be_changed() {
    for path in ["steam_api64.dll", "Bin/Steam_API.dll", "EasyAntiCheat/x.bin", "drivers/foo.SYS", "BEClient_x64.dll"] {
        let package = package("Crack", &v1(), &v1().file(path, "patched"));
        assert_eq!(package.protected_paths().len(), 1, "{path}");
        assert_eq!(compose(&m(&v1()), &[&package]).unwrap_err().kind(), ErrorKind::ProtectedComponent);
    }
    assert!(!is_protected_component(&"mods/steam_hud.dll".parse().unwrap()));
}

#[test]
fn packages_from_outside_are_validated() {
    let mut good = package("HUD", &v1(), &v1().file("b", "b").file("c", "c"));
    good.validate().unwrap();
    good.changes.reverse();
    assert!(good.validate().is_err());
    assert!(Package::from_difference("Nothing".into(), &m(&v1()), &m(&v1())).is_err());
}

#[test]
fn spelling_follows_the_base_version() {
    // Made for `data/textures.pak`, packed by hand with other capitals.
    let files = Tree::new().file("Data/Textures.PAK", "HD").file("Data/Mods/new.pak", "new").file("GAME.exe", "exe v1");
    let overlay = Package::from_overlay("Folder".into(), &m(&v1()), &m(&files)).unwrap();
    let expected = v1().file("data/textures.pak", "HD").file("data/Mods/new.pak", "new");
    assert_eq!(overlay.changes.len(), 2, "game.exe has the same content");
    assert_eq!(compose(&m(&v1()), &[&overlay]).unwrap().manifest.build_id(), m(&expected).build_id());

    let copy = Tree::new().file("Game.exe", "exe v1").file("DATA/textures.pak", "HD").file("DATA/intro.bik", "intro");
    let copy = Package::from_difference("Copy".into(), &m(&v1()), &m(&copy)).unwrap();
    assert_eq!(copy.changes.len(), 1, "other capitals alone are not a change: {:?}", copy.changes);

    // The next version spells its folder differently.
    let v2 = Tree::new().file("game.exe", "exe v2").file("Data/textures.pak", "textures v1");
    let expected =
        Tree::new().file("game.exe", "exe v2").file("Data/textures.pak", "HD").file("Data/Mods/new.pak", "new");
    assert_eq!(compatible(&m(&v2), &[&overlay]).0.len(), 1);
    assert_eq!(compose(&m(&v2), &[&overlay]).unwrap().manifest.build_id(), m(&expected).build_id());
}

#[test]
fn packages_that_spell_a_folder_differently_share_it() {
    let a = package("A", &v1(), &v1().file("Mods/a", "a").file("Mods/both", "A"));
    let b = package("B", &v1(), &v1().file("MODS/b", "b").file("MODS/BOTH", "B"));
    let composed = compose(&m(&v1()), &[&a, &b]).unwrap();
    let expected = v1().file("Mods/a", "a").file("Mods/b", "b").file("Mods/both", "B");
    assert_eq!(composed.manifest.build_id(), m(&expected).build_id());
    assert_eq!(composed.overlaps, [Overlap { path: "Mods/both".parse().unwrap(), loser: a.id, winner: b.id }]);
}

#[test]
fn a_name_that_is_taken_is_an_issue_not_a_damaged_file() {
    let kinds = |p: &Package, base: &Tree| p.issues(&m(base)).iter().map(|i| i.kind).collect::<Vec<_>>();
    let plain = Tree::new().file("game.exe", "exe v1");
    let file = package("File", &plain, &plain.clone().file("data", "a file"));
    let below = package("Below", &plain, &plain.clone().file("game/x/y", "y"));
    assert_eq!(kinds(&file, &v1()), [IssueKind::NameTaken], "the base has a folder there");
    assert_eq!(
        kinds(&below, &plain.clone().file("Game", "a file")),
        [IssueKind::NameTaken],
        "the base has a file there"
    );
    assert_eq!(kinds(&file, &plain.clone().dir("data")), [], "an empty folder is not in the way");
    assert!(compose(&m(&plain.clone().dir("data")), &[&file]).is_ok());
    for (package, base) in [(&file, v1()), (&below, plain.clone().file("Game", "a file"))] {
        assert_eq!(compose(&m(&base), &[package]).unwrap_err().kind(), ErrorKind::IncompatibleBase);
        assert_eq!(compatible(&m(&base), &[package]).1.len(), 1);
    }

    // Whoever removes what is in the way may use the name.
    let swapped = plain.clone().file("data", "now a file");
    let swap = package("Swap", &v1(), &swapped);
    assert_eq!(compose(&m(&v1()), &[&swap]).unwrap().manifest.build_id(), m(&swapped).build_id());
    let back = package("Back", &swapped, &v1());
    assert_eq!(compose(&m(&swapped), &[&back]).unwrap().manifest.build_id(), m(&v1()).build_id());
    // Not if the base meanwhile has more in that folder.
    assert_eq!(kinds(&swap, &v1().file("data/more", "more")), [IssueKind::NameTaken]);

    // Each fits alone, but not together.
    let error = compose(&m(&plain), &[&file, &package("In", &plain, &plain.clone().file("data/x", "x"))]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::IncompatibleBase);
}

#[test]
fn a_package_can_be_cut_for_another_block_size() {
    let big = testkit::random_bytes(1, 300_000);
    let modded = v1().file("data/textures.pak", big.clone()).file("empty", "").without("data/intro.bik");
    let original = package("HD", &v1(), &modded);
    let other = ChunkingParams::with_average(16 * 1024);
    let base = v1().manifest(other);
    assert_eq!(compose(&base, &[&original]).unwrap_err().kind(), ErrorKind::Unsupported);

    let out = MemoryBlobs::new();
    let recut = original.rechunked(other, &modded.blobs(TEST_CHUNKING), &out, &OpContext::detached()).unwrap();
    assert_eq!((recut.id, recut.chunking), (original.id, other));
    let manifest = compose(&base, &[&recut]).unwrap().manifest;
    assert_eq!(manifest, modded.manifest(other), "including the chunks");
    for chunk in recut.changes.iter().filter_map(PackageChange::entry).flat_map(|e| &e.chunks) {
        assert!(out.contains(&BlobRef { hash: chunk.hash, len: chunk.len }));
    }

    let missing = original.rechunked(other, &MemoryBlobs::new(), &out, &OpContext::detached());
    assert_eq!(missing.unwrap_err().kind(), ErrorKind::MissingData);
}
