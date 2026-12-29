//! The whole of it, on a computer of each test's own.

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use semver::Version;
use udm_core::{CancelToken, Error, ErrorKind, OpContext};

use crate::install::{Step, install_with};
use crate::programs::Lock;
use crate::remove::uninstall_with;
use crate::testing::World;
use crate::{
    APP, Busy, Choices, Exit, HELPERS, Order, Places, State, busy, choose_folder, current_choices, detect, install,
    note_version, registry, shortcut, silent_install, silent_uninstall, uninstall,
};

fn version(text: &str) -> Version {
    Version::parse(text).expect("a version")
}

fn defaults(world: &World) -> Choices {
    Choices { folder: world.places.program.clone(), desktop: false, startup: false, file_types: true }
}

fn everything(world: &World) -> Choices {
    Choices { desktop: true, startup: true, ..defaults(world) }
}

fn try_put(world: &World, tag: &str, choices: &Choices, ctx: &OpContext) -> Result<(), Error> {
    let (package, version) = (world.package(tag), version(tag));
    install(&Order { places: &world.places, package: &package, version: &version, choices, not_before: None }, ctx)
}

fn put(world: &World, tag: &str, choices: &Choices) {
    try_put(world, tag, choices, &OpContext::detached()).expect("installed");
}

fn remove(world: &World, data: bool) -> Result<(), Error> {
    uninstall(&world.places, &world.places.program, data, &OpContext::detached())
}

fn read(path: &Path) -> String {
    String::from_utf8_lossy(&fs::read(path).expect("readable")).into_owned()
}

fn link(folder: &Path) -> PathBuf {
    folder.join("UDM.lnk")
}

fn value(world: &World, key: &str, name: &str) -> Option<String> {
    registry::read_text(&format!(r"{}\{key}", world.places.registry), name)
}

const UNINSTALL: &str = r"Microsoft\Windows\CurrentVersion\Uninstall\UDM";
const RUN: &str = r"Microsoft\Windows\CurrentVersion\Run";

/// Held so that nobody else may write to it.
fn hold(path: &Path) -> fs::File {
    OpenOptions::new().read(true).share_mode(1).open(path).expect("held")
}

/// Another program, without a window of its own.
fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null());
    command
}

/// A program that runs for a while, ended with the test.
struct Runs(Child);

impl Runs {
    /// Puts a program of Windows in the place of one of ours. That one runs is
    /// something else for Windows than that its file is held.
    fn prepare(path: &Path) {
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).expect("Windows");
        fs::remove_file(path).expect("removed");
        fs::copy(system.join(r"System32\PING.EXE"), path).expect("copied");
    }

    fn start(path: &Path) -> Self {
        Self(command(path).args(["-n", "60", "127.0.0.1"]).spawn().expect("it starts"))
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The other name Windows has for `path`, where the drive keeps such names.
fn short(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut found = [0; 1024];
    // SAFETY: the name is zero-terminated, and the buffer is passed with its size.
    let length = unsafe {
        windows::Win32::Storage::FileSystem::GetShortPathNameW(windows::core::PCWSTR(name.as_ptr()), Some(&mut found))
    } as usize;
    let found: PathBuf = std::ffi::OsString::from_wide(&found[..length]).into();
    (length > 0 && found != path).then_some(found)
}

/// `link` leads to `folder`.
fn junction(link: &Path, folder: &Path) {
    let made = command("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(folder).output().expect("made");
    assert!(made.status.success(), "{made:?}");
}

fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).expect("readable");
    let mut names: Vec<_> =
        entries.map(|entry| entry.expect("readable").file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn a_fresh_installation_writes_what_windows_needs() {
    let world = World::new();
    put(&world, "1.2.0", &defaults(&world));
    let folder = &world.places.program;
    let app = folder.join(APP);
    assert!(read(&app).contains("app 1.2.0"));
    for name in HELPERS {
        assert!(read(&folder.join(name)).starts_with(&format!("{name} 1.2.0 ")));
    }
    assert_eq!(fs::read_dir(folder).expect("readable").count(), 3, "nothing is left beside them");

    let folder_text = folder.to_str().expect("text");
    let app_text = app.to_str().expect("text");
    let entry = |name| value(&world, UNINSTALL, name);
    assert_eq!(entry("DisplayName").as_deref(), Some("UDM"));
    assert_eq!(entry("DisplayVersion").as_deref(), Some("1.2.0"));
    assert_eq!(entry("DisplayIcon").as_deref(), Some(app_text));
    assert_eq!(entry("InstallLocation").as_deref(), Some(folder_text));
    assert_eq!(entry("UninstallString"), Some(format!("\"{app_text}\" --uninstall")));
    let dword = registry::read(&world.places.uninstall_key(), "NoModify").expect("there");
    assert_eq!(u32::try_from(dword).expect("a number"), 1);

    let menu = link(&world.places.start_menu);
    assert_eq!(shortcut::target(&menu), Some(app.clone()));
    assert!(!link(&world.places.desktop).exists());
    assert_eq!(value(&world, RUN, "UDM"), None);
    for (extension, progid) in [(".udmpatch", "UDM.Patch"), (".udmlist", "UDM.FileList"), (".udmaddon", "UDM.Addon")] {
        assert_eq!(value(&world, &format!(r"Classes\{extension}"), "").as_deref(), Some(progid));
        let command = value(&world, &format!(r"Classes\{progid}\shell\open\command"), "");
        assert_eq!(command, Some(format!("\"{app_text}\" \"%1\"")));
        let icon = value(&world, &format!(r"Classes\{progid}\DefaultIcon"), "");
        assert_eq!(icon, Some(format!("{app_text},0")));
    }
}

#[test]
fn the_short_name_of_a_folder_means_the_same_one() {
    let world = World::new();
    let parent = world.root().join("A folder with a long name");
    fs::create_dir(&parent).expect("made");
    let Some(other) = short(&parent) else {
        eprintln!("this drive keeps no short names");
        return;
    };
    let (long, short) = (parent.join("UDM"), other.join("UDM"));
    // Empty keys may stay: other programs keep theirs there as well.
    let snapshot = || {
        let mut all = world.snapshot();
        all.retain(|name, _| !name.starts_with("registry ") || name.contains('['));
        all
    };
    let before = snapshot();
    for (installed, removed) in [(&short, &long), (&long, &short), (&short, &short)] {
        put(&world, "1.0.0", &Choices { folder: installed.clone(), ..everything(&world) });
        assert_eq!(value(&world, UNINSTALL, "InstallLocation").as_deref(), long.to_str());
        assert_eq!(shortcut::target(&link(&world.places.desktop)), Some(long.join(APP)));
        for folder in [&long, &short] {
            assert_eq!(
                current_choices(&world.places, folder),
                Choices { folder: folder.clone(), ..everything(&world) }
            );
        }
        uninstall(&world.places, removed, false, &OpContext::detached()).expect("removed");
        assert_eq!(snapshot(), before);
    }

    // UDM's own data is recognised as well.
    let data = &world.places.data[0].with_file_name("UDM and its data");
    fs::create_dir_all(data).expect("made");
    let places = Places { data: [data.clone(), data.clone()], ..world.places.clone() };
    let inside = self::short(data).expect("as before").join("Programs");
    assert_eq!(choose_folder(&places, &inside).expect_err("refused").kind(), ErrorKind::NotPossible);
}

#[test]
fn every_option_can_be_chosen_and_taken_back() {
    let world = World::new();
    put(&world, "1.0.0", &everything(&world));
    let app = world.places.program.join(APP);
    assert_eq!(value(&world, RUN, "UDM"), Some(format!("\"{}\" --background", app.display())));
    assert_eq!(shortcut::target(&link(&world.places.desktop)), Some(app));
    assert_eq!(current_choices(&world.places, &world.places.program), everything(&world));

    put(&world, "1.0.0", &Choices { file_types: false, ..defaults(&world) });
    assert_eq!(value(&world, RUN, "UDM"), None);
    assert!(!link(&world.places.desktop).exists());
    assert_eq!(value(&world, r"Classes\.udmpatch", ""), None);
    assert!(!registry::exists(&world.places.class_key("UDM.Patch")));
    assert!(!registry::exists(&world.places.class_key(".udmpatch")));
}

#[test]
fn what_is_installed_is_told_apart() {
    let world = World::new();
    let setup = version("2.0.0");
    let found = detect(&world.places, &setup);
    assert_eq!((found.state, found.folder, found.version), (State::Missing, world.places.program.clone(), None));

    for (installed, state) in [("1.9.9", State::Older), ("2.0.0", State::Equal), ("2.0.1", State::Newer)] {
        put(&world, installed, &defaults(&world));
        let found = detect(&world.places, &setup);
        assert_eq!((found.state, found.version), (state, Some(version(installed))));
    }

    registry::write(&world.places.uninstall_key(), "DisplayVersion", &"two".into()).expect("written");
    let found = detect(&world.places, &setup);
    assert_eq!((found.state, found.version), (State::Unknown, None));
    // Files without an entry in Windows are an installation of unknown version.
    registry::remove_tree(&world.places.uninstall_key()).expect("removed");
    assert_eq!(detect(&world.places, &setup).state, State::Unknown);
}

#[test]
fn early_versions_are_told_apart_by_their_number() {
    let world = World::new();
    put(&world, "0.1.0-beta.9", &defaults(&world));
    for (setup, state) in [("0.1.0-beta.10", State::Older), ("0.1.0", State::Older), ("0.1.0-beta.2", State::Newer)] {
        assert_eq!(detect(&world.places, &version(setup)).state, state, "{setup}");
    }
    put(&world, "0.1.0", &defaults(&world));
    assert_eq!(detect(&world.places, &version("0.1.0-beta.10")).state, State::Newer);
}

#[test]
fn another_folder_is_remembered_and_a_stale_entry_is_not_believed() {
    let world = World::new();
    let elsewhere = world.root().join("Tools").join("UDM");
    put(&world, "1.0.0", &Choices { folder: elsewhere.clone(), ..defaults(&world) });
    assert_eq!(detect(&world.places, &version("1.0.0")).folder, elsewhere);
    fs::remove_dir_all(&elsewhere).expect("removed by hand");
    let found = detect(&world.places, &version("1.0.0"));
    assert_eq!((found.state, found.folder), (State::Missing, world.places.program.clone()));
}

#[test]
fn only_an_empty_folder_or_an_earlier_installation_is_taken() {
    let world = World::new();
    let pick = |name: &str| world.root().join(name);
    assert_eq!(choose_folder(&world.places, &pick("new")).expect("absent"), pick("new"));
    fs::create_dir(pick("empty")).expect("made");
    assert_eq!(choose_folder(&world.places, &pick("empty")).expect("empty"), pick("empty"));
    fs::create_dir(pick("full")).expect("made");
    fs::write(pick("full").join("notes.txt"), "mine").expect("written");
    assert_eq!(choose_folder(&world.places, &pick("full")).expect("gets its own"), pick("full").join("UDM"));
    fs::write(pick("full").join(APP), "old").expect("written");
    assert_eq!(choose_folder(&world.places, &pick("full")).expect("an installation"), pick("full"));

    fs::create_dir_all(pick("taken").join("UDM")).expect("made");
    fs::write(pick("taken").join("UDM").join("mine.txt"), "mine").expect("written");
    fs::write(pick("taken").join("other.txt"), "x").expect("written");
    assert_eq!(choose_folder(&world.places, &pick("taken")).expect_err("in use").kind(), ErrorKind::NotPossible);
    assert!(choose_folder(&world.places, Path::new("relative")).is_err());

    let before = world.snapshot();
    let choices = Choices { folder: pick("taken"), ..defaults(&world) };
    let refused = try_put(&world, "1.0.0", &choices, &OpContext::detached());
    assert_eq!(refused.expect_err("not empty").kind(), ErrorKind::NotPossible);
    assert_eq!(world.snapshot(), before);
}

/// How an installation is stopped in the middle.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stop {
    Failure,
    Cancel,
    /// Everything stays as it is at that moment.
    PowerCut,
}

/// Installs with every option, ending at step number `at`, and says which step
/// that was.
fn stop_at(world: &World, tag: &str, at: usize, how: Stop) -> (Option<Step>, Result<(), Error>) {
    let token = CancelToken::new();
    let ctx = OpContext::new(Arc::new(|_| {}), token.clone());
    let mut steps = 0;
    let mut stopped = None;
    let (package, version, choices) = (world.package(tag), version(tag), everything(world));
    let order =
        Order { places: &world.places, package: &package, version: &version, choices: &choices, not_before: None };
    let result = catch_unwind(AssertUnwindSafe(|| {
        install_with(&order, &ctx, &mut |step| {
            steps += 1;
            if steps != at {
                return Ok(());
            }
            stopped = Some(step);
            match how {
                Stop::Failure => Err(Error::new(ErrorKind::Io, "made to fail")),
                Stop::Cancel => {
                    token.cancel();
                    Ok(())
                }
                // Nothing is taken back on the way out.
                Stop::PowerCut => resume_unwind(Box::new(())),
            }
        })
    }));
    (stopped, result.unwrap_or(Ok(())))
}

/// The world before an installation: an older one with an unfinished update, or
/// none, and always things of others that must stay.
fn prepared(earlier: bool) -> World {
    let world = World::new();
    if earlier {
        put(&world, "1.0.0", &defaults(&world));
        let work = world.places.program.with_file_name("UDM.update");
        fs::create_dir_all(&work).expect("made");
        fs::write(work.join("journal.json"), "unfinished").expect("written");
    } else {
        registry::write(&world.places.class_key(".udmpatch"), "", &"Other.Patch".into()).expect("written");
    }
    registry::write(&world.places.run_key(), "Other", &"other.exe".into()).expect("written");
    fs::write(link(&world.places.desktop), "not ours").expect("written");
    world
}

#[test]
fn a_failure_at_any_step_leaves_everything_as_it_was() {
    for (earlier, how) in [(false, Stop::Failure), (false, Stop::Cancel), (true, Stop::Failure), (true, Stop::Cancel)] {
        let mut at = 1;
        loop {
            let world = prepared(earlier);
            let before = world.snapshot();
            let (stopped, result) = stop_at(&world, "2.0.0", at, how);
            let Some(step) = stopped else {
                result.expect("every step was passed");
                break;
            };
            let kind = if how == Stop::Cancel { ErrorKind::Cancelled } else { ErrorKind::Io };
            assert_eq!(result.expect_err("stopped").kind(), kind, "{step:?}");
            assert_eq!(world.snapshot(), before, "{step:?}, earlier {earlier}, {how:?}");
            at += 1;
        }
        assert!(at > 15, "there are steps to stop at: {at}");
    }
}

#[test]
fn after_a_power_cut_udm_still_starts_and_setup_can_finish() {
    for earlier in [false, true] {
        let mut at = 1;
        loop {
            let world = prepared(earlier);
            let folder = world.places.program.clone();
            let Some(step) = stop_at(&world, "2.0.0", at, Stop::PowerCut).0 else { break };
            if earlier {
                // Each program is whole, and the app never newer than its helpers.
                let app = read(&folder.join(APP));
                assert!(app.contains("app 1.0.0") || app.contains("app 2.0.0"), "{step:?}");
                for name in HELPERS {
                    let helper = read(&folder.join(name));
                    let new = helper == format!("{name} 2.0.0 ").repeat(2000);
                    assert!(new || helper == format!("{name} 1.0.0 ").repeat(2000), "{step:?} {name}");
                    assert!(new || app.contains("app 1.0.0"), "{step:?} {name}");
                }
            }
            // The next setup finds what is there, keeps it and brings it to its end.
            let found = detect(&world.places, &version("2.0.0"));
            assert!(same_folder(&found.folder, &folder) && found.state != State::Newer, "{step:?}");
            let choices = current_choices(&world.places, &found.folder);
            assert!(choices.file_types, "{step:?}");
            put(&world, "2.0.0", &choices);
            assert_eq!(names(&folder), ["udm-cli.exe", "udm-updater.exe", "udm.exe"], "{step:?}");
            assert!(read(&folder.join(APP)).contains("app 2.0.0"));
            assert_eq!(detect(&world.places, &version("2.0.0")).state, State::Equal);
            assert_eq!(shortcut::target(&link(&world.places.start_menu)), Some(folder.join(APP)));
            assert_eq!(value(&world, RUN, "Other").as_deref(), Some("other.exe"));
            assert!(!folder.with_file_name("UDM.update").join("journal.json").exists());
            at += 1;
        }
        assert!(at > 15, "there are steps to stop at: {at}");
    }
}

fn same_folder(a: &Path, b: &Path) -> bool {
    crate::entries::same(a, b)
}

#[test]
fn an_update_ends_an_unfinished_self_update() {
    let world = prepared(true);
    put(&world, "2.0.0", &defaults(&world));
    let work = world.places.program.with_file_name("UDM.update");
    assert!(!work.join("journal.json").exists());
    assert!(!work.join("journal.json.setup-old").exists());
    assert!(read(&world.places.program.join(APP)).contains("app 2.0.0"));
}

#[test]
fn a_program_that_runs_is_never_touched() {
    for name in [APP, HELPERS[0], HELPERS[1]] {
        let world = World::new();
        put(&world, "1.0.0", &defaults(&world));
        let folder = &world.places.program;
        assert_eq!(busy(&world.places, folder, false), None);
        Runs::prepare(&folder.join(name));
        assert_eq!(busy(&world.places, folder, false), None);
        let runs = Runs::start(&folder.join(name));
        assert_eq!(busy(&world.places, folder, false), Some(Busy::Open), "{name}");
        let before = world.snapshot();
        let error = try_put(&world, "2.0.0", &defaults(&world), &OpContext::detached());
        assert_eq!(error.expect_err("open").kind(), ErrorKind::Busy, "{name}");
        assert_eq!(remove(&world, true).expect_err("open").kind(), ErrorKind::Busy, "{name}");
        assert_eq!(world.snapshot(), before, "{name}");
        drop(runs);
        // Windows and virus scanners may hold the file a moment longer.
        let until = Instant::now() + Duration::from_secs(10);
        while busy(&world.places, folder, false).is_some() {
            assert!(Instant::now() < until, "{name}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn udm_that_is_opened_in_the_middle_of_it_keeps_running() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    let app = world.places.program.join(APP);
    let (package, version, choices) = (world.package("2.0.0"), version("2.0.0"), defaults(&world));
    let order =
        Order { places: &world.places, package: &package, version: &version, choices: &choices, not_before: None };
    let mut runs = None;
    let mut before = None;
    let result = install_with(&order, &OpContext::detached(), &mut |step| {
        if step == Step::Unpacked {
            Runs::prepare(&app);
        }
        // Everything but the app itself is in place already.
        if step == Step::Place(2) {
            before = Some(fs::read(&app).expect("readable"));
            runs = Some(Runs::start(&app));
        }
        Ok(())
    });
    assert_eq!(result.expect_err("open").kind(), ErrorKind::Busy);
    assert_eq!(names(&world.places.program), ["udm-cli.exe", "udm-updater.exe", "udm.exe"]);
    assert_eq!(Some(fs::read(&app).expect("readable")), before);
    assert!(read(&world.places.program.join(HELPERS[0])).starts_with("udm-cli.exe 1.0.0 "));
    assert_eq!(value(&world, UNINSTALL, "DisplayVersion").as_deref(), Some("1.0.0"));
    drop(runs);
}

#[test]
fn an_update_or_a_setup_that_is_at_work_is_waited_for() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    let folder = &world.places.program;
    let work = folder.with_file_name("UDM.update");
    fs::create_dir_all(&work).expect("made");
    let lock = OpenOptions::new().write(true).create(true).truncate(false).open(work.join("lock")).expect("opened");
    lock.try_lock().expect("locked");
    assert_eq!(busy(&world.places, folder, false), Some(Busy::Changing));
    let before = world.snapshot();
    let error = try_put(&world, "2.0.0", &defaults(&world), &OpContext::detached());
    assert_eq!(error.expect_err("at work").kind(), ErrorKind::Busy);
    assert_eq!(remove(&world, false).expect_err("at work").kind(), ErrorKind::Busy);
    assert_eq!(world.snapshot(), before);
    drop(lock);
    assert_eq!(busy(&world.places, folder, false), None);
    remove(&world, false).expect("removed");
    assert!(!work.exists());
}

#[test]
fn setups_at_the_same_time_take_turns() {
    let world = World::new();
    let files = ["1.0.0", "1.1.0", "1.2.0"].map(|tag| (world.setup_file(tag), version(tag)));
    let exits: Vec<Exit> = std::thread::scope(|scope| {
        let runs = files.each_ref().map(|(file, version)| {
            let places = &world.places;
            scope.spawn(move || silent_install(places, file, version, Duration::from_secs(30), &OpContext::detached()))
        });
        runs.into_iter().map(|run| run.join().expect("ended")).collect()
    });
    assert!(exits.iter().all(|exit| matches!(exit, Exit::Done | Exit::Newer)), "{exits:?}");
    // The newest wins, whoever was first.
    assert_eq!(exits[2], Exit::Done);
    assert_eq!(value(&world, UNINSTALL, "DisplayVersion").as_deref(), Some("1.2.0"));
    let folder = &world.places.program;
    assert!(read(&folder.join(APP)).contains("app 1.2.0"));
    assert!(HELPERS.iter().all(|name| read(&folder.join(name)).starts_with(&format!("{name} 1.2.0 "))));
    assert_eq!(names(folder), ["udm-cli.exe", "udm-updater.exe", "udm.exe"]);
    assert_eq!(names(folder.parent().expect("a folder")), ["UDM"]);
}

/// Two at once would mix two versions, and nothing of it may stay behind.
#[test]
fn only_one_has_the_lock_however_many_come_and_go() {
    let world = World::new();
    let folder = &world.places.program;
    let (inside, turns) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..300 {
                    if let Ok(lock) = Lock::hold(folder) {
                        assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0, "two hold it");
                        turns.fetch_add(1, Ordering::SeqCst);
                        std::thread::yield_now();
                        inside.fetch_sub(1, Ordering::SeqCst);
                        drop(lock);
                    }
                }
            });
        }
    });
    assert!(turns.into_inner() >= 8);
    assert!(!folder.with_file_name("UDM.update").exists());
}

#[test]
fn a_newer_version_that_came_in_the_meantime_stays() {
    let world = World::new();
    put(&world, "2.0.0", &defaults(&world));
    let before = world.snapshot();
    let error = try_put(&world, "1.0.0", &everything(&world), &OpContext::detached());
    assert_eq!(error.expect_err("newer").kind(), ErrorKind::Conflict);
    assert_eq!(world.snapshot(), before);
}

#[test]
fn as_long_as_it_is_shown_it_can_be_cancelled() {
    let world = prepared(true);
    let before = world.snapshot();
    let (package, version, choices) = (world.package("2.0.0"), version("2.0.0"), everything(&world));
    let token = CancelToken::new();
    let ctx = OpContext::new(Arc::new(|_| {}), token.clone());
    let started = Instant::now();
    let not_before = Some(started + Duration::from_secs(60));
    let order = Order { places: &world.places, package: &package, version: &version, choices: &choices, not_before };
    let mut waits = false;
    let result = install_with(&order, &ctx, &mut |step| {
        waits |= step == Step::Unpacked;
        assert_ne!(step, Step::Journal, "nothing is put in place before its time");
        if waits {
            let token = token.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                token.cancel();
            });
        }
        Ok(())
    });
    assert_eq!(result.expect_err("cancelled").kind(), ErrorKind::Cancelled);
    assert!(waits && started.elapsed() < Duration::from_secs(30));
    assert_eq!(world.snapshot(), before);
}

#[test]
fn any_name_and_a_long_path_do() {
    let world = World::new();
    let mut folder = world.root().join("\u{0628}\u{0631}\u{0627}\u{0645}\u{062c} \u{30b2}\u{30fc}\u{30e0} \u{1f9f5}");
    let length = |folder: &Path| folder.to_str().expect("text").encode_utf16().count();
    while length(&folder) < 200 {
        folder.push("\u{0444}".repeat(15));
    }
    let missing = 229 - length(&folder);
    folder.push("\u{6f22}".repeat(missing));
    assert_eq!(length(&folder), 230);
    let choices = Choices { folder: folder.clone(), ..everything(&world) };
    put(&world, "1.0.0", &choices);
    assert_eq!(shortcut::target(&link(&world.places.start_menu)), Some(folder.join(APP)));
    assert_eq!(detect(&world.places, &version("1.0.0")).folder, folder);
    assert_eq!(current_choices(&world.places, &folder), choices);
    uninstall(&world.places, &folder, false, &OpContext::detached()).expect("removed");
    assert!(!folder.exists());

    let longer = folder.with_file_name("\u{6f22}".repeat(missing + 1));
    let error = choose_folder(&world.places, &longer).expect_err("too long");
    assert!(error.kind() == ErrorKind::NotPossible && error.to_string().contains("too long"), "{error}");
}

#[test]
fn what_stands_in_the_way_is_said_and_stays() {
    let world = World::new();
    let ctx = OpContext::detached();
    let refused = |choices: &Choices, kind: ErrorKind| {
        let before = world.snapshot();
        let error = try_put(&world, "1.0.0", choices, &ctx).expect_err("refused");
        assert_eq!(error.kind(), kind, "{error}");
        assert_eq!(world.snapshot(), before);
    };
    // A file where the folder should be, or one of the folders above it.
    let program = &world.places.program;
    fs::create_dir_all(program.parent().expect("a folder")).expect("made");
    fs::write(program, "mine").expect("written");
    refused(&defaults(&world), ErrorKind::NotPossible);
    fs::remove_file(program).expect("removed");
    let blocked = world.root().join("file");
    fs::write(&blocked, "mine").expect("written");
    let error = try_put(&world, "1.0.0", &Choices { folder: blocked.join("UDM"), ..defaults(&world) }, &ctx);
    error.expect_err("no folder in a file");
    assert_eq!(read(&blocked), "mine");
    // A folder where one of the new files should be.
    fs::create_dir_all(program.join("udm-cli.exe.setup-new")).expect("made");
    refused(&everything(&world), ErrorKind::PermissionDenied);
    fs::remove_dir(program.join("udm-cli.exe.setup-new")).expect("removed");

    // No right to write there.
    let folder = program.parent().expect("a folder");
    let rights = |arguments: &[&str]| {
        let done = command("icacls").arg(folder).args(arguments).output().expect("asked");
        assert!(done.status.success(), "{done:?}");
    };
    rights(&["/deny", "*S-1-1-0:(OI)(CI)(WD,AD)"]);
    let before = world.snapshot();
    let error = try_put(&world, "1.0.0", &defaults(&world), &ctx);
    rights(&["/remove:d", "*S-1-1-0"]);
    assert_eq!(error.expect_err("not allowed").kind(), ErrorKind::PermissionDenied);
    assert_eq!(world.snapshot(), before);
    put(&world, "1.0.0", &defaults(&world));
}

#[test]
fn files_made_read_only_and_missing_ones_are_repaired() {
    let world = World::new();
    put(&world, "1.0.0", &everything(&world));
    let folder = &world.places.program;
    for name in [APP, HELPERS[0]] {
        udm_platform::set_read_only(&folder.join(name), true).expect("changed");
    }
    fs::remove_file(folder.join(HELPERS[1])).expect("removed");
    put(&world, "2.0.0", &everything(&world));
    assert!(read(&folder.join(APP)).contains("app 2.0.0"));
    assert_eq!(names(folder), ["udm-cli.exe", "udm-updater.exe", "udm.exe"]);

    // A virus scanner took the app itself: the next setup goes to the same place.
    let elsewhere = world.root().join("Tools");
    put(&world, "2.0.0", &Choices { folder: elsewhere.clone(), ..everything(&world) });
    fs::remove_file(elsewhere.join(APP)).expect("removed");
    let found = detect(&world.places, &version("2.0.0"));
    assert_eq!((found.state, &found.folder), (State::Unknown, folder), "an older one is still in the first folder");
    uninstall(&world.places, folder, false, &OpContext::detached()).expect("removed");
    let found = detect(&world.places, &version("2.0.0"));
    assert_eq!((found.state, &found.folder), (State::Missing, &elsewhere));
    let choices = current_choices(&world.places, &elsewhere);
    assert_eq!(choices, Choices { folder: elsewhere, ..everything(&world) });
    put(&world, "2.0.0", &choices);
}

#[test]
fn only_names_of_ours_make_a_folder_one_of_ours() {
    let world = World::new();
    let folder = world.root().join("Mine");
    fs::create_dir(&folder).expect("made");
    fs::write(folder.join("udm.exe.setup-new"), "cut off").expect("written");
    assert_eq!(choose_folder(&world.places, &folder).expect("ours"), folder);
    fs::write(folder.join("photos.setup-old"), "mine").expect("written");
    assert_eq!(choose_folder(&world.places, &folder).expect("not ours"), folder.join("UDM"));

    // The programs must not lie in the folder that goes with the data.
    let local = world.places.data[1].parent().expect("a folder").to_owned();
    fs::create_dir_all(&local).expect("made");
    fs::write(local.join("other.txt"), "x").expect("written");
    for picked in [local, world.places.data[1].clone(), world.places.data[0].join("inside")] {
        assert_eq!(choose_folder(&world.places, &picked).expect_err("data").kind(), ErrorKind::NotPossible);
    }
}

#[test]
fn silent_setup_waits_a_while_and_says_how_it_went() {
    let world = World::new();
    let ctx = OpContext::detached();
    let run = |tag: &str, patience| {
        let file = world.setup_file(tag);
        silent_install(&world.places, &file, &version(tag), patience, &ctx)
    };
    assert_eq!(run("1.0.0", Duration::ZERO), Exit::Done);
    assert_eq!(current_choices(&world.places, &world.places.program), defaults(&world));

    let open = hold(&world.places.program.join(APP));
    assert_eq!(run("1.1.0", Duration::from_millis(100)), Exit::StillOpen);
    assert_eq!(value(&world, UNINSTALL, "DisplayVersion").as_deref(), Some("1.0.0"));
    let closing = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(700));
        drop(open);
    });
    assert_eq!(run("1.1.0", Duration::from_secs(30)), Exit::Done, "goes on by itself");
    closing.join().expect("closed");

    assert_eq!(run("0.9.0", Duration::ZERO), Exit::Newer);
    assert_eq!(value(&world, UNINSTALL, "DisplayVersion").as_deref(), Some("1.1.0"));

    let damaged = world.setup_file("3.0.0");
    let mut bytes = fs::read(&damaged).expect("readable");
    bytes.truncate(bytes.len() - 9);
    fs::write(&damaged, bytes).expect("cut");
    let before = world.snapshot();
    let exit = silent_install(&world.places, &damaged, &version("3.0.0"), Duration::ZERO, &ctx);
    assert_eq!(exit, Exit::Damaged);
    assert_eq!(world.snapshot(), before);
}

#[test]
fn silent_setup_keeps_what_was_chosen_before() {
    let world = World::new();
    put(&world, "1.0.0", &everything(&world));
    let file = world.setup_file("2.0.0");
    let exit = silent_install(&world.places, &file, &version("2.0.0"), Duration::ZERO, &OpContext::detached());
    assert_eq!(exit, Exit::Done);
    assert_eq!(current_choices(&world.places, &world.places.program), everything(&world));
}

fn with_data(world: &World) {
    for data in &world.places.data {
        fs::create_dir_all(data.join("versions")).expect("made");
        fs::write(data.join("versions").join("kept"), "kept").expect("written");
    }
}

#[test]
fn uninstalling_removes_what_was_installed_by_name() {
    let world = World::new();
    put(&world, "1.0.0", &everything(&world));
    with_data(&world);
    let folder = world.places.program.clone();
    fs::write(folder.join("mine.txt"), "mine").expect("written");
    fs::write(folder.join("uninstall.exe"), "of an older setup").expect("written");
    let work = folder.with_file_name("UDM.update");
    fs::create_dir_all(work.join("backup")).expect("made");

    uninstall(&world.places, &folder, false, &OpContext::detached()).expect("removed");
    let left: Vec<_> = fs::read_dir(&folder).expect("kept").map(|e| e.expect("entry").file_name()).collect();
    assert_eq!(left, ["mine.txt"]);
    assert!(!work.exists());
    assert!(!link(&world.places.start_menu).exists() && !link(&world.places.desktop).exists());
    assert_eq!(value(&world, RUN, "UDM"), None);
    for name in [".udmpatch", "UDM.Patch", ".udmlist", "UDM.FileList", ".udmaddon", "UDM.Addon"] {
        assert!(!registry::exists(&world.places.class_key(name)), "{name}");
    }
    assert!(!registry::exists(&world.places.uninstall_key()));
    for data in &world.places.data {
        assert!(data.join("versions").join("kept").exists());
    }
}

#[test]
fn own_data_goes_only_when_asked_and_an_empty_folder_goes_too() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    with_data(&world);
    uninstall(&world.places, &world.places.program, true, &OpContext::detached()).expect("removed");
    assert!(!world.places.program.exists());
    assert!(world.places.data.iter().all(|data| !data.exists()));
}

#[test]
fn data_on_another_drive_goes_and_what_lies_beside_it_stays() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    let [first, second] = &world.places.data;
    let (alone, shared) = (world.root().join("D-alone"), world.root().join("D-shared"));
    for (data, real) in [(first, &alone), (second, &shared)] {
        fs::create_dir_all(real.join("history").join("kept")).expect("made");
        fs::write(real.join("udm.db"), "ours").expect("written");
        fs::create_dir_all(data.parent().expect("a folder")).expect("made");
        junction(data, real);
    }
    fs::create_dir(shared.join("Photos")).expect("made");
    fs::write(shared.join("Photos").join("one.jpg"), "mine").expect("written");
    // A link in the data leads to a folder of the user.
    junction(&alone.join("history").join("link"), &shared.join("Photos"));

    remove(&world, true).expect("removed");
    assert!(!first.exists() && names(&alone).is_empty());
    assert_eq!(names(&shared), ["Photos"]);
    assert_eq!(names(&shared.join("Photos")), ["one.jpg"]);
}

#[test]
fn data_that_is_in_use_is_not_half_deleted() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    with_data(&world);
    let lock = fs::File::create(world.places.data[0].join("udm.lock")).expect("made");
    lock.try_lock().expect("locked, as by a UDM from another folder");
    let before = world.snapshot();
    assert_eq!(busy(&world.places, &world.places.program, true), Some(Busy::Open));
    assert_eq!(remove(&world, true).expect_err("in use").kind(), ErrorKind::Busy);
    assert_eq!(world.snapshot(), before);
    drop(lock);

    // Another program has one of the files: it stops, and goes on the next time.
    let kept = world.places.data[1].join("versions").join("kept");
    let open = OpenOptions::new().read(true).share_mode(0).open(&kept).expect("held");
    remove(&world, true).expect_err("held");
    assert!(world.places.program.join(APP).is_file() && registry::exists(&world.places.uninstall_key()));
    drop(open);
    remove(&world, true).expect("removed");
    assert!(world.places.data.iter().all(|data| !data.exists()));
    assert!(!world.places.program.exists() && !registry::exists(&world.places.uninstall_key()));
}

#[test]
fn an_uninstall_that_was_cut_off_can_be_done_again() {
    for at in 1.. {
        let world = World::new();
        put(&world, "1.0.0", &everything(&world));
        with_data(&world);
        fs::write(world.places.program.join("mine.txt"), "mine").expect("written");
        let folder = &world.places.program;
        let mut steps = 0;
        let cut = catch_unwind(AssertUnwindSafe(|| {
            uninstall_with(&world.places, folder, true, &OpContext::detached(), &mut |_| {
                steps += 1;
                if steps == at { resume_unwind(Box::new(())) } else { Ok(()) }
            })
        }));
        if cut.is_err() {
            // As long as Windows lists it, it can be uninstalled from there.
            assert!(folder.join(APP).is_file() || steps == 6);
            remove(&world, true).expect("goes on");
        }
        assert_eq!(names(folder), ["mine.txt"]);
        assert!(world.places.data.iter().all(|data| !data.exists()));
        for key in [world.places.uninstall_key(), world.places.class_key("UDM.Patch")] {
            assert!(!registry::exists(&key), "{key}");
        }
        assert_eq!(value(&world, RUN, "UDM"), None);
        assert_eq!(remove(&world, false).expect_err("nothing left").kind(), ErrorKind::NotFound);
        if cut.is_ok() {
            assert_eq!(steps, 6);
            break;
        }
    }
}

#[test]
fn folders_that_only_look_like_ours_stay() {
    let world = World::new();
    let folder = world.root().join("Tools");
    put(&world, "1.0.0", &Choices { folder: folder.clone(), ..defaults(&world) });
    // Beside it, where the updater works, lies something of the user.
    let beside = world.root().join("Tools.update");
    fs::create_dir_all(beside.join("backup")).expect("made");
    fs::write(beside.join("journal.json"), "ours").expect("written");
    fs::write(beside.join("notes.txt"), "mine").expect("written");
    uninstall(&world.places, &folder, false, &OpContext::detached()).expect("removed");
    assert_eq!(names(&beside), ["notes.txt"]);
    assert!(!folder.exists());

    // The installation folder is a link to a folder with other things in it.
    let real = world.root().join("Real");
    fs::create_dir(&real).expect("made");
    junction(&folder, &real);
    put(&world, "1.0.0", &Choices { folder: folder.clone(), ..defaults(&world) });
    fs::write(real.join("mine.txt"), "mine").expect("written");
    uninstall(&world.places, &folder, true, &OpContext::detached()).expect("removed");
    assert_eq!(names(&real), ["mine.txt"]);
    assert!(folder.exists(), "the link is the user's");

    // Copies that earlier uninstalls left in the temporary folder.
    let temp = &world.places.temp;
    for name in ["udm-uninstall-1", "udm-uninstall-notes", "other"] {
        fs::create_dir_all(temp.join(name)).expect("made");
        fs::write(temp.join(name).join(APP), "a copy").expect("written");
    }
    fs::write(temp.join("udm-uninstall-notes").join("mine.txt"), "mine").expect("written");
    let nothing = crate::continue_from_temp(&world.places, &world.root().join("missing.exe"), &[]);
    nothing.expect_err("there is no such program");
    assert_eq!(names(temp), ["other", "udm-uninstall-notes"]);
    assert_eq!(names(&temp.join("udm-uninstall-notes")), ["mine.txt"]);
}

#[test]
fn a_build_for_tests_asks_for_places() {
    // Also this one, which would otherwise find the real ones.
    let error = Places::current().expect_err("nothing stands in for this computer");
    assert_eq!(error.kind(), ErrorKind::NotPossible);
}

#[test]
fn entries_of_another_installation_stay() {
    let world = World::new();
    put(&world, "1.0.0", &everything(&world));
    let first = world.places.program.clone();
    let second = world.root().join("Second");
    put(&world, "1.0.0", &Choices { folder: second.clone(), ..everything(&world) });
    uninstall(&world.places, &first, false, &OpContext::detached()).expect("removed");
    let app = second.join(APP);
    assert_eq!(shortcut::target(&link(&world.places.start_menu)), Some(app.clone()));
    assert_eq!(value(&world, RUN, "UDM"), Some(format!("\"{}\" --background", app.display())));
    assert_eq!(value(&world, UNINSTALL, "InstallLocation").as_deref(), second.to_str());
    assert_eq!(value(&world, r"Classes\.udmpatch", "").as_deref(), Some("UDM.Patch"));
}

#[test]
fn a_file_type_taken_over_by_another_program_stays_with_it() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    registry::write(&world.places.class_key(".udmpatch"), "", &"Other.Patch".into()).expect("written");
    uninstall(&world.places, &world.places.program, false, &OpContext::detached()).expect("removed");
    assert_eq!(value(&world, r"Classes\.udmpatch", "").as_deref(), Some("Other.Patch"));
}

#[test]
fn a_folder_without_udm_is_not_emptied() {
    let world = World::new();
    let folder = world.root().join("not-udm");
    fs::create_dir(&folder).expect("made");
    fs::write(folder.join(HELPERS[0]), "somebody's").expect("written");
    let error = uninstall(&world.places, &folder, false, &OpContext::detached()).expect_err("refused");
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert!(folder.join(HELPERS[0]).exists());
    let exit = silent_uninstall(&world.places, &folder, true, Duration::ZERO, &OpContext::detached());
    assert_eq!(exit, Exit::BadFolder);
}

#[test]
fn silent_uninstall_keeps_the_data_unless_told() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    with_data(&world);
    let open = hold(&world.places.program.join(APP));
    let ctx = OpContext::detached();
    let exit = silent_uninstall(&world.places, &world.places.program, false, Duration::from_millis(100), &ctx);
    assert_eq!(exit, Exit::StillOpen);
    drop(open);
    assert_eq!(silent_uninstall(&world.places, &world.places.program, false, Duration::ZERO, &ctx), Exit::Done);
    assert!(!world.places.program.exists());
    assert!(world.places.data.iter().all(|data| data.exists()));
    put(&world, "1.0.0", &defaults(&world));
    assert_eq!(silent_uninstall(&world.places, &world.places.program, true, Duration::ZERO, &ctx), Exit::Done);
    assert!(world.places.data.iter().all(|data| !data.exists()));
}

#[test]
fn an_installation_that_updated_itself_tells_windows() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    let folder = world.places.program.clone();
    note_version(&world.places, &world.root().join("portable"), &version("9.0.0"));
    assert_eq!(value(&world, UNINSTALL, "DisplayVersion").as_deref(), Some("1.0.0"));
    note_version(&world.places, &folder, &version("1.3.0"));
    assert_eq!(value(&world, UNINSTALL, "DisplayVersion").as_deref(), Some("1.3.0"));
    assert_eq!(detect(&world.places, &version("1.2.0")).state, State::Newer);
}
