//! How long everything takes that a user does with a large folder: 5,000 files
//! of mixed sizes, 4.4 GB, and an update that replaces about five percent.
//! Needs 15 GB in the folder for temporary files, which `TMP` names, for some
//! minutes.
//! `cargo test -p udm-engine --release --test whole_operations -- --ignored --nocapture`

#[path = "sharing/support.rs"]
#[allow(dead_code)]
mod people;
mod updates_support;

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use udm_api::{
    AddFolder, Backend, Channel, ConflictChoice, CreatePatch, JobOutcome, LinkTarget, PatchBase, Preset,
    RetentionPolicy, ShareRequest, UpdateSource, VersionEdit,
};
use udm_core::testkit::random_bytes;
use udm_core::{BuildId, CollectionId};
use udm_engine::testing::TestEngine;
use updates_support::*;

const KIB: u64 = 1 << 10;
const MIB: u64 = 1 << 20;
const FILES: u64 = 5_000;

/// 4,000 small files, 900 medium ones and 100 large ones with most of the data.
fn size(file: u64) -> u64 {
    let spread = file * 7919 % 1000;
    match file {
        0..4_000 => 4 * KIB + spread * 60 * KIB / 1000,
        4_000..4_900 => 128 * KIB + spread * 2_900 * KIB / 1000,
        _ => 8 * MIB + spread * 42 * MIB / 1000,
    }
}

/// Every second file cannot be compressed; the others can, to about a third.
fn content(file: u64, seed: u64, len: u64) -> Vec<u8> {
    if file.is_multiple_of(2) {
        return random_bytes(seed, len as usize);
    }
    let words = random_bytes(1, 1024);
    let picks = random_bytes(seed, len.div_ceil(4) as usize);
    let mut bytes: Vec<u8> =
        picks.iter().flat_map(|&pick| words[usize::from(pick) * 4..][..4].iter().copied()).collect();
    bytes.truncate(len as usize);
    bytes
}

/// The updated folder has every twentieth of the smaller files replaced, a few
/// removed and added, and one part in twenty of each large file rewritten.
/// Some of the large ones also grow in the middle.
fn write(folder: &Path, updated: bool) -> u64 {
    let write_file = |file: u64| {
        if updated && file % 200 == 7 {
            return 0;
        }
        let is_large = (4_900..FILES).contains(&file);
        let replaced = updated && !is_large && file % 20 == 3;
        let seed = if replaced { 1_000_000 + file } else { 10 + file };
        let mut bytes = content(file, seed, size(file % FILES));
        if updated && is_large {
            for (number, part) in bytes.chunks_mut(20 * MIB as usize).enumerate() {
                let new = content(file, 2_000_000 + file * 100 + number as u64, part.len() as u64 / 20);
                let at = part.len() / 3;
                part[at..at + new.len()].copy_from_slice(&new);
            }
            if file.is_multiple_of(10) {
                let middle = bytes.len() / 2;
                bytes.splice(middle..middle, random_bytes(3_000_000 + file, 1000));
            }
        }
        let place = folder.join(format!("data{}/part{}", file % 10, file % 100));
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(place.join(format!("{file}.bin")), &bytes).unwrap();
        bytes.len() as u64
    };
    let count = if updated { FILES + 25 } else { FILES };
    let next = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|scope| {
        let work = || {
            let files = std::iter::from_fn(|| Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            files.take_while(|&file| file < count).map(write_file).sum::<u64>()
        };
        let workers: Vec<_> = (0..8).map(|_| scope.spawn(work)).collect();
        workers.into_iter().map(|worker| worker.join().unwrap()).sum()
    })
}

/// What the drive can do at this moment, to compare with. A drive that has just
/// been given many gigabytes is several times slower than one that rested.
fn drive_alone(folder: &Path) {
    let file = folder.join("speed.tmp");
    let block = random_bytes(4, 4 * MIB as usize);
    let started = Instant::now();
    let mut out = std::fs::File::create(&file).unwrap();
    for _ in 0..512 {
        out.write_all(&block).unwrap();
    }
    out.sync_all().unwrap();
    let speed = 2_147.0 / started.elapsed().as_secs_f64();
    println!("the drive alone, one file of 2 GiB: {speed:.0} MB/s");
    drop(out);
    std::fs::remove_file(file).unwrap();
}

fn share(t: &TestEngine, item: CollectionId, with: &TestEngine, number: &str, follows: &[BuildId]) {
    let request = ShareRequest {
        item,
        audience: vec![people::friend(with)],
        version: VersionEdit { number: Some(number.into()), ..VersionEdit::default() },
        follows: follows.to_vec(),
        channel: Channel::Stable,
        allow_uploads: true,
    };
    timed(t, "share it", t.engine.share(request).unwrap());
}

/// Previews and installs, both with their times.
fn switch_to(t: &TestEngine, what: &str, source: UpdateSource) {
    let job = t.engine.preview_update(source).unwrap();
    let JobOutcome::Preview(shown) = timed(t, &format!("{what}: preview"), job) else { panic!("no preview") };
    println!("    {} MB to download, {} MB in all", shown.download_bytes / 1_000_000, shown.full_size / 1_000_000);
    timed(
        t,
        &format!("{what}: install"),
        t.engine.install(request(&shown, shown.keep_previous_default, ConflictChoice::Stop)).unwrap(),
    );
}

#[test]
#[ignore = "a measurement that needs 15 GB"]
fn a_large_folder_through_its_life() {
    // With the patience of the real app: a drive that has been given gigabytes
    // can stand still for seconds.
    let (alex, sam) = (TestEngine::with(|_| {}), TestEngine::with(|_| {}));
    for (t, name) in [(&alex, "Alex"), (&sam, "Sam")] {
        t.engine.set_display_name(name).unwrap();
        let settings =
            udm_api::Settings { block_kib: udm_api::Settings::default().block_kib, ..t.engine.settings().unwrap() };
        t.engine.save_settings(settings).unwrap();
    }
    let (app, new) = (alex.path("App"), alex.path("new"));
    let bytes = write(&app, false);
    println!("{} MB before the update, {} MB after it", bytes / 1_000_000, write(&new, true) / 1_000_000);

    let (id, job) =
        alex.engine.add_folder(AddFolder { path: app.clone(), name: "App".into(), exclude: Vec::new() }).unwrap();
    timed(&alex, "add and first scan", job);
    alex.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    let first = current(&alex, id);
    timed(&alex, "scan, nothing changed", alex.engine.scan(id).unwrap());
    timed(&alex, "check every byte", alex.engine.check_files(id).unwrap());

    drive_alone(alex.temp.path());
    let output = alex.path("update.udmpatch");
    let patch = CreatePatch {
        new: udm_api::PatchTarget::Folder(new.clone()),
        base: PatchBase::KnownVersion { item: id, build: first },
        output: output.clone(),
        preset: Preset::Balanced,
        label: None,
        notes: String::new(),
    };
    timed(&alex, "create the patch", alex.engine.create_patch(patch).unwrap());
    println!("    {} MB", std::fs::metadata(&output).unwrap().len() / 1_000_000);
    std::fs::remove_dir_all(&new).unwrap();
    let started = Instant::now();
    alex.engine.inspect_patch(&output).unwrap();
    println!("{:<44} {:>6} ms", "look at the patch", started.elapsed().as_millis());
    switch_to(&alex, "patch", UpdateSource::Patch { file: output, folder: app.clone() });
    let second = current(&alex, id);
    timed(&alex, "scan after it", alex.engine.scan(id).unwrap());
    timed(&alex, "check after it", alex.engine.check_files(id).unwrap());
    // Several times, because drives are not equally fast every time.
    for build in [first, second, first, second, first] {
        let what = if build == first { "back, offline" } else { "forward, offline" };
        switch_to(&alex, what, UpdateSource::Version { item: id, build });
        assert_eq!(current(&alex, id), build);
    }

    people::befriend(&alex, &sam);
    share(&alex, id, &sam, "1", &[]);
    people::offered(&sam, "App");
    sam.engine.link_shared_item(id, LinkTarget::NewFolder(sam.path("App"))).unwrap();
    switch_to(&sam, "everything from a friend", UpdateSource::Version { item: id, build: first });
    switch_to(&alex, "forward, offline", UpdateSource::Version { item: id, build: second });
    share(&alex, id, &sam, "2", &[first]);
    let newer = people::version(&sam, id, "2");
    switch_to(&sam, "update from a friend", UpdateSource::Version { item: id, build: newer.build });
    assert_eq!(current(&sam, id), second);
    timed(&sam, "check after it", sam.engine.check_files(id).unwrap());
    drive_alone(alex.temp.path());
}
