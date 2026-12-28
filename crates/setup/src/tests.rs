//! The whole of it, on a computer of each test's own.

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use udm_core::{CancelToken, Error, ErrorKind, OpContext};

use crate::install::{Step, install_with};
use crate::testing::World;
use crate::{
    APP, Choices, Exit, HELPERS, State, choose_folder, current_choices, detect, in_use, install, note_version,
    registry, shortcut, silent_install, silent_uninstall, uninstall,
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

fn put(world: &World, tag: &str, choices: &Choices) {
    install(&world.places, &world.package(tag), &version(tag), choices, &OpContext::detached()).expect("installed");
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

/// Held as a running program holds its file: nobody else may write to it.
fn hold(path: &Path) -> fs::File {
    OpenOptions::new().read(true).share_mode(1).open(path).expect("held")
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
    assert_eq!(choose_folder(&pick("new")).expect("absent"), pick("new"));
    fs::create_dir(pick("empty")).expect("made");
    assert_eq!(choose_folder(&pick("empty")).expect("empty"), pick("empty"));
    fs::create_dir(pick("full")).expect("made");
    fs::write(pick("full").join("notes.txt"), "mine").expect("written");
    assert_eq!(choose_folder(&pick("full")).expect("gets its own"), pick("full").join("UDM"));
    fs::write(pick("full").join(APP), "old").expect("written");
    assert_eq!(choose_folder(&pick("full")).expect("an installation"), pick("full"));

    fs::create_dir_all(pick("taken").join("UDM")).expect("made");
    fs::write(pick("taken").join("UDM").join("mine.txt"), "mine").expect("written");
    fs::write(pick("taken").join("other.txt"), "x").expect("written");
    assert_eq!(choose_folder(&pick("taken")).expect_err("in use").kind(), ErrorKind::NotPossible);
    assert!(choose_folder(Path::new("relative")).is_err());

    let before = world.snapshot();
    let choices = Choices { folder: pick("taken"), ..defaults(&world) };
    let refused = install(&world.places, &world.package("1.0.0"), &version("1.0.0"), &choices, &OpContext::detached());
    assert_eq!(refused.expect_err("not empty").kind(), ErrorKind::NotPossible);
    assert_eq!(world.snapshot(), before);
}

/// Installs, ending at step number `at`, and says which step that was.
fn stop_at(world: &World, tag: &str, at: usize, cancel: bool) -> (Option<Step>, Result<(), Error>) {
    let token = CancelToken::new();
    let ctx = OpContext::new(std::sync::Arc::new(|_| {}), token.clone());
    let mut steps = 0;
    let mut stopped = None;
    let package = world.package(tag);
    let result = install_with(&world.places, &package, &version(tag), &everything(world), &ctx, &mut |step| {
        steps += 1;
        if steps != at {
            return Ok(());
        }
        stopped = Some(step);
        if cancel {
            token.cancel();
            return Ok(());
        }
        Err(Error::new(ErrorKind::Io, "made to fail"))
    });
    (stopped, result)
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
    }
    registry::write(&world.places.run_key(), "Other", &"other.exe".into()).expect("written");
    fs::write(link(&world.places.desktop), "not ours").expect("written");
    world
}

#[test]
fn a_failure_at_any_step_leaves_everything_as_it_was() {
    for (earlier, cancel) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut at = 1;
        loop {
            let world = prepared(earlier);
            let before = world.snapshot();
            let (stopped, result) = stop_at(&world, "2.0.0", at, cancel);
            let Some(step) = stopped else {
                result.expect("every step was passed");
                break;
            };
            let kind = if cancel { ErrorKind::Cancelled } else { ErrorKind::Io };
            assert_eq!(result.expect_err("stopped").kind(), kind, "{step:?}");
            let mut after = world.snapshot();
            // The setup file of this attempt is not part of the computer.
            after.retain(|name, _| !name.starts_with("source-"));
            assert_eq!(after, before, "{step:?}, earlier {earlier}, cancel {cancel}");
            at += 1;
        }
        assert!(at > 8, "there are steps to stop at: {at}");
    }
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
fn an_open_program_is_never_touched() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    assert!(!in_use(&world.places.program));
    let open = hold(&world.places.program.join(HELPERS[0]));
    assert!(in_use(&world.places.program));
    let before = world.snapshot();
    let ctx = OpContext::detached();
    let error = install(&world.places, &world.package("2.0.0"), &version("2.0.0"), &defaults(&world), &ctx);
    assert_eq!(error.expect_err("open").kind(), ErrorKind::FileInUse);
    let error = uninstall(&world.places, &world.places.program, true, &ctx);
    assert_eq!(error.expect_err("open").kind(), ErrorKind::FileInUse);
    assert_eq!(world.snapshot(), before);
    drop(open);
    assert!(!in_use(&world.places.program));
}

#[test]
fn an_update_that_is_being_put_in_place_counts_as_open() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    let work = world.places.program.with_file_name("UDM.update");
    fs::create_dir_all(&work).expect("made");
    let lock = OpenOptions::new().write(true).create(true).truncate(false).open(work.join("lock")).expect("opened");
    lock.try_lock().expect("locked");
    assert!(in_use(&world.places.program));
    drop(lock);
    assert!(!in_use(&world.places.program));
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
    let exit = silent_install(&world.places, &damaged, &version("3.0.0"), Duration::ZERO, &ctx);
    assert_eq!(exit, Exit::Damaged);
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
    assert_eq!(silent_uninstall(&world.places, &folder, Duration::ZERO, &OpContext::detached()), Exit::BadFolder);
}

#[test]
fn silent_uninstall_keeps_the_data() {
    let world = World::new();
    put(&world, "1.0.0", &defaults(&world));
    with_data(&world);
    let open = hold(&world.places.program.join(APP));
    let ctx = OpContext::detached();
    let exit = silent_uninstall(&world.places, &world.places.program, Duration::from_millis(100), &ctx);
    assert_eq!(exit, Exit::StillOpen);
    drop(open);
    assert_eq!(silent_uninstall(&world.places, &world.places.program, Duration::ZERO, &ctx), Exit::Done);
    assert!(!world.places.program.exists());
    assert!(world.places.data.iter().all(|data| data.exists()));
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
