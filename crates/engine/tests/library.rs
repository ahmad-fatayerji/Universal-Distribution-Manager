//! The library as the app and the command line use it: through `Backend` only.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use udm_api::{AddFolder, Backend, Event, ItemStatus, JobOutcome, JobState};
use udm_core::ErrorKind;
use udm_core::testkit::{Tree, random_bytes};
use udm_engine::testing::{TestEngine, assert_folder, wait_for};

#[test]
fn an_item_is_followed_through_its_life() {
    let mut t = TestEngine::watching();
    let first = Tree::new().file("app.exe", random_bytes(1, 50_000)).file("data/a.pak", random_bytes(2, 80_000));
    let folder = t.folder("App", &first);
    let mut events = t.engine.subscribe();
    let backend: Arc<dyn Backend> = t.engine.clone();

    let suggestion = backend.inspect_path(&folder).unwrap();
    let request = AddFolder { path: folder.clone(), name: suggestion.name, exclude: suggestion.suggested_exclusions };
    let (id, job) = backend.add_folder(request).unwrap();
    assert!(matches!(t.done(job), JobOutcome::Scanned { changed: true, .. }));
    assert_eq!(backend.item(id).unwrap().item.status, ItemStatus::Ready);

    // Somebody else, such as a launcher, updates it.
    let second = first.clone().file("app.exe", random_bytes(3, 51_000));
    second.write_to(&folder);
    t.wait_status(id, &ItemStatus::ChangedLocally);
    let JobOutcome::Scanned { changed, build } = t.done(backend.scan(id).unwrap()) else { panic!() };
    assert!(changed);
    let versions = backend.versions(id).unwrap();
    assert_eq!(versions.iter().map(|v| v.is_current).filter(|current| *current).count(), 1);
    assert_eq!(versions.iter().find(|v| v.is_current).unwrap().build, build);
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(|event| matches!(event, Event::LibraryChanged)));

    drop(backend);
    t.reopen();
    assert_eq!(t.item(id).version.unwrap().build, build);
    t.engine.remove_item(id).unwrap();
    assert_folder(&folder, &second);
}

/// People click while things happen. Whatever comes of it, nothing hangs and
/// the library says in the end what is on disk.
#[test]
fn everything_at_once_ends_well() {
    const ITEMS: u64 = 4;
    let t = TestEngine::watching();
    let tree = |item: u64, state: u64| {
        Tree::new()
            .file("state.bin", random_bytes(item * 1000 + state, 30_000))
            .file("same.bin", random_bytes(item, 60_000))
    };
    let folders: Vec<_> = (0..ITEMS).map(|item| t.folder(&format!("item{item}"), &tree(item, 0))).collect();
    let ids: Vec<_> = folders.iter().map(|folder| t.add(folder)).collect();
    let over = AtomicBool::new(false);
    let answers = AtomicU64::new(0);
    let until = Instant::now() + Duration::from_secs(3);
    std::thread::scope(|scope| {
        let mut busy = Vec::new();
        for (item, folder) in (0..ITEMS).zip(&folders) {
            let (t, id) = (&t, ids[item as usize]);
            busy.push(scope.spawn(move || {
                let mut state = 0;
                while Instant::now() < until {
                    state += 1;
                    // Fails while a scan has the file open, as it would for anybody.
                    let _ = fs::write(folder.join("state.bin"), random_bytes(item * 1000 + state, 30_000));
                    let job = match state % 4 {
                        0 => t.engine.check_files(id),
                        1 => t.engine.set_exclusions(id, vec![format!("*.tmp{state}")]),
                        _ => t.engine.scan(id),
                    };
                    let job = job.unwrap();
                    if state % 3 == 0 {
                        t.engine.cancel_job(job).unwrap();
                    }
                    let _ = t.engine.rename_item(id, &format!("name {state}"));
                    if state % 5 == 0 {
                        t.finish(job);
                    }
                }
            }));
        }
        for _ in 0..2 {
            scope.spawn(|| {
                while !over.load(Ordering::Relaxed) {
                    assert_eq!(t.engine.library().unwrap().len(), ITEMS as usize);
                    for id in &ids {
                        assert!(t.engine.item(*id).unwrap().versions.iter().filter(|v| v.is_current).count() == 1);
                        t.engine.file_scope(*id).unwrap();
                    }
                    t.engine.jobs().unwrap();
                    answers.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
        let results: Vec<_> = busy.into_iter().map(std::thread::ScopedJoinHandle::join).collect();
        over.store(true, Ordering::Relaxed);
        results.into_iter().for_each(|result| result.unwrap());
    });
    assert!(answers.load(Ordering::Relaxed) > 0);
    wait_for("the jobs to end", || t.engine.jobs().unwrap().iter().all(|job| !job.state.is_active()).then_some(()));
    for job in t.engine.jobs().unwrap() {
        let fine = match &job.state {
            JobState::Completed(_) | JobState::Cancelled => true,
            // The file was being written all the time.
            JobState::Failed(failure) => {
                failure.kind == ErrorKind::SourceChanged || failure.kind == ErrorKind::FileInUse
            }
            _ => false,
        };
        assert!(fine, "{job:?}");
    }
    for (item, (id, folder)) in (0..ITEMS).zip(ids.iter().zip(&folders)) {
        tree(item, 9999).write_to(folder);
        t.done(t.engine.scan(*id).unwrap());
        t.wait_status(*id, &ItemStatus::Ready);
        let copy = t.folder(&format!("copy{item}"), &tree(item, 9999));
        let copy = t.add(&copy);
        assert_eq!(t.item(*id).version.unwrap().build, t.item(copy).version.unwrap().build);
    }
}
