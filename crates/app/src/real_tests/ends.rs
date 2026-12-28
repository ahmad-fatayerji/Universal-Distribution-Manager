//! What keeps the app from starting, and what becomes of work when it closes.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Entity};
use udm_api::{ErrorKind, Settings, WhenClosed, WhenMinimized};
use udm_engine::EngineConfig;

use super::*;
use crate::backend::{self, Data, Opened};
use crate::desktop::TrayEvent;
use crate::instance::Request;
use crate::shell::{Ready, StartupScreen};

/// The app with its engine to close, as after a normal start.
pub(super) async fn start(cx: &mut TestAppContext, t: &TestEngine) -> Real {
    cx.executor().allow_parking();
    let start = Start { lifecycle: Some(Arc::new(Lifecycle::new(t.engine.clone(), None))), ..Start::default() };
    App::over(cx, t.engine.clone(), start, 1120.0, 900.0).await
}

pub(super) fn close(app: &Real, cx: &mut TestAppContext) -> bool {
    let closed = VisualTestContext::from_window(app.window, cx).simulate_close();
    cx.run_until_parked();
    closed
}

pub(super) fn is_gone(app: &Real, cx: &mut TestAppContext) -> bool {
    cx.update_window(app.window, |_, _, _| ()).is_err()
}

/// By hand: the usual click draws again, and there is no window to draw then.
pub(super) fn click_and_go(app: &Real, cx: &mut TestAppContext, label: &str) {
    let button = app.find(cx, label).expect("the way on").bounds().center();
    cx.update_window(app.window, |_, window, cx| {
        window.pointer_down(button, MouseButton::Left, cx);
        window.pointer_up(button, MouseButton::Left, cx);
    })
    .expect("still open");
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn closing_the_window_closes_the_engine_first(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let app = start(cx, &t).await;
    set(&app, cx, |settings| settings.when_closed = WhenClosed::Quit);
    assert!(!close(&app, cx), "the window waits for the engine");
    assert!(is_gone(&app, cx), "then it goes");
    // The data is free for the next start.
    drop(Engine::open(t.config.clone()).expect("opens again"));
}

struct Screen {
    window: AnyWindowHandle,
    view: Entity<StartupScreen>,
    opened: Rc<RefCell<Option<Data>>>,
}

/// The start-up screen, if this data cannot be opened.
async fn refused(cx: &mut TestAppContext, config: EngineConfig) -> Screen {
    cx.executor().allow_parking();
    cx.update(crate::app::init_ui);
    let open = move || backend::open(config.clone(), None).map(Opened::Ready);
    let Err(error) = open() else { panic!("it opened") };
    let opened = Rc::<RefCell<Option<Data>>>::default();
    let kept = opened.clone();
    let ready: Ready = Rc::new(move |data, _, _| {
        let Opened::Ready(data) = data else { panic!("no other instance") };
        *kept.borrow_mut() = Some(data);
    });
    let shown = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, move |window, cx| {
            cx.new(|cx| StartupScreen::new(&error, Arc::new(open), ready, window, cx))
        })
    });
    let (window, view) = shown.await.expect("a test window");
    Screen { window, view, opened }
}

impl Screen {
    fn says(&self, cx: &mut TestAppContext) -> (String, String) {
        cx.read(|cx| {
            let failure = self.view.read(cx).failure();
            (failure.title.clone(), failure.advice.clone())
        })
    }

    /// Presses *Try again* and waits for what comes of it.
    fn try_again(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            let button = window.find_by_label("Try again").bounds().center();
            window.pointer_down(button, MouseButton::Left, cx);
            window.pointer_up(button, MouseButton::Left, cx);
        })
        .expect("open");
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
async fn data_that_is_in_use_opens_once_it_is_free(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let folder = t.folder("Game", &v1());
    let id = t.add(&folder);
    let screen = refused(cx, t.config.clone()).await;
    assert_eq!(screen.says(cx).0, "UDM is already running");
    screen.try_again(cx);
    assert!(screen.opened.borrow().is_none());
    t.engine.close();
    screen.try_again(cx);
    let opened = screen.opened.take().expect("it opens now");
    assert!(!opened.is_sample);
    assert_eq!(opened.backend.library().expect("read")[0].id, id);
    opened.lifecycle.expect("the engine is owed an end").close();
}

#[gpui_kit::test]
async fn damaged_data_is_reported_and_left_as_it_is(cx: &mut TestAppContext) {
    // Let go of altogether: the database is whole again as long as its log is there.
    let TestEngine { engine, config, temp: _temp } = TestEngine::new();
    engine.close();
    drop(engine);
    let database = config.data_dir.join("udm.db");
    std::fs::write(&database, b"not a database at all".repeat(500)).expect("written");
    let damaged = std::fs::read(&database).expect("read");
    let screen = refused(cx, config).await;
    let (title, advice) = screen.says(cx);
    assert_eq!(title, udm_api::explain::describe(ErrorKind::Database).0);
    assert!(advice.starts_with("Your folders are not affected."), "{advice}");
    screen.try_again(cx);
    assert!(screen.opened.borrow().is_none());
    assert!(std::fs::read(&database).expect("still there") == damaged, "nothing is thrown away");
}

#[gpui_kit::test]
async fn a_data_folder_that_cannot_be_made_is_reported(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let mut config = t.config.clone();
    // Below a file there can be no folder.
    config.data_dir = t.folder("Taken", &Tree::new().file("file", "x")).join("file").join("data");
    let screen = refused(cx, config).await;
    assert_eq!(screen.says(cx).0, "A file could not be read or written");
}

fn hidden(app: &Real, cx: &mut TestAppContext) -> bool {
    cx.read(|cx| app.shell.read(cx).is_hidden())
}

/// The tray's own way to the window, which is what the icon and its menu send.
fn tray(app: &Real, cx: &mut TestAppContext, event: TrayEvent) {
    let shell = app.shell.clone();
    let _ = cx.update_window(app.window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.tray_event(event, window, cx));
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn closing_goes_to_the_tray_says_so_once_and_quit_closes_the_engine(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let app = start(cx, &t).await;
    for _ in 0..2 {
        assert!(!close(&app, cx) && !is_gone(&app, cx));
        assert!(hidden(&app, cx));
        tray(&app, cx, TrayEvent::Open);
        assert!(!hidden(&app, cx));
    }
    assert_eq!(app.tray.notices.borrow().len(), 1);
    assert!(app.backend.settings().expect("settings").tray_told);
    close(&app, cx);
    tray(&app, cx, TrayEvent::Quit);
    assert!(is_gone(&app, cx));
    drop(Engine::open(t.config.clone()).expect("the data is free again"));
}

#[gpui_kit::test]
async fn closing_quits_where_asked_to_and_where_there_is_no_tray(cx: &mut TestAppContext) {
    for without_tray in [false, true] {
        let t = TestEngine::new();
        let app = start(cx, &t).await;
        match without_tray {
            true => app.tray.gone.set(true),
            false => set(&app, cx, |settings| settings.when_closed = WhenClosed::Quit),
        }
        assert!(!close(&app, cx), "the window waits for the engine");
        assert!(is_gone(&app, cx), "no tray: {without_tray}");
        assert!(app.tray.notices.borrow().is_empty());
    }
}

fn set(app: &Real, cx: &mut TestAppContext, change: impl FnOnce(&mut Settings)) {
    app.act(cx, |_, cx| crate::app::store(cx).update(cx, |store, cx| store.change_settings(change, cx)));
}

#[gpui_kit::test]
async fn a_minimised_window_leaves_the_taskbar_only_if_chosen(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let app = start(cx, &t).await;
    let minimise = |cx: &mut TestAppContext| {
        let shell = app.shell.clone();
        let _ = cx.update_window(app.window, |_, window, cx| {
            shell.update(cx, |shell, cx| shell.was_minimized(window, cx));
        });
        cx.run_until_parked();
    };
    minimise(cx);
    assert!(!hidden(&app, cx));
    set(&app, cx, |settings| settings.when_minimized = WhenMinimized::Tray);
    minimise(cx);
    assert!(hidden(&app, cx));
}

#[gpui_kit::test]
async fn another_start_brings_the_window_up_from_the_tray(cx: &mut TestAppContext) {
    let t = TestEngine::new();
    let folder = t.folder("Game", &v1());
    let app = start(cx, &t).await;
    close(&app, cx);
    let shell = app.shell.clone();
    cx.update_window(app.window, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.receive(Request::Open(folder.clone()), window, cx));
    })
    .expect("still open");
    cx.run_until_parked();
    assert!(!hidden(&app, cx));
    assert!(matches!(app.open_dialog(cx), Some(Dialog::AddFolder { .. })));
}
