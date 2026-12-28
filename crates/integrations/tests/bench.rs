//! Timings on synthetic folders. Run with:
//!
//! ```text
//! cargo test --release -p udm-integrations --test bench -- --ignored --nocapture
//! ```
//!
//! `UDM_BENCH_FILES` sets the number of files (default 150,000).

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use udm_core::scope::TrackedScope;
use udm_core::{BuildId, OpContext};
use udm_integrations::{DetectRequest, detect, steam};

const FILES_PER_DIR: usize = 50;

/// Fastest and median of several runs, after one to warm the system's cache.
fn time(label: &str, mut run: impl FnMut()) {
    run();
    let mut times: Vec<Duration> = (0..7)
        .map(|_| {
            let started = Instant::now();
            run();
            started.elapsed()
        })
        .collect();
    times.sort();
    println!("{label:<44} min {:>9.3?}   median {:>9.3?}", times[0], times[times.len() / 2]);
}

/// Folders three levels down, so that some lie below the depth of programs.
fn write_tree(root: &Path, files: usize) {
    std::thread::scope(|scope| {
        for worker in 0..16 {
            scope.spawn(move || {
                for dir in (worker..files.div_ceil(FILES_PER_DIR)).step_by(16) {
                    let native = root.join(format!("data/{}/{}/pack{dir}/raw", dir % 10, dir % 100));
                    fs::create_dir_all(&native).unwrap();
                    for file in 0..FILES_PER_DIR {
                        fs::write(native.join(format!("asset_{file:05}.bin")), b"x").unwrap();
                    }
                }
            });
        }
    });
}

/// The least any implementation on one thread has to do.
fn bare_walk(root: &Path) -> usize {
    let mut pending = vec![root.to_path_buf()];
    let mut seen = 0;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            seen += 1;
            if entry.metadata().unwrap().is_dir() {
                pending.push(entry.path());
            }
        }
    }
    seen
}

#[test]
#[ignore = "benchmark: creates 150,000 files"]
fn detection_of_a_large_folder() {
    let files = std::env::var("UDM_BENCH_FILES").ok().and_then(|v| v.parse().ok()).unwrap_or(150_000);
    let dir = tempfile::tempdir().unwrap();
    write_tree(dir.path(), files);
    let ctx = OpContext::detached();
    let scope = TrackedScope { only: None, exclude: TrackedScope::suggested_exclusions() }.compile().unwrap();
    let request = |scope| DetectRequest {
        path: dir.path(),
        build: BuildId([1; 32]),
        scope,
        steam: None,
        now_unix: 1_900_000_000,
    };

    println!("{files} files, {} entries", bare_walk(dir.path()));
    time("bare walk, one thread", || assert!(bare_walk(dir.path()) >= files));
    time("detect, date from file times", || drop(detect(&request(None), &ctx).unwrap()));
    time("detect, with the suggested exclusions", || drop(detect(&request(Some(&scope)), &ctx).unwrap()));
    // A date from a better source makes the deep walk unnecessary.
    fs::write(dir.path().join("build.json"), r#"{"version": "1.2.3", "buildDate": "2026-03-04"}"#).unwrap();
    time("detect, date from a version file", || drop(detect(&request(None), &ctx).unwrap()));
}

#[test]
#[ignore = "benchmark: creates a library of 1,000 applications"]
fn steam_library_of_a_thousand_applications() {
    let steam_dir = tempfile::tempdir().unwrap();
    let steamapps = steam_dir.path().join("steamapps");
    for id in 1..=1000 {
        fs::create_dir_all(steamapps.join(format!("common/Game {id}"))).unwrap();
        // About as long as a real manifest.
        let filler: String = (0..40).map(|n| format!("\"{n}\" {{ \"manifest\" \"{n}00000001\" }}\n")).collect();
        let text = format!(
            "\"AppState\" {{ \"appid\" \"{id}\" \"name\" \"Game {id}\" \"installdir\" \"Game {id}\" \
             \"StateFlags\" \"4\" \"buildid\" \"{id}\" \"InstalledDepots\" {{ {filler} }} }}"
        );
        fs::write(steamapps.join(format!("appmanifest_{id}.acf")), text).unwrap();
    }
    time("discover 1,000 applications", || assert_eq!(steam::discover_in(steam_dir.path()).len(), 1000));
    let last = steamapps.join("common/Game 999");
    time("app_for_folder, last of 1,000", || assert_eq!(steam::app_for_folder(&last).unwrap().app_id, 999));
}
