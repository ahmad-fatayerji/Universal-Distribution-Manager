//! How long updates take, with the time of each phase:
//! `cargo test -p udm-engine --release --test updates_measurements -- --ignored --nocapture --test-threads 1`

mod updates_support;

use std::path::Path;
use std::time::Instant;

use udm_api::{Backend, ConflictChoice, PackageSource, PatchBase, RetentionPolicy, UpdateSource};
use udm_core::testkit::{Tree, random_bytes};
use udm_engine::testing::TestEngine;
use updates_support::*;

const MEGABYTE: usize = 1024 * 1024;

/// `small` files of 8 kB in folders of 50, and `large` ones of so many
/// `megabytes`. In every further version one small file in twenty is replaced
/// and every large file is changed in eight places.
fn write(folder: &Path, small: u64, large: u64, megabytes: usize, version: u64) {
    let written = |changed: bool| if changed { version * 10_000_000 } else { 0 };
    for number in 0..small {
        let place = folder.join(format!("d{}", number / 50));
        std::fs::create_dir_all(&place).unwrap();
        let bytes = random_bytes(number + written(number % 20 == 0), 8_000);
        std::fs::write(place.join(format!("f{number}.bin")), bytes).unwrap();
    }
    for number in 0..large {
        let mut bytes = random_bytes(500_000_000 + number, megabytes * MEGABYTE);
        if version > 0 {
            for change in 0..8 {
                let at = (change * megabytes / 8 + version as usize) * MEGABYTE % bytes.len();
                bytes[at..at + 4000].copy_from_slice(&random_bytes(version * 100 + change as u64, 4000));
            }
        }
        std::fs::write(folder.join(format!("large{number}.pak")), bytes).unwrap();
    }
}

fn measure(small: u64, large: u64, megabytes: usize) {
    println!("{small} files of 8 kB and {large} of {megabytes} MB");
    let t = TestEngine::new();
    // The blocks that real folders get.
    t.engine.save_settings(udm_api::Settings::default()).unwrap();
    let folder = |name: &str, version| {
        let folder = t.path(name);
        std::fs::create_dir_all(&folder).unwrap();
        write(&folder, small, large, megabytes, version);
        folder
    };
    let app = folder("App", 0);
    let request = udm_api::AddFolder { path: app.clone(), name: "App".into(), exclude: Vec::new() };
    let (id, job) = t.engine.add_folder(request).unwrap();
    timed(&t, "add and scan", job);
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    let mut builds = vec![current(&t, id)];
    for version in 1..=3 {
        let new = folder("new", version);
        let output = t.path(&format!("{version}.udmpatch"));
        let request = udm_api::CreatePatch {
            new: udm_api::PatchTarget::Folder(new.clone()),
            base: PatchBase::KnownVersion { item: id, build: *builds.last().unwrap() },
            output: output.clone(),
            preset: udm_api::Preset::Balanced,
            label: None,
            notes: String::new(),
        };
        timed(&t, &format!("create patch {version}"), t.engine.create_patch(request).unwrap());
        println!("    {} kB", std::fs::metadata(&output).unwrap().len() / 1000);
        let source = UpdateSource::Patch { file: output, folder: app.clone() };
        timed(&t, "  preview", t.engine.preview_update(source.clone()).unwrap());
        let shown = preview(&t, source);
        timed(
            &t,
            "  install, keeping the previous version",
            t.engine.install(self::request(&shown, true, ConflictChoice::Stop)).unwrap(),
        );
        builds.push(shown.to.build);
        std::fs::remove_dir_all(&new).unwrap();
    }
    // Two are kept, the last one is installed.
    for (what, new, old) in [("kept to installed", 3, 0), ("installed to kept", 0, 3), ("kept to kept", 2, 1)] {
        let output = t.path(&format!("{what}.udmpatch"));
        let request = udm_api::CreatePatch {
            new: udm_api::PatchTarget::KnownVersion { item: id, build: builds[new] },
            base: PatchBase::KnownVersion { item: id, build: builds[old] },
            output: output.clone(),
            preset: udm_api::Preset::Balanced,
            label: None,
            notes: String::new(),
        };
        timed(&t, &format!("create patch, {what}"), t.engine.create_patch(request).unwrap());
        println!("    {} kB", std::fs::metadata(&output).unwrap().len() / 1000);
    }
    for build in [builds[0], builds[3]] {
        let source = UpdateSource::Version { item: id, build };
        timed(&t, "preview of a kept version", t.engine.preview_update(source.clone()).unwrap());
        let shown = preview(&t, source);
        timed(
            &t,
            "  install, keeping the previous version",
            t.engine.install(self::request(&shown, true, ConflictChoice::Stop)).unwrap(),
        );
    }
    let overlay = Tree::new().file("d0/f1.bin", random_bytes(1, 9_000)).file("new.dat", random_bytes(2, 9_000));
    let package = import(&t, id, "Extra", PackageSource::Folder(t.folder("overlay", &overlay)));
    let with = t.engine.create_profile(id, "Modded", &[package]).unwrap();
    let source = UpdateSource::Profile { item: id, profile: Some(with) };
    timed(&t, "preview of a profile", t.engine.preview_update(source.clone()).unwrap());
    let shown = preview(&t, source);
    timed(&t, "  install", t.engine.install(self::request(&shown, true, ConflictChoice::Stop)).unwrap());
    let shown = |what: &str, look: &dyn Fn()| {
        let started = Instant::now();
        look();
        println!("{what:<44} {:>6.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    };
    shown("list of the profiles", &|| drop(t.engine.profiles(id).unwrap()));
    shown("  again", &|| drop(t.engine.profiles(id).unwrap()));
    shown("list of the add-ons", &|| drop(t.engine.packages(id).unwrap()));
    shown("the item", &|| drop(t.engine.item(id).unwrap()));
    t.engine.close();
}

#[test]
#[ignore = "a measurement, not a check"]
fn many_small_files() {
    measure(20_000, 0, 0);
}

#[test]
#[ignore = "a measurement, not a check"]
fn a_few_large_files() {
    measure(200, 6, 64);
}

#[test]
#[ignore = "a measurement, not a check"]
fn one_very_large_file() {
    measure(0, 1, 3 * 1024);
}
