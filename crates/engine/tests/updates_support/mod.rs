//! What the tests of updates, add-ons and patches share.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use udm_api::{
    Backend, ConflictChoice, CreatePatch, ImportPackage, InstallRequest, InstallSummary, JobOutcome, JobState,
    PackageSource, PatchBase, PatchTarget, Preset, RetentionPolicy, UpdatePreview, UpdateSource,
};
use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};
use udm_core::{BuildId, CollectionId, JobId, PackageId, Phase, ProfileId};
use udm_engine::testing::TestEngine;

/// Versions that share files, some of them moved or partly changed.
pub fn version(number: u64) -> Tree {
    let mut long = random_bytes(1, 60_000);
    let at = (number as usize * 9_000) % 50_000;
    long[at..at + 500].copy_from_slice(&random_bytes(number, 500));
    Tree::new()
        .file("long.pak", long)
        .file("common.dat", random_bytes(2, 20_000))
        .file(&format!("levels/{}.map", number % 3), random_bytes(100 + number % 2, 15_000))
        .file("app.exe", random_bytes(200 + number, 12_000))
}

pub fn build(tree: &Tree) -> BuildId {
    tree.manifest(TEST_CHUNKING).build_id()
}

/// An item holding `tree`, which keeps what it replaces.
pub fn item(t: &TestEngine, tree: &Tree) -> CollectionId {
    let id = t.add(&t.folder("App", tree));
    t.engine.set_retention(id, RetentionPolicy::KeepAll).unwrap();
    id
}

/// A patch from one content to another, made from folders of the test.
pub fn patch(t: &TestEngine, name: &str, old: &Tree, new: &Tree) -> PathBuf {
    let old_folder = t.folder(&format!("{name}-old"), old);
    let new_folder = t.folder(&format!("{name}-new"), new);
    let output = t.path(&format!("{name}.udmpatch"));
    create(t, new_folder, PatchBase::OldFolder(old_folder), &output);
    output
}

/// The same as something to install into the item.
pub fn from_patch(t: &TestEngine, name: &str, old: &Tree, new: &Tree) -> UpdateSource {
    UpdateSource::Patch { file: patch(t, name, old, new), folder: t.path("App") }
}

pub fn kept_version(id: CollectionId, tree: &Tree) -> UpdateSource {
    UpdateSource::Version { item: id, build: build(tree) }
}

pub fn current(t: &TestEngine, id: CollectionId) -> BuildId {
    t.item(id).version.unwrap().build
}

pub fn import(t: &TestEngine, id: CollectionId, name: &str, from: PackageSource) -> PackageId {
    let job =
        t.engine.import_package(ImportPackage { item: id, name: name.into(), from, leave_out: Vec::new() }).unwrap();
    match t.done(job) {
        JobOutcome::PackageImported(package) => package,
        other => panic!("{other:?}"),
    }
}

/// Switches to a profile, or to the version without add-ons.
#[track_caller]
pub fn switch(t: &TestEngine, id: CollectionId, profile: Option<ProfileId>) {
    let shown = preview(t, UpdateSource::Profile { item: id, profile });
    assert_eq!(shown.unavailable_bytes, 0);
    install(t, &shown);
}

pub fn create(t: &TestEngine, new_folder: PathBuf, base: PatchBase, output: &Path) {
    let request = CreatePatch {
        new: PatchTarget::Folder(new_folder),
        base,
        output: output.to_owned(),
        preset: Preset::Balanced,
        label: None,
        notes: String::new(),
    };
    t.done(t.engine.create_patch(request).unwrap());
}

pub fn preview(t: &TestEngine, source: UpdateSource) -> UpdatePreview {
    match t.done(t.engine.preview_update(source).unwrap()) {
        JobOutcome::Preview(preview) => *preview,
        other => panic!("not a preview: {other:?}"),
    }
}

pub fn request(preview: &UpdatePreview, keep_previous: bool, conflicts: ConflictChoice) -> InstallRequest {
    InstallRequest { preview: preview.id, keep_previous, conflicts }
}

/// Installs what was previewed, keeping the previous version.
#[track_caller]
pub fn install(t: &TestEngine, preview: &UpdatePreview) -> InstallSummary {
    install_with(t, preview, true, ConflictChoice::Stop)
}

#[track_caller]
pub fn install_with(t: &TestEngine, preview: &UpdatePreview, keep: bool, conflicts: ConflictChoice) -> InstallSummary {
    let job = t.engine.install(request(preview, keep, conflicts)).unwrap();
    match t.done(job) {
        JobOutcome::Installed(summary) => summary,
        other => panic!("not installed: {other:?}"),
    }
}

#[track_caller]
pub fn failure(state: JobState) -> udm_core::ErrorKind {
    match state {
        JobState::Failed(failure) => failure.kind,
        other => panic!("it did not fail: {other:?}"),
    }
}

/// Runs a job and prints how long each of its phases was seen.
pub fn timed(t: &TestEngine, what: &str, job: JobId) -> JobOutcome {
    let started = Instant::now();
    let mut phases: Vec<(Phase, Duration)> = Vec::new();
    let mut last = Instant::now();
    let outcome = loop {
        let state = t.engine.jobs().unwrap().into_iter().find(|j| j.id == job).unwrap().state;
        let passed = last.elapsed();
        last = Instant::now();
        match state {
            JobState::Running(live) => match phases.last_mut() {
                Some((phase, time)) if *phase == live.progress.phase => *time += passed,
                _ => phases.push((live.progress.phase, passed)),
            },
            JobState::Completed(outcome) => break outcome,
            JobState::Failed(failure) => panic!("{what}: {failure:?}"),
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let phases: Vec<_> = phases.iter().map(|(phase, time)| format!("{phase:?} {}", time.as_millis())).collect();
    println!("{what:<44} {:>6} ms   {}", started.elapsed().as_millis(), phases.join(", "));
    outcome
}

/// Overwrites all stored blocks with nothing.
pub fn damage(t: &TestEngine) {
    fn packs(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                packs(&path, found);
            } else if path.extension().is_some_and(|ending| ending == "udmpack") {
                found.push(path);
            }
        }
    }
    let mut files = Vec::new();
    packs(t.temp.path(), &mut files);
    assert!(!files.is_empty());
    for file in files {
        let length = std::fs::metadata(&file).unwrap().len();
        std::fs::write(&file, vec![0; usize::try_from(length).unwrap()]).unwrap();
    }
}
