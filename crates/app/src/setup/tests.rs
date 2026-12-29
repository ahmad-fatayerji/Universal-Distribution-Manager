//! The window through its views, on a computer of each test's own.

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, MouseButton, Pixels, Point, TestAppContext, WindowBounds,
    WindowOptions, px, size,
};
use semver::Version;
use udm_setup::Order;
use udm_setup::testing::World;

use super::view::{Setup, Start, View};
use super::{Arguments, parse, version};
use crate::system::System;

struct Stage {
    window: AnyWindowHandle,
    setup: Entity<Setup>,
}

impl Stage {
    async fn open(cx: &mut TestAppContext, start: Start) -> Self {
        Self::open_in(cx, start, super::HEIGHT).await
    }

    async fn open_in(cx: &mut TestAppContext, start: Start, height: f32) -> Self {
        // Waking and sleeping threads of the file system are real ones.
        cx.executor().allow_parking();
        let opened = cx.update(|cx| {
            crate::app::init_ui(cx);
            crate::theme::set_system(System { reduce_motion: true, ..System::default() }, cx);
            crate::theme::apply(&Default::default(), None, cx);
            let bounds = Bounds::new(Point::default(), size(px(super::WIDTH), px(height)));
            let options =
                WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..WindowOptions::default() };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Setup::new(start, Default::default(), window, cx))
            })
        });
        let (window, setup) = opened.await.expect("a test window opens");
        let stage = Self { window, setup };
        stage.settle(cx);
        stage
    }

    fn settle(&self, cx: &mut TestAppContext) {
        for _ in 0..4 {
            let _ = cx.update_window(self.window, |_, window, cx| window.render_frame(cx));
            cx.run_until_parked();
        }
    }

    fn wait(&self, cx: &mut TestAppContext, time: Duration) {
        cx.executor().advance_clock(time);
        self.settle(cx);
    }

    fn click(&self, cx: &mut TestAppContext, label: &str) {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            let element = window.find_all_by_label(label).pop();
            let position = element.unwrap_or_else(|| panic!("nothing is called {label:?}")).bounds().center();
            window.pointer_down(position, MouseButton::Left, cx);
            window.pointer_up(position, MouseButton::Left, cx);
        })
        .expect("the window is open");
        self.settle(cx);
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.window, |_, window, cx| window.press(key, cx)).expect("the window is open");
        self.settle(cx);
    }

    /// Whether the text or button is there.
    fn shows(&self, cx: &mut TestAppContext, label: &str) -> bool {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            !window.find_all_by_label(label).is_empty()
        })
        .expect("the window is open")
    }

    fn bounds(&self, cx: &mut TestAppContext, label: &str) -> Bounds<Pixels> {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            let element = window.find_all_by_label(label).pop();
            element.unwrap_or_else(|| panic!("nothing is called {label:?}")).bounds()
        })
        .expect("the window is open")
    }

    fn view(&self, cx: &mut TestAppContext) -> View {
        cx.read(|cx| self.setup.read(cx).view())
    }
}

fn setup_of(world: &World, tag: &str) -> Start {
    let version = Version::parse(tag).expect("a version");
    Start::setup(Ok(world.places.clone()), Ok(world.package(tag)), version)
}

fn installed(world: &World, tag: &str) {
    let version = Version::parse(tag).expect("a version");
    let choices = udm_setup::current_choices(&world.places, &world.places.program);
    let (places, package) = (&world.places, &world.package(tag));
    let order = Order { places, package, version: &version, choices: &choices, not_before: None };
    udm_setup::install(&order, &udm_core::OpContext::detached()).expect("installed");
}

#[gpui_kit::test]
async fn a_first_installation_from_start_to_end(cx: &mut TestAppContext) {
    let world = World::new();
    let stage = Stage::open(cx, setup_of(&world, "1.0.0")).await;
    assert_eq!(stage.view(cx), View::Ready);
    stage.click(cx, "Options");
    assert_eq!(stage.view(cx), View::Options);
    stage.press(cx, "escape");
    assert_eq!(stage.view(cx), View::Ready);
    stage.click(cx, "Options");
    stage.click(cx, "Icon on the desktop");
    stage.click(cx, "Install");
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Done);
    assert!(world.places.program.join(udm_setup::APP).is_file());
    assert!(world.places.desktop.join("UDM.lnk").is_file());
}

#[gpui_kit::test]
async fn on_a_low_screen_the_logo_gives_way_and_not_the_words(cx: &mut TestAppContext) {
    let world = World::new();
    let mut gaps = Vec::new();
    for height in [super::HEIGHT, 560.0, 512.0] {
        let stage = Stage::open_in(cx, setup_of(&world, "1.0.0"), height).await;
        let words = stage.bounds(cx, "Updates large folders with small patches. Nothing to sign up for.");
        gaps.push(stage.bounds(cx, "Install").top() - words.bottom());
        assert!(stage.bounds(cx, "Options").bottom() <= px(height), "{height}");
    }
    assert!(gaps[0] > px(20.0) && gaps.iter().all(|gap| *gap == gaps[0]), "{gaps:?}");
}

#[gpui_kit::test]
async fn the_keyboard_alone_installs(cx: &mut TestAppContext) {
    let world = World::new();
    let stage = Stage::open(cx, setup_of(&world, "1.0.0")).await;
    // The main button has the focus, and Tab goes on to the next one.
    stage.press(cx, "tab");
    stage.press(cx, "enter");
    assert_eq!(stage.view(cx), View::Options);
    stage.press(cx, "enter");
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Done);
}

#[gpui_kit::test]
async fn an_older_the_same_and_a_newer_one_are_offered_their_own_way(cx: &mut TestAppContext) {
    let world = World::new();
    installed(&world, "1.0.0");
    let update = Stage::open(cx, setup_of(&world, "2.0.0")).await;
    assert_eq!(update.view(cx), View::Update);
    update.click(cx, "Update");
    update.wait(cx, Duration::from_secs(1));
    assert_eq!(update.view(cx), View::Done);

    let same = Stage::open(cx, setup_of(&world, "2.0.0")).await;
    assert_eq!(same.view(cx), View::Same);
    let newer = Stage::open(cx, setup_of(&world, "1.5.0")).await;
    assert_eq!(newer.view(cx), View::Same);
}

#[gpui_kit::test]
async fn it_waits_for_an_open_udm_and_goes_on_by_itself(cx: &mut TestAppContext) {
    let world = World::new();
    installed(&world, "1.0.0");
    let app = world.places.program.join(udm_setup::APP);
    let held = OpenOptions::new().read(true).share_mode(1).open(&app).expect("held");
    let stage = Stage::open(cx, setup_of(&world, "2.0.0")).await;
    stage.click(cx, "Update");
    assert_eq!(stage.view(cx), View::Running);
    assert!(stage.shows(cx, "Quit UDM to go on"));
    stage.click(cx, "Cancel");
    assert_eq!(stage.view(cx), View::Update);
    stage.click(cx, "Update");
    drop(held);
    stage.wait(cx, Duration::from_secs(1));
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Done);
    assert!(String::from_utf8_lossy(&fs::read(app).expect("readable")).contains("app 2.0.0"));
}

/// The lock that the updater and every setup hold while they work.
fn at_work(world: &World) -> fs::File {
    let work = world.places.program.with_file_name("UDM.update");
    fs::create_dir_all(&work).expect("made");
    let lock = OpenOptions::new().write(true).create(true).truncate(false).open(work.join("lock")).expect("opened");
    lock.try_lock().expect("locked");
    lock
}

#[gpui_kit::test]
async fn what_another_setup_did_in_the_meantime_is_not_undone(cx: &mut TestAppContext) {
    let world = World::new();
    installed(&world, "1.0.0");
    let stage = Stage::open(cx, setup_of(&world, "2.0.0")).await;
    let other = at_work(&world);
    stage.click(cx, "Update");
    assert_eq!(stage.view(cx), View::Running);
    assert!(stage.shows(cx, "UDM is being changed"));
    drop(other);
    installed(&world, "3.0.0");
    stage.wait(cx, Duration::from_secs(1));
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Same);
    assert!(stage.shows(cx, "Version 3.0.0 is installed, newer than this setup (2.0.0)."));
    assert!(!stage.shows(cx, "Repair"));

    // The same without having to wait: the window was open all the time.
    let world = World::new();
    installed(&world, "1.0.0");
    let stage = Stage::open(cx, setup_of(&world, "2.0.0")).await;
    installed(&world, "3.0.0");
    stage.click(cx, "Update");
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Same);
    let app = fs::read(world.places.program.join(udm_setup::APP)).expect("readable");
    assert!(String::from_utf8_lossy(&app).contains("app 3.0.0"));
}

#[gpui_kit::test]
async fn cancelling_when_it_is_done_shows_that_it_is_done(cx: &mut TestAppContext) {
    let world = World::new();
    let stage = Stage::open(cx, setup_of(&world, "1.0.0")).await;
    // With motion, so that the seam is still being sewn when the work is over.
    cx.update(|cx| cx.set_reduce_motion(false));
    let started = Instant::now();
    stage.click(cx, "Install");
    assert!(started.elapsed() > Duration::from_secs(1), "until then nothing is in its place");
    assert_eq!(stage.view(cx), View::Work);
    assert!(world.places.program.join(udm_setup::APP).is_file());
    stage.click(cx, "Cancel");
    assert_eq!(stage.view(cx), View::Done);
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Done);
}

#[gpui_kit::test]
async fn what_is_uninstalled_already_is_not_there_any_more(cx: &mut TestAppContext) {
    let world = World::new();
    installed(&world, "1.0.0");
    let folder = world.places.program.clone();
    let start = Start::uninstall(Ok(world.places.clone()), folder.clone(), version());
    let stage = Stage::open(cx, start).await;
    udm_setup::uninstall(&world.places, &folder, false, &udm_core::OpContext::detached()).expect("removed");
    stage.click(cx, "Uninstall");
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Error);
    assert!(stage.shows(cx, "There is no installation of UDM here any more.") && !stage.shows(cx, "Try again"));
}

/// Deleting UDM's data goes by name where a folder may hold other things too, so
/// setup has to know every name.
#[test]
fn setup_knows_everything_that_udm_keeps() {
    use udm_api::Backend as _;

    let t = udm_engine::testing::TestEngine::new();
    let id = t.add(&t.folder("Game", &udm_core::testkit::Tree::new().file("a.bin", vec![1; 5000])));
    t.engine.item(id).expect("an item");
    let mut seen = 0;
    for folder in [&t.config.data_dir, &t.config.cache_dir] {
        for entry in fs::read_dir(folder).expect("readable") {
            let name = entry.expect("readable").file_name().to_string_lossy().into_owned();
            assert!(udm_setup::DATA.contains(&name.as_str()), "setup does not know {name}");
            seen += 1;
        }
    }
    assert!(seen > 3, "{seen}");
    assert!(udm_setup::DATA.contains(&crate::shell::session::FILE_NAME));
}

#[gpui_kit::test]
async fn a_failure_says_so_and_can_be_tried_again(cx: &mut TestAppContext) {
    let world = World::new();
    let stage = Stage::open(cx, setup_of(&world, "1.0.0")).await;
    // Something else moved into the folder after the window opened.
    fs::create_dir_all(&world.places.program).expect("made");
    fs::write(world.places.program.join("mine.txt"), "mine").expect("written");
    stage.click(cx, "Install");
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Error);
    fs::remove_file(world.places.program.join("mine.txt")).expect("removed");
    stage.click(cx, "Try again");
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Done);
}

#[gpui_kit::test]
async fn a_folder_of_ones_own_gets_a_udm_folder_in_it(cx: &mut TestAppContext) {
    let world = World::new();
    let stage = Stage::open(cx, setup_of(&world, "1.0.0")).await;
    stage.click(cx, "Options");
    let tools = world.root().join("Tools");
    fs::create_dir_all(tools.join("UDM")).expect("made");
    fs::write(tools.join("mine.txt"), "mine").expect("written");
    fs::write(tools.join("UDM").join("mine.txt"), "mine").expect("written");
    let folder = |cx: &mut TestAppContext| cx.read(|cx| stage.setup.read(cx).choices().folder.clone());
    cx.update(|cx| stage.setup.update(cx, |setup, cx| setup.picked(&tools, cx)));
    stage.settle(cx);
    assert_eq!(folder(cx), world.places.program, "a folder in use is not taken");
    fs::remove_file(tools.join("UDM").join("mine.txt")).expect("removed");
    cx.update(|cx| stage.setup.update(cx, |setup, cx| setup.picked(&tools, cx)));
    assert_eq!(folder(cx), tools.join("UDM"));
}

#[gpui_kit::test]
async fn a_damaged_download_installs_nothing(cx: &mut TestAppContext) {
    let world = World::new();
    let damaged = udm_core::Error::new(udm_core::ErrorKind::Corrupted, "cut off");
    let start = Start::setup(Ok(world.places.clone()), Err(damaged), version());
    let stage = Stage::open(cx, start).await;
    assert_eq!(stage.view(cx), View::Error);
    assert!(!world.places.program.exists());
}

#[gpui_kit::test]
async fn uninstalling_asks_first_and_keeps_the_data_unless_told(cx: &mut TestAppContext) {
    let world = World::new();
    installed(&world, "1.0.0");
    let data = world.places.data[0].join("settings");
    fs::create_dir_all(&world.places.data[0]).expect("made");
    fs::write(&data, "mine").expect("written");
    let start = Start::uninstall(Ok(world.places.clone()), world.places.program.clone(), version());
    let stage = Stage::open(cx, start).await;
    assert_eq!(stage.view(cx), View::Remove);
    // Enter alone presses Cancel.
    stage.click(cx, "Uninstall");
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Gone);
    assert!(!world.places.program.exists());
    assert!(data.is_file());
}

#[gpui_kit::test]
async fn uninstalling_from_the_setup_can_be_left_again(cx: &mut TestAppContext) {
    let world = World::new();
    installed(&world, "1.0.0");
    let stage = Stage::open(cx, setup_of(&world, "1.0.0")).await;
    stage.click(cx, "Uninstall\u{2026}");
    assert_eq!(stage.view(cx), View::Remove);
    stage.press(cx, "escape");
    assert_eq!(stage.view(cx), View::Same);
    stage.click(cx, "Uninstall\u{2026}");
    stage.press(cx, "enter");
    assert_eq!(stage.view(cx), View::Same, "Enter keeps UDM");
    assert!(world.places.program.join(udm_setup::APP).is_file());
}

#[test]
fn the_command_line_of_a_setup() {
    let of = |arguments: &[&str]| parse(&arguments.iter().map(Into::into).collect::<Vec<_>>());
    assert_eq!(of(&[]), Arguments::default());
    assert_eq!(of(&["/s"]), Arguments { silent: true, ..Arguments::default() });
    assert_eq!(of(&["--uninstall", "/S"]), Arguments { uninstall: true, silent: true, ..Arguments::default() });
    assert!(of(&["--uninstall", "/S", "--delete-data"]).delete_data);
    let copy = of(&["--uninstall", "--from", "D:/x"]);
    assert_eq!(copy, Arguments { uninstall: true, from: Some("D:/x".into()), ..Arguments::default() });
    // A file that is opened is not an order to uninstall.
    assert!(!of(&["D:/--uninstall"]).uninstall);
}
