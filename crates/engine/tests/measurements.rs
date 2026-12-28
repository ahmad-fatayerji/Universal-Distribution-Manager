//! Not checks of behaviour but of time, for a person to read:
//! `cargo test -p udm-engine --release --test measurements -- --ignored --nocapture --test-threads 1`

use std::fs;
use std::time::Instant;

use udm_api::{AddFolder, Backend};
use udm_core::testkit::{Tree, random_bytes};
use udm_engine::testing::TestEngine;

fn time<T>(what: &str, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    println!("{what:<44} {:>9.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    result
}

/// The settings of a user, not the small blocks of the tests.
fn engine() -> TestEngine {
    let t = TestEngine::new();
    t.engine.save_settings(udm_api::Settings::default()).unwrap();
    t
}

#[test]
#[ignore = "a measurement"]
fn a_large_folder() {
    const FILES: u64 = 10_000;
    let mut t = engine();
    let folder = t.path("Large");
    // 1.2 GB: many small files and some large ones, as in a game.
    for number in 0..FILES {
        let dir = folder.join(format!("d{}/e{}", number % 20, number % 200));
        fs::create_dir_all(&dir).unwrap();
        let len = if number % 100 == 0 { 8 << 20 } else { 40_000 };
        fs::write(dir.join(format!("{number}.bin")), random_bytes(number, len)).unwrap();
    }
    let id = time("add and first scan", || t.add(&folder));
    let scan = |t: &TestEngine| t.done(t.engine.scan(id).unwrap());
    time("scan, nothing changed", || scan(&t));
    time("scan, nothing changed, again", || scan(&t));
    fs::write(folder.join("d0/e0/0.bin"), random_bytes(77, 8 << 20)).unwrap();
    time("scan, one large file changed", || scan(&t));
    time("check every byte", || t.done(t.engine.check_files(id).unwrap()));
    time("what is left out", || t.engine.file_scope(id).unwrap());
    time("library", || t.engine.library().unwrap());
    time("versions, 2 known", || assert_eq!(t.engine.versions(id).unwrap().len(), 2));
    time("versions, again", || t.engine.versions(id).unwrap());
    time("other exclusions", || t.done(t.engine.set_exclusions(id, vec!["d1".into()]).unwrap()));
    time("close and open", || t.reopen());
    time("library after the start", || t.engine.library().unwrap());
    time("item after the start", || t.engine.item(id).unwrap());
    time("scan after the start", || scan(&t));
}

#[test]
#[ignore = "a measurement"]
fn many_versions() {
    const VERSIONS: u64 = 1_000;
    let mut t = engine();
    let small = |number: u64| {
        let files = Tree::new().file("app.bin", random_bytes(number, 2_000));
        (0..200).fold(files, |tree, n| tree.file(&format!("data/{n}"), random_bytes(n, 500)))
    };
    let folder = t.folder("Often", &small(0));
    let id = t.add(&folder);
    time("record 1000 versions", || {
        for number in 1..VERSIONS {
            fs::write(folder.join("app.bin"), random_bytes(number, 2_000)).unwrap();
            t.done(t.engine.scan(id).unwrap());
        }
    });
    time("versions, 1000 known", || assert_eq!(t.engine.versions(id).unwrap().len(), VERSIONS as usize));
    std::thread::sleep(std::time::Duration::from_secs(5));
    time("versions, all sizes known", || t.engine.versions(id).unwrap());
    let unknown = t.engine.versions(id).unwrap().iter().filter(|v| v.download_bytes.is_none()).count();
    println!("sizes not known after 5 s: {unknown}");
    time("library", || t.engine.library().unwrap());
    t.reopen();
    time("versions after the start", || t.engine.versions(id).unwrap());
}

#[test]
#[ignore = "a measurement"]
fn many_items() {
    const ITEMS: u64 = 200;
    let mut t = engine();
    let jobs: Vec<_> = (0..ITEMS)
        .map(|number| {
            let path = t.folder(&format!("item{number}"), &Tree::new().file("a.bin", random_bytes(number, 20_000)));
            let request = AddFolder { path, name: format!("Item {number}"), exclude: Vec::new() };
            t.engine.add_folder(request).unwrap().1
        })
        .collect();
    time("scan 200 items", || jobs.into_iter().for_each(|job| _ = t.done(job)));
    time("library, 200 items", || assert_eq!(t.engine.library().unwrap().len(), ITEMS as usize));
    time("library, again", || t.engine.library().unwrap());
    time("library, again", || t.engine.library().unwrap());
    time("close and open", || t.reopen());
    time("library after the start", || t.engine.library().unwrap());
}
