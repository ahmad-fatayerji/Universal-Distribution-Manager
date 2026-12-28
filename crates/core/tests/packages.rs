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
