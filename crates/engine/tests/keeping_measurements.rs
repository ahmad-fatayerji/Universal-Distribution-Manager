//! How long keeping versions and the storage screens take on a large item. With
//! the small blocks of the tests, 1 GB has as many blocks as 16 GB otherwise.
//! Run with
//! `cargo test --release -p udm-engine --test keeping_measurements -- --ignored --nocapture`.

use std::fs;
use std::time::Instant;

use udm_api::{
    Backend, ConflictChoice, CopyState, CreatePatch, InstallRequest, JobOutcome, PatchBase, PatchTarget, Preset,
    RetentionPolicy, UpdateSource,
};
use udm_core::testkit::random_bytes;
use udm_engine::testing::{TestEngine, wait_for};

const FILES: u64 = 5_000;
const FILE_BYTES: usize = 200_000;
/// Files that each version changes, other ones each time.
const CHANGED: u64 = 250;
const VERSIONS: u64 = 8;

fn time<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = work();
    println!("{what}: {:.1} ms", start.elapsed().as_secs_f64() * 1000.0);
    result
}

#[test]
#[ignore = "a measurement, not a check"]
fn storage_and_clean_up_with_kept_versions() {
    let t = TestEngine::new();
    let (item, new) = (t.path("Item"), t.path("New"));
    for folder in [&item, &new] {
        fs::create_dir_all(folder).unwrap();
    }
    for number in 0..FILES {
        let bytes = random_bytes(number, FILE_BYTES);
        fs::write(item.join(format!("{number}.bin")), &bytes).unwrap();
        fs::write(new.join(format!("{number}.bin")), &bytes).unwrap();
    }
    let id = time("add", || t.add(&item));
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    for version in 1..=VERSIONS {
        for number in 0..CHANGED {
            let number = (version * CHANGED + number) % FILES;
            fs::write(new.join(format!("{number}.bin")), random_bytes(version * FILES + number, FILE_BYTES)).unwrap();
        }
        let output = t.path(&format!("{version}.udmpatch"));
        let base = PatchBase::KnownVersion { item: id, build: t.item(id).version.unwrap().build };
        let (new_folder, preset) = (new.clone(), Preset::Fast);
        let request = CreatePatch {
            new: PatchTarget::Folder(new_folder),
            base,
            output: output.clone(),
            preset,
            label: None,
            notes: String::new(),
        };
        t.done(t.engine.create_patch(request).unwrap());
        let source = UpdateSource::Patch { file: output.clone(), folder: item.clone() };
        let preview = time(&format!("version {version}: preview"), || {
            let JobOutcome::Preview(preview) = t.done(t.engine.preview_update(source).unwrap()) else {
                panic!("no preview");
            };
            preview
        });
        let request = InstallRequest { preview: preview.id, keep_previous: true, conflicts: ConflictChoice::Stop };
        time(&format!("version {version}: install"), || t.done(t.engine.install(request).unwrap()));
        fs::remove_file(output).unwrap();
    }
    let overview = time("storage overview", || t.engine.storage_overview().unwrap());
    println!("kept versions: {}, kept bytes: {}", overview.items[0].kept_versions, overview.items[0].history_bytes);
    time("storage overview again", || t.engine.storage_overview().unwrap());
    t.engine.set_retention(id, RetentionPolicy::KeepLast(3)).unwrap();
    let preview = time("clean-up preview", || t.engine.preview_cleanup(None).unwrap());
    println!("would remove {} versions, {} bytes", preview.removed_versions.len(), preview.freed_bytes);
    let cleaned = time("clean-up", || t.done(t.engine.clean_up(None).unwrap()));
    println!("{cleaned:?}");
    time("clean-up preview with nothing to do", || t.engine.preview_cleanup(None).unwrap());
    let folder = t.path("Kept elsewhere");
    time("moving the kept versions", || {
        let settings = udm_api::Settings { history_folder: Some(folder), ..t.engine.settings().unwrap() };
        t.engine.save_settings(settings).unwrap();
        let moving = t.engine.jobs().unwrap().into_iter().find(|job| job.subject.starts_with("Moving")).unwrap();
        t.done(moving.id);
    });
}

/// Makes a safety copy of files of one size, changes a few, copies again and
/// opens the app again.
fn safety_copy(files: u64, bytes: usize) {
    println!("safety copy of {files} files of {bytes} bytes");
    let mut t = TestEngine::new();
    let folder = t.path("Item");
    fs::create_dir_all(&folder).unwrap();
    for number in 0..files {
        let there = folder.join((number / 1000).to_string());
        if number % 1000 == 0 {
            fs::create_dir(&there).unwrap();
        }
        fs::write(there.join(format!("{number}.bin")), random_bytes(number, bytes)).unwrap();
    }
    let id = time("add", || t.add(&folder));
    let complete = |t: &TestEngine| {
        let wanted = t.item(id).version.unwrap().build;
        wait_for("the copy", || match t.engine.item(id).unwrap().copy {
            CopyState::Complete(version) if version.build == wanted => Some(()),
            _ => None,
        });
    };
    time("what it needs", || t.engine.keep_copy_needs(id).unwrap());
    time("copy", || {
        t.engine.set_keep_copy(id, true).unwrap();
        complete(&t);
    });
    for number in 0..files.div_ceil(100) {
        let path = folder.join((number / 1000).to_string()).join(format!("{number}.bin"));
        fs::write(path, random_bytes(files + number, bytes)).unwrap();
    }
    time("scan after a change", || t.done(t.engine.scan(id).unwrap()));
    time("copy of the change", || complete(&t));
    time("the versions, for the first time", || t.engine.versions(id).unwrap());
    time("open again and look whether all is there", || {
        t.reopen();
        wait_for("the look", || (t.engine.keep_copy_needs(id).unwrap().bytes == 0).then_some(()));
        complete(&t);
    });
}

#[test]
#[ignore = "a measurement, not a check"]
fn a_safety_copy_of_many_small_files() {
    safety_copy(100_000, 1_500);
}

#[test]
#[ignore = "a measurement, not a check"]
fn a_safety_copy_of_large_files() {
    safety_copy(8, 256 << 20);
}
