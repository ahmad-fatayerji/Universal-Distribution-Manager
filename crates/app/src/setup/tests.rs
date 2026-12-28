//! The window through its views, on a computer of each test's own.

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::time::Duration;

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, MouseButton, TestAppContext, WindowOptions};
use semver::Version;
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
        // Waking and sleeping threads of the file system are real ones.
        cx.executor().allow_parking();
        let opened = cx.update(|cx| {
            crate::app::init_ui(cx);
            crate::theme::set_system(System { reduce_motion: true, ..System::default() }, cx);
            crate::theme::apply(&Default::default(), None, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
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
    udm_setup::install(&world.places, &world.package(tag), &version, &choices, &udm_core::OpContext::detached())
        .expect("installed");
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
    stage.click(cx, "Cancel");
    assert_eq!(stage.view(cx), View::Update);
    stage.click(cx, "Update");
    drop(held);
    stage.wait(cx, Duration::from_secs(1));
    stage.wait(cx, Duration::from_secs(1));
    assert_eq!(stage.view(cx), View::Done);
    assert!(String::from_utf8_lossy(&fs::read(app).expect("readable")).contains("app 2.0.0"));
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
    assert_eq!(of(&["--uninstall", "/S"]), Arguments { uninstall: true, silent: true, from: None });
    let copy = of(&["--uninstall", "--from", "D:/x"]);
    assert_eq!(copy, Arguments { uninstall: true, silent: false, from: Some("D:/x".into()) });
    // A file that is opened is not an order to uninstall.
    assert!(!of(&["D:/--uninstall"]).uninstall);
}
