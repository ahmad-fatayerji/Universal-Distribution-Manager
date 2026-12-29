use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use udm_api::{Backend, Event};
use udm_core::Phase;
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};

use super::*;
use crate::testing::{TestEngine, wait_for};

fn state(t: &TestEngine, id: JobId) -> JobState {
    t.engine.jobs().unwrap().into_iter().find(|j| j.id == id).unwrap().state
}

fn spec(folder: &Path) -> JobSpec {
    JobSpec::new(JobKind::Scan, "thing").folder(folder)
}

/// A job that waits until told to go on, checking for cancellation.
fn blocked(t: &TestEngine, spec: JobSpec) -> (JobId, mpsc::Sender<()>) {
    let (go, wait) = mpsc::channel::<()>();
    let id = start(t.inner(), spec, move |_, job| {
        while wait.recv_timeout(Duration::from_millis(5)) == Err(mpsc::RecvTimeoutError::Timeout) {
            job.checkpoint()?;
        }
        Ok(JobOutcome::Done)
    });
    (id, go)
}

#[test]
fn one_job_per_folder_in_the_order_they_were_started() {
    let t = TestEngine::new();
    let (folder, other) = (t.path("a"), t.path("b"));
    let (first, go_first) = blocked(&t, spec(&folder));
    let (second, go_second) = blocked(&t, spec(&folder.join("inside")));
    let (third, go_third) = blocked(&t, spec(&folder));
    let (elsewhere, go_elsewhere) = blocked(&t, spec(&other));
    assert!(matches!(state(&t, first), JobState::Running(_)));
    assert!(matches!(state(&t, second), JobState::Queued), "a folder inside is the same folder");
    assert!(matches!(state(&t, third), JobState::Queued));
    assert!(matches!(state(&t, elsewhere), JobState::Running(_)));
    assert!(hold(t.inner(), &folder).is_none());

    go_first.send(()).unwrap();
    t.done(first);
    wait_for("the second", || matches!(state(&t, second), JobState::Running(_)).then_some(()));
    assert!(matches!(state(&t, third), JobState::Queued), "no overtaking");
    go_second.send(()).unwrap();
    go_third.send(()).unwrap();
    go_elsewhere.send(()).unwrap();
    t.done(third);
    t.done(elsewhere);
    let _held = hold(t.inner(), &folder).expect("free again");
    let (waiting, _go) = blocked(&t, spec(&folder));
    assert!(matches!(state(&t, waiting), JobState::Queued), "held folders make jobs wait");
    drop(_held);
    wait_for("the job", || matches!(state(&t, waiting), JobState::Running(_)).then_some(()));
}

#[test]
fn cancelling_stops_running_queued_and_paused_jobs() {
    let t = TestEngine::new();
    let folder = t.path("a");
    let running = start(t.inner(), spec(&folder), |_, job| {
        job.set_pausable(true);
        loop {
            job.checkpoint()?;
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let can_pause = || t.engine.jobs().unwrap().iter().any(|job| job.id == running && job.can_pause);
    wait_for("the job to allow a pause", || can_pause().then_some(()));
    let (queued, _go_queued) = blocked(&t, spec(&folder));
    let (behind, go_behind) = blocked(&t, spec(&folder));

    t.engine.cancel_job(queued).unwrap();
    assert!(matches!(state(&t, queued), JobState::Cancelled));
    assert!(matches!(state(&t, behind), JobState::Queued));

    t.engine.pause_job(running).unwrap();
    assert!(matches!(state(&t, running), JobState::Paused(_)));
    t.engine.resume_job(running).unwrap();
    assert!(matches!(state(&t, running), JobState::Running(_)));
    t.engine.pause_job(running).unwrap();
    t.engine.cancel_job(running).unwrap();
    assert!(matches!(t.finish(running), JobState::Cancelled), "a paused job can be cancelled");
    go_behind.send(()).unwrap();
    t.done(behind);
    let error = t.engine.cancel_job(JobId::new()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

#[test]
fn only_pausable_jobs_pause() {
    let t = TestEngine::new();
    let (id, go) = blocked(&t, spec(&t.path("a")));
    assert_eq!(t.engine.pause_job(id).unwrap_err().kind(), ErrorKind::Busy);
    go.send(()).unwrap();
    t.done(id);
}

#[test]
fn a_panic_fails_the_job_and_nothing_else() {
    let t = TestEngine::new();
    let folder = t.path("a");
    let broken = start(t.inner(), spec(&folder), |_, _| panic!("broken on purpose"));
    let JobState::Failed(failure) = t.finish(broken) else { panic!("it must fail") };
    assert_eq!(failure.kind, ErrorKind::Internal);
    assert!(failure.detail.contains("broken on purpose"), "{}", failure.detail);
    let after = start(t.inner(), spec(&folder), |_, _| Ok(JobOutcome::Done));
    t.done(after);
}

#[test]
fn disk_permits_are_limited_and_given_back() {
    let t = TestEngine::new();
    let using = Arc::new(AtomicUsize::new(0));
    let most = Arc::new(AtomicUsize::new(0));
    let jobs: Vec<_> = (0..6)
        .map(|i| {
            let (using, most) = (using.clone(), most.clone());
            start(t.inner(), spec(&t.path(&i.to_string())), move |_, job| {
                let _disk = job.disk()?;
                most.fetch_max(using.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                // The first ones stay until as many as may are there at once,
                // and all long enough for one too many to be noticed.
                wait_for("others", || (most.load(Ordering::SeqCst) >= disk::PERMITS).then_some(()));
                std::thread::sleep(Duration::from_millis(20));
                using.fetch_sub(1, Ordering::SeqCst);
                Ok(JobOutcome::Done)
            })
        })
        .collect();
    for job in jobs {
        t.done(job);
    }
    assert_eq!(most.load(Ordering::SeqCst), disk::PERMITS);
}

#[test]
fn progress_is_announced_at_most_ten_times_a_second_and_the_end_always() {
    let t = TestEngine::new();
    let mut events = t.engine.subscribe();
    let started = Instant::now();
    let id = start(t.inner(), spec(&t.path("a")), |_, job| {
        let until = Instant::now() + Duration::from_millis(450);
        let mut done = 0;
        while Instant::now() < until {
            done += 1;
            job.ctx.report(Progress { done_bytes: done, total_bytes: Some(1 << 40), ..Progress::new(Phase::Scanning) });
        }
        Ok(JobOutcome::Done)
    });
    t.done(id);
    let allowed = started.elapsed().as_millis() as usize / 100 + 2;
    let (mut running, mut last) = (0, None);
    while let Ok(event) = events.try_recv() {
        if let Event::JobChanged(info) = event {
            running += usize::from(matches!(info.state, JobState::Running(_)));
            last = Some(info.state);
        }
    }
    assert!(running >= 2, "progress arrived: {running}");
    // One more for the start itself.
    assert!(running <= allowed + 1, "{running} events, {allowed} allowed");
    assert!(matches!(last, Some(JobState::Completed(JobOutcome::Done))));
}

#[test]
fn the_history_survives_a_restart_and_can_be_cleared() {
    let mut t = TestEngine::new();
    let ok = start(t.inner(), spec(&t.path("a")), |_, _| Ok(JobOutcome::Done));
    t.done(ok);
    let failed = start(t.inner(), spec(&t.path("a")), |_, _| Err(Error::new(ErrorKind::Network, "no route")));
    t.finish(failed);
    let preview = JobSpec::new(JobKind::Preview, "thing");
    let preview = start(t.inner(), preview, |_, _| Ok(JobOutcome::Done));
    t.done(preview);
    let (running, _go) = blocked(&t, spec(&t.path("a")));
    let listed: Vec<_> = t.engine.jobs().unwrap().iter().map(|j| j.id).collect();
    assert_eq!(listed, [running, preview, failed, ok], "active first, then newest first");

    t.reopen();
    let jobs = t.engine.jobs().unwrap();
    assert_eq!(jobs.len(), 3, "previews are not kept: {jobs:?}");
    assert!(matches!(state(&t, ok), JobState::Completed(JobOutcome::Done)));
    assert!(matches!(state(&t, running), JobState::Cancelled), "closing cancels and records");
    let JobState::Failed(failure) = state(&t, failed) else { panic!() };
    assert_eq!((failure.kind, failure.detail.as_str()), (ErrorKind::Network, "no route"));
    t.engine.clear_finished_jobs().unwrap();
    assert!(t.engine.jobs().unwrap().is_empty());
    t.reopen();
    assert!(t.engine.jobs().unwrap().is_empty());
}

#[test]
fn closing_cancels_jobs_and_is_safe_to_repeat() {
    let t = TestEngine::new();
    let (running, _go) = blocked(&t, spec(&t.path("a")));
    let (queued, _go_queued) = blocked(&t, spec(&t.path("a")));
    t.engine.close();
    t.engine.close();
    assert!(matches!(state(&t, running), JobState::Cancelled));
    assert!(matches!(state(&t, queued), JobState::Cancelled));
    let late = start(t.inner(), spec(&t.path("a")), |_, _| Ok(JobOutcome::Done));
    assert!(matches!(state(&t, late), JobState::Cancelled));
}

#[test]
fn quiet_work_gives_way_to_jobs_and_to_the_user() {
    let t = TestEngine::new();
    let folder = t.path("a");
    let quiet = |t: &TestEngine| {
        let held = hold(t.inner(), &folder).expect("free");
        // Works on it until it is asked to stop.
        std::thread::spawn(move || {
            let ctx = held.context();
            wait_for("being asked to stop", || ctx.check().is_err().then_some(()));
        })
    };
    let comparing = quiet(&t);
    let job = start(t.inner(), spec(&folder), |_, _| Ok(JobOutcome::Done));
    t.done(job);
    comparing.join().unwrap();

    let comparing = quiet(&t);
    let taken = take_over(t.inner(), &folder).expect("the user goes first");
    comparing.join().unwrap();
    assert!(hold(t.inner(), &folder.join("inside")).is_none());
    drop(taken);

    let (running, go) = blocked(&t, spec(&folder));
    assert!(take_over(t.inner(), &folder).is_none(), "a job is not pushed aside");
    go.send(()).unwrap();
    t.done(running);
}

#[test]
fn transient_jobs_are_shown_while_they_run_and_leave_nothing_behind() {
    let t = TestEngine::new();
    let upload = JobSpec::new(JobKind::Upload, "thing").transient();
    let (id, go) = blocked(&t, upload);
    assert!(matches!(state(&t, id), JobState::Running(_)));
    assert!(t.inner().jobs.is_idle(None), "it does not count as work");
    let mut events = t.engine.subscribe();
    go.send(()).unwrap();
    wait_for("it to end", || t.engine.jobs().unwrap().is_empty().then_some(()));
    let ended = |event| matches!(event, Event::JobChanged(info) if info.id == id && !info.state.is_active());
    assert!(std::iter::from_fn(|| events.try_recv().ok()).any(ended), "the end was announced");
    assert!(t.inner().db.job_history().unwrap().is_empty());

    let (busy, go) = blocked(&t, spec(&t.path("a")));
    assert!(!t.inner().jobs.is_idle(None));
    assert!(t.inner().jobs.is_idle(Some(busy)));
    go.send(()).unwrap();
    t.done(busy);
}

#[test]
fn a_job_waiting_for_the_disk_is_shown_as_waiting_and_goes_in_turn() {
    let t = TestEngine::new();
    let order = Arc::new(Mutex::new(Vec::new()));
    let (mut jobs, mut go) = (Vec::new(), Vec::new());
    for number in 0..disk::PERMITS + 2 {
        let (sender, wait) = mpsc::channel::<()>();
        let turns = order.clone();
        let id = start(t.inner(), spec(&t.path(&number.to_string())), move |_, job| {
            let _disk = job.disk()?;
            turns.lock().push(number);
            job.ctx.report(Progress::new(Phase::Scanning));
            wait.recv().unwrap();
            Ok(JobOutcome::Done)
        });
        let has_it = number < disk::PERMITS;
        wait_for("its turn", || {
            if has_it { order.lock().contains(&number) } else { t.inner().jobs.disk.is_waiting(id) }.then_some(())
        });
        jobs.push(id);
        go.push(sender);
    }
    for (number, id) in jobs.iter().enumerate() {
        let shown = state(&t, *id);
        assert_eq!(matches!(shown, JobState::Queued), number >= disk::PERMITS, "{number}: {shown:?}");
    }
    for (sender, id) in go.iter().zip(&jobs) {
        sender.send(()).unwrap();
        t.done(*id);
    }
    assert!(order.lock().is_sorted(), "{:?}", order.lock());
}

#[test]
fn pausing_reaches_the_download() {
    let t = TestEngine::new();
    let token = udm_network::PauseToken::default();
    let bound = token.clone();
    let id = start(t.inner(), spec(&t.path("a")), move |_, job| {
        job.set_pausable(true);
        job.pause.bind(bound);
        while job.checkpoint().is_ok() {
            std::thread::sleep(Duration::from_millis(1));
        }
        Err(Error::Cancelled)
    });
    let paused = |wanted: bool| wait_for("the download to follow", || (token.is_paused() == wanted).then_some(()));
    wait_for("the job to allow a pause", || t.engine.pause_job(id).ok());
    paused(true);
    t.engine.resume_job(id).unwrap();
    paused(false);
    t.engine.pause_job(id).unwrap();
    paused(true);
    t.engine.cancel_job(id).unwrap();
    paused(false);
    assert!(matches!(t.finish(id), JobState::Cancelled));
}

fn removed(events: &mut udm_api::EventReceiver) -> Vec<JobId> {
    let ids = std::iter::from_fn(|| events.try_recv().ok()).filter_map(|event| match event {
        Event::JobsRemoved(ids) => Some(ids),
        _ => None,
    });
    ids.flatten().collect()
}

#[test]
fn whoever_shows_the_list_hears_which_old_jobs_fall_out_of_it() {
    let t = TestEngine::new();
    let quick = || start(t.inner(), JobSpec::new(JobKind::Scan, "quick"), |_, _| Ok(JobOutcome::Done));
    let ids: Vec<JobId> = (0..FINISHED_KEPT)
        .map(|_| {
            let id = quick();
            t.done(id);
            id
        })
        .collect();
    let mut events = t.engine.subscribe();
    let last = [quick(), quick()];
    last.iter().for_each(|id| _ = t.done(*id));
    wait_for("the oldest to go", || (t.engine.jobs().unwrap().len() == FINISHED_KEPT).then_some(()));
    assert_eq!(removed(&mut events), ids[..2]);
}

/// A plan that names a phase which the work does not go through, or leaves out
/// one that it does, does not come near the end.
#[test]
fn every_kind_of_job_comes_to_the_end_of_its_plan() {
    let t = TestEngine::new();
    // How far the whole was when the work ended.
    let ended = |what: &str, job: JobId| {
        let outcome = t.done(job);
        let table = t.inner().jobs.table.lock();
        let live = table.jobs.iter().find(|entry| entry.info.id == job).unwrap().live.lock().snapshot();
        let overall = live.overall.unwrap_or_else(|| panic!("{what} says nothing about the whole"));
        assert!((0.9..=1.0).contains(&overall), "{what} ended at {overall}: {:?}", live.progress);
        outcome
    };
    let version = |n: u64| {
        Tree::new()
            .file("same.bin", random_bytes(1, 600_000))
            .file("data.bin", random_bytes(n, 900_000))
            .file(&format!("only{n}.bin"), random_bytes(n + 50, 40_000))
    };
    let app = t.folder("App", &version(1));
    let request = udm_api::AddFolder { path: app.clone(), name: "App".into(), exclude: Vec::new() };
    let (id, first_scan) = t.engine.add_folder(request).unwrap();
    ended("the first scan", first_scan);
    std::fs::write(app.join("same.bin"), random_bytes(1, 600_000)).unwrap();
    ended("a scan", t.engine.scan(id).unwrap());
    ended("a check of all files", t.engine.check_files(id).unwrap());

    let output = t.path("up.udmpatch");
    let request = udm_api::CreatePatch {
        new: udm_api::PatchTarget::Folder(t.folder("New", &version(2))),
        base: udm_api::PatchBase::OldFolder(app.clone()),
        output: output.clone(),
        preset: udm_api::Preset::Balanced,
        label: None,
        notes: String::new(),
    };
    ended("a patch", t.engine.create_patch(request).unwrap());
    ended("a file list", t.engine.export_file_list(id, &t.path("App.udmlist")).unwrap());

    let source = udm_api::UpdateSource::Patch { file: output, folder: app.clone() };
    let JobOutcome::Preview(shown) = ended("a preview", t.engine.preview_update(source).unwrap()) else { panic!() };
    let request =
        udm_api::InstallRequest { preview: shown.id, keep_previous: true, conflicts: udm_api::ConflictChoice::Stop };
    ended("an install", t.engine.install(request).unwrap());

    let from = udm_api::PackageSource::Folder(t.folder("Maps", &Tree::new().file("m.bin", random_bytes(9, 700_000))));
    ended("a look at an add-on", t.engine.preview_import(id, from.clone()).unwrap());
    let request = udm_api::ImportPackage { item: id, name: "Maps".into(), from, leave_out: Vec::new() };
    let JobOutcome::PackageImported(package) = ended("an add-on", t.engine.import_package(request).unwrap()) else {
        panic!()
    };
    ended("an exported add-on", t.engine.export_package(package, &t.path("Maps.udmpkg")).unwrap());

    let kept = version(1).manifest(TEST_CHUNKING).build_id();
    ended("removing a kept version", t.engine.remove_kept_version(id, kept).unwrap());
    std::fs::rename(&app, t.path("Moved")).unwrap();
    ended("a moved folder", t.engine.relocate_item(id, &t.path("Moved")).unwrap());
}

#[test]
fn a_job_that_was_started_again_counts_even_if_the_old_entry_is_gone() {
    let t = TestEngine::new();
    // Somebody clears the list at that very moment.
    let spec = JobSpec::new(JobKind::Scan, "again").retry(|engine| {
        clear_finished(engine)?;
        Ok(start(engine, JobSpec::new(JobKind::Scan, "again"), |_, _| Ok(JobOutcome::Done)))
    });
    let failed = start(t.inner(), spec, |_, _| Err(Error::new(ErrorKind::Io, "the drive was away")));
    assert!(matches!(t.finish(failed), JobState::Failed(_)));
    let again = t.engine.retry_job(failed).unwrap();
    assert!(matches!(t.done(again), JobOutcome::Done));
}
