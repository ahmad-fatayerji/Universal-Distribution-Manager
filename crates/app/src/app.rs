//! Application start and the two things every view needs: the backend and the
//! store.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use futures::future::{Either, select};
use gpui_kit::component::TitleBar;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, Global, Task, WindowBounds, WindowOptions, px, size,
};
use udm_api::{Backend, Error, Settings};
use udm_engine::AppStart;

use crate::backend::{Data, Lifecycle, Opened, Opener};
use crate::cli::{BACKGROUND_VARIABLE, Cli, DATA_VARIABLE};
use crate::desktop::{self, TrayEvent, behaviour};
use crate::instance::{self, Listener, PipeInstances, Request, Startup};
use crate::shell::session::{self, Session};
use crate::shell::{Ready, Shell, Start, StartupScreen};
use crate::store::AppStore;
use crate::system;

const SAMPLE_DOCUMENTS: &str = r"D:\Documents";

const DEFAULT_SIZE: (f32, f32) = (1120.0, 740.0);
const MINIMUM_SIZE: (f32, f32) = (760.0, 560.0);
/// Requests of other starts that may wait; more are dropped.
const WAITING_REQUESTS: usize = 8;

struct Services {
    backend: Arc<dyn Backend>,
    store: Entity<AppStore>,
    documents: Option<PathBuf>,
}

impl Global for Services {}

/// The engine. Call it only from a background task; see [`crate::store::run`].
pub fn backend(cx: &App) -> Arc<dyn Backend> {
    cx.global::<Services>().backend.clone()
}

/// The data the app keeps up to date.
pub fn store(cx: &App) -> Entity<AppStore> {
    cx.global::<Services>().store.clone()
}

/// The user's documents, as a place for files. Invented with sample data, like
/// every other folder there.
pub fn documents(cx: &App) -> Option<PathBuf> {
    cx.global::<Services>().documents.clone()
}

/// What any window needs, also one without data.
pub fn init_ui(cx: &mut App) {
    gpui_kit::init(cx);
    crate::theme::init(cx);
    crate::ui::init(cx);
}

/// What the app's windows need beyond [`init_ui`].
fn init_services(backend: Arc<dyn Backend>, settings: Option<Settings>, documents: Option<PathBuf>, cx: &mut App) {
    crate::nav::init(cx);
    let store = cx.new(|cx| AppStore::new(backend.clone(), settings, cx));
    cx.set_global(Services { backend, store, documents });
}

/// Everything the windows need, for tests.
#[cfg(test)]
pub fn init(backend: Arc<dyn Backend>, settings: Option<Settings>, cx: &mut App) {
    init_ui(cx);
    init_services(backend, settings, Some(SAMPLE_DOCUMENTS.into()), cx);
}

/// How long the first window waits for the settings.
const SETTINGS_PATIENCE: Duration = Duration::from_millis(300);

/// Reads the requests of other starts on a thread of their own.
fn listen(mut listener: Box<dyn Listener>, mut requests: mpsc::Sender<Request>) {
    std::thread::spawn(move || {
        let app = requests.clone();
        while let Some(request) = instance::next_request(listener.as_mut(), &|| !app.is_closed()) {
            // When too many wait already, this one is dropped.
            let _ = requests.try_send(request);
        }
        // The data stays claimed until this process has ended, not only until
        // nobody listens.
        std::mem::forget(listener);
    });
}

/// This start's claim on the data folder.
enum Claim {
    /// It has the folder, or is independent of other starts.
    Settled,
    /// Another start has it and did not answer.
    Refused(Error),
    Wanted,
}

fn claim_data(cli: &Cli) -> Startup {
    match crate::backend::data_folder(cli) {
        Ok(folder) => instance::start(&PipeInstances, &folder, cli.file.as_deref(), cli.background, instance::PATIENCE),
        Err(error) => Startup::Refused(error),
    }
}

/// Opens the data, and claims it before where that is still to be done.
fn opener(cli: Cli, claim: Claim, requests: mpsc::Sender<Request>) -> Opener {
    let claim = Mutex::new(claim);
    Arc::new(move || {
        let mut claim = claim.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match std::mem::replace(&mut *claim, Claim::Wanted) {
            Claim::Settled => {}
            // Told at once, and tried again only when the user asks for it.
            Claim::Refused(error) => return Err(error),
            Claim::Wanted => match claim_data(&cli) {
                Startup::First(listener) => listen(listener, requests.clone()),
                Startup::HandedOver => return Ok(Opened::HandedOver),
                Startup::Refused(error) => return Err(error),
            },
        }
        *claim = Claim::Settled;
        crate::backend::create(&cli).map(Opened::Ready)
    })
}

/// The window of the running app, and what waits for there to be one.
#[derive(Default)]
struct Running {
    /// The app's window, or the start-up screen's.
    window: Option<AnyWindowHandle>,
    shell: Option<Entity<Shell>>,
    /// The latest request that arrived before there was a shell.
    waiting: Option<Request>,
    /// Takes in the requests of other starts. Dropped when the app closes, so that
    /// they stop handing over what nobody would open.
    receiving: Option<Task<()>>,
    /// The engine, once it is open: it is owed an end.
    lifecycle: Option<Arc<Lifecycle>>,
    /// Hands what is asked through the tray to the window. Dropped with it.
    tray: Option<Task<()>>,
    /// The window was in the tray when it was closed, and the app comes back the
    /// same way if an update restarts it.
    was_hidden: bool,
}

type Main = Rc<RefCell<Running>>;

/// Hands a request to the app's window, or keeps it until there is one.
fn deliver(main: &Main, request: Request, cx: &mut App) {
    let (window, shell) = {
        let main = main.borrow();
        (main.window, main.shell.clone())
    };
    if let (Some(window), Some(shell)) = (window, shell) {
        let _ = window.update(cx, |_, window, cx| {
            shell.update(cx, |shell, cx| shell.receive(request, window, cx));
        });
        return;
    }
    // Still opening, or on the start-up screen.
    if let Some(window) = window {
        let _ = window.update(cx, |_, window, _| window.activate_window());
    }
    let mut main = main.borrow_mut();
    if request != Request::Show || main.waiting.is_none() {
        main.waiting = Some(request);
    }
}

pub fn run(mut cli: Cli) {
    // Made absolute here: the running instance was started somewhere else.
    let absolute = |path: std::path::PathBuf| std::path::absolute(&path).unwrap_or(path);
    cli.file = cli.file.map(absolute);
    cli.data = cli.data.or_else(|| crate::cli::data_from(std::env::var_os(DATA_VARIABLE), cli.demo)).map(absolute);
    cli.background |= std::env::var_os(BACKGROUND_VARIABLE).is_some();
    // Meant for this start alone, and not for what is started from here.
    // SAFETY: nothing else runs yet that could read the environment.
    unsafe { std::env::remove_var(BACKGROUND_VARIABLE) };
    let (sender, mut requests) = mpsc::channel(WAITING_REQUESTS);
    let claim = if cli.demo {
        Claim::Settled
    } else {
        // Before anything is shown, so that a second start ends without a trace.
        match claim_data(&cli) {
            Startup::First(listener) => {
                listen(listener, sender.clone());
                Claim::Settled
            }
            Startup::HandedOver => return,
            Startup::Refused(error) => Claim::Refused(error),
        }
    };
    let open = opener(cli.clone(), claim, sender);
    let main = Main::default();
    let ended = main.clone();
    gpui_kit::application().with_assets(crate::ui::Assets).run(move |cx| {
        let closing = main.clone();
        cx.on_window_closed(move |cx, _| {
            if cx.windows().is_empty() {
                closing.borrow_mut().receiving = None;
                cx.quit();
            }
        })
        .detach();
        init_ui(cx);
        let receiver = main.clone();
        let receiving = cx.spawn(async move |cx| {
            while let Some(request) = requests.next().await {
                cx.update(|cx| deliver(&receiver, request, cx));
            }
        });
        main.borrow_mut().receiving = Some(receiving);
        start(cli, open, main, cx);
    });
    let ended = ended.borrow();
    finish(ended.lifecycle.as_deref(), ended.was_hidden);
}

/// After the last window: nothing of the engine keeps running, and what replaces
/// the app's own files gets its turn.
fn finish(lifecycle: Option<&Lifecycle>, quietly: bool) {
    let Some(lifecycle) = lifecycle else { return };
    lifecycle.close();
    if let Some(mut updater) = lifecycle.successor() {
        if quietly {
            updater.env(BACKGROUND_VARIABLE, "1");
        }
        if let Err(error) = updater.spawn() {
            tracing::error!(%error, "the updater could not be started");
        }
    }
}

/// Tells the updater that this version works, once there is a window to show.
fn confirm_started(lifecycle: Arc<Lifecycle>, window: AnyWindowHandle, shell: Entity<Shell>, cx: &mut App) {
    let confirming = lifecycle.clone();
    let confirmed = cx.background_spawn(async move { confirming.confirm_started() });
    cx.spawn(async move |cx| match confirmed.await {
        Ok(AppStart::Normal) => {}
        Ok(AppStart::Updated) => {
            let text = format!("UDM was updated to version {}", env!("CARGO_PKG_VERSION"));
            let _ = window.update(cx, |_, window, cx| {
                shell.update(cx, |shell, cx| shell.report(text.into(), window, cx));
            });
        }
        Ok(AppStart::RolledBack { version }) => {
            let text = format!("Version {version} of UDM did not start, so the previous version is back.");
            let _ = window.update(cx, |_, window, cx| crate::ui::toast_warning(window, cx, text));
        }
        // Half of an update is in place: the updater restores the previous version
        // while the app is closed, and starts it again.
        Ok(AppStart::Repair(updater)) => {
            lifecycle.repair_at_end(updater);
            cx.background_spawn(async move { lifecycle.close() }).await;
            cx.update(|cx| cx.quit());
        }
        Err(error) => tracing::error!(%error, "the updater could not be told that the app works"),
    })
    .detach();
}

/// Opens the data in the background, then the window that fits the outcome.
fn start(cli: Cli, open: Opener, main: Main, cx: &mut App) {
    let attempt = open.clone();
    let opened = cx.background_spawn(async move { (attempt(), system::read()) });
    cx.spawn(async move |cx| {
        let (opened, system) = opened.await;
        cx.update(|cx| {
            // Before any window, so that none changes its colours.
            crate::theme::set_system(system, cx);
            match opened {
                Ok(Opened::Ready(data)) => show_app(cli, data, main, cx).detach(),
                Ok(Opened::HandedOver) => cx.quit(),
                Err(error) => show_startup_screen(cli, error, open, main, cx),
            }
        });
    })
    .detach();
}

fn show_startup_screen(cli: Cli, error: Error, open: Opener, main: Main, cx: &mut App) {
    let (options, theme, text_scale) = (window_options(&cli, cx), cli.theme, cli.text_scale);
    let shown = main.clone();
    // The user has a window now, and whoever tries again wants to see the app.
    let cli = Cli { background: false, ..cli };
    let ready: Ready = Rc::new(move |opened, window, cx| match opened {
        Opened::Ready(data) => {
            let shown = show_app(cli.clone(), data, main.clone(), cx);
            // Only closed once the other window is there, so that the app does not
            // end in between.
            window
                .spawn(cx, async move |cx| {
                    shown.await;
                    let _ = cx.update(|window, _| window.remove_window());
                })
                .detach();
        }
        Opened::HandedOver => cx.quit(),
    });
    let window = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("UDM");
        let mut settings = Settings::default();
        settings.theme = theme.map_or(settings.theme, Into::into);
        settings.text_scale = text_scale.map_or(settings.text_scale, Into::into);
        crate::theme::apply(&settings, Some(window), cx);
        cx.new(|cx| StartupScreen::new(&error, open, ready, window, cx))
    });
    cx.spawn(async move |cx| match window.await {
        Ok((window, _)) => shown.borrow_mut().window = Some(window),
        Err(error) => cx.update(|cx| end_without_window(error, cx)),
    })
    .detach();
}

fn show_app(cli: Cli, data: Data, main: Main, cx: &mut App) -> Task<()> {
    main.borrow_mut().lifecycle.clone_from(&data.lifecycle);
    // Also when Windows shuts down or signs out, which ends the process without
    // coming back to `run`. Waited for here: Windows may end it as soon as this
    // returns. Otherwise the window has gone by now, and the engine is closed.
    let running = main.clone();
    cx.on_app_quit(move |cx| {
        let (window, lifecycle) = {
            let running = running.borrow();
            (running.window, running.lifecycle.clone())
        };
        if let Some(lifecycle) = lifecycle {
            if let Some(window) = window {
                let reason = "Tasks are being stopped safely, so that your folders stay in order.";
                let _ = window.update(cx, |_, window, _| system::hold_shutdown(window, reason));
            }
            lifecycle.close();
        }
        // Takes the icon from the tray, however the app ends. Last: the taskbar may
        // be ending too, and take its time to answer.
        cx.set_global(desktop::Desktop::default());
        async {}
    })
    .detach();
    let source = data.backend.clone();
    // Sample data leaves nothing behind.
    let demo = cli.demo;
    let (events, asked) = mpsc::unbounded();
    let desktop = desktop::real(demo, cli.data.is_some(), events);
    let settings = cx.background_spawn(async move { source.settings().ok() });
    // A small file of our own: waited for however long the engine takes, so that
    // the tabs are never dropped because it is slow.
    let kept = cli.clone();
    let session = cx.background_spawn(async move {
        (!demo).then(|| crate::backend::data_folder(&kept)).and_then(Result::ok).map(|folder| {
            let path = folder.join(session::FILE_NAME);
            let restored = Session::load(&path);
            (path, restored)
        })
    });
    cx.spawn(async move |cx| {
        // Known before the first frame, so that a window never opens in one
        // theme and then turns to another.
        let patience = cx.background_executor().timer(SETTINGS_PATIENCE);
        let settings = match select(settings, patience).await {
            Either::Left((settings, _)) => settings,
            Either::Right(_) => None,
        };
        let session = session.await;
        let window = cx.update(|cx| {
            let mut start = Start::new(&cli, data.is_sample);
            start.lifecycle = data.lifecycle.clone();
            if let Some((path, restored)) = session {
                (start.session, start.restored) = (Some(path), restored);
            }
            let documents = match data.is_sample {
                true => Some(SAMPLE_DOCUMENTS.into()),
                false => directories::UserDirs::new().and_then(|user| Some(user.document_dir()?.to_path_buf())),
            };
            init_services(data.backend, settings, documents, cx);
            // At the sign-in the taskbar may still be on its way.
            let has_tray = desktop.tray.is_there() || desktop.tray.is_awaited();
            start.hidden = behaviour::starts_hidden(cli.background, cli.file.is_some(), has_tray);
            cx.set_global(desktop);
            let mut options = window_options(&cli, cx);
            options.show = !start.hidden;
            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("UDM");
                cx.new(|cx| Shell::new(start, window, cx))
            })
        });
        match window.await {
            Ok((window, shell)) => {
                cx.update(|cx| {
                    follow_system(window, shell.clone(), cx);
                    main.borrow_mut().tray = Some(follow_tray(asked, window, &shell, &main, cx));
                });
                if let Some(lifecycle) = data.lifecycle {
                    cx.update(|cx| confirm_started(lifecycle, window, shell.clone(), cx));
                }
                let waiting = {
                    let mut main = main.borrow_mut();
                    (main.window, main.shell) = (Some(window), Some(shell));
                    main.waiting.take()
                };
                if let Some(request) = waiting {
                    cx.update(|cx| deliver(&main, request, cx));
                }
            }
            Err(error) => cx.update(|cx| end_without_window(error, cx)),
        }
    })
}

/// Hands what is asked through the tray to the window, and keeps how the window
/// was last, for [`finish`]. Other starts are not received any more once it is on
/// its way out: they wait until the data is free and take over.
fn follow_tray(
    mut asked: mpsc::UnboundedReceiver<TrayEvent>,
    window: AnyWindowHandle,
    shell: &Entity<Shell>,
    main: &Main,
    cx: &mut App,
) -> Task<()> {
    let kept = Rc::downgrade(main);
    cx.observe(shell, move |shell, cx| {
        if let Some(main) = kept.upgrade() {
            let (shell, mut main) = (shell.read(cx), main.borrow_mut());
            main.was_hidden = shell.is_hidden();
            if shell.is_closing() {
                main.receiving = None;
            }
        }
    })
    .detach();
    main.borrow_mut().was_hidden = shell.read(cx).is_hidden();
    let shell = shell.downgrade();
    cx.spawn(async move |cx| {
        while let Some(event) = asked.next().await {
            let handled = cx.update(|cx| {
                window.update(cx, |_, window, cx| shell.update(cx, |shell, cx| shell.tray_event(event, window, cx)))
            });
            if handled.is_err() {
                break;
            }
        }
    })
}

/// Takes over the accent colour and the animation setting when Windows says
/// they changed, and looks again whenever the window becomes the active one: a
/// change of the animation setting alone is not told. Until the window is gone.
fn follow_system(window: AnyWindowHandle, shell: Entity<Shell>, cx: &mut App) {
    let (mut changes, mut changed) = mpsc::channel(1);
    let mut looked = changes.clone();
    let _ = window.update(cx, |_, window, cx| {
        shell.update(cx, |_, cx| {
            cx.observe_window_activation(window, move |_, window, _| {
                if window.is_window_active() {
                    // Full means that it is about to look anyway.
                    let _ = looked.try_send(());
                }
            })
            .detach();
        })
    });
    system::watch(move || !changes.is_closed() && !matches!(changes.try_send(()), Err(e) if e.is_disconnected()));
    cx.spawn(async move |cx| {
        while changed.next().await.is_some() {
            let now = cx.background_spawn(async { system::read() }).await;
            let applied = cx.update(|cx| {
                let changed = crate::theme::set_system(now, cx);
                window.update(cx, |_, window, cx| {
                    if changed {
                        shell.update(cx, |shell, cx| shell.apply_appearance(window, cx));
                    }
                })
            });
            if applied.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// Without a window there is nothing to run, and nobody could end it.
fn end_without_window(error: impl std::fmt::Display, cx: &mut App) {
    eprintln!("the window could not be opened: {error}");
    tracing::error!(%error, "the window could not be opened");
    cx.quit();
}

fn window_options(cli: &Cli, cx: &mut App) -> WindowOptions {
    let (width, height) = cli.size.unwrap_or(DEFAULT_SIZE);
    let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(MINIMUM_SIZE.0), px(MINIMUM_SIZE.1))),
        focus: !cli.background && !cli.no_focus,
        ..TitleBar::window_options()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext};
    use udm_api::WhenClosed;
    use udm_engine::testing::TestEngine;

    use super::*;

    /// What another start would open now would go with the window.
    #[gpui_kit::test]
    async fn an_app_on_its_way_out_receives_no_other_start(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let t = TestEngine::new();
        let start = Start { lifecycle: Some(Arc::new(Lifecycle::new(t.engine.clone(), None))), ..Start::default() };
        let app = crate::testing::App::over(cx, t.engine.clone(), start, 1120.0, 740.0).await;
        let main = Main::default();
        let (_events, asked) = mpsc::unbounded();
        let _tray = cx.update(|cx| {
            main.borrow_mut().receiving = Some(cx.spawn(async |_| std::future::pending().await));
            follow_tray(asked, app.window, &app.shell, &main, cx)
        });
        let close = |cx: &mut TestAppContext| {
            VisualTestContext::from_window(app.window, cx).simulate_close();
            cx.run_until_parked();
        };
        close(cx);
        assert!(main.borrow().receiving.is_some() && main.borrow().was_hidden, "in the tray it goes on");
        app.act(cx, |_, cx| {
            store(cx).update(cx, |store, cx| store.change_settings(|kept| kept.when_closed = WhenClosed::Quit, cx));
        });
        assert_eq!(app.backend.settings().expect("settings").when_closed, WhenClosed::Quit);
        close(cx);
        assert!(main.borrow().receiving.is_none());
    }
}
