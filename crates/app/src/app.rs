//! Application start and the two things every view needs: the backend and the
//! store.

use std::sync::Arc;
use std::time::Duration;

use futures::future::{Either, select};
use gpui_kit::component::TitleBar;
use gpui_kit::{App, AppContext as _, Bounds, Entity, Global, TaskExt as _, WindowBounds, WindowOptions, px, size};
use udm_api::{Backend, Settings};

use crate::cli::Cli;
use crate::shell::{Shell, Start};
use crate::store::AppStore;

const DEFAULT_SIZE: (f32, f32) = (1120.0, 760.0);
const MINIMUM_SIZE: (f32, f32) = (860.0, 560.0);

struct Services {
    backend: Arc<dyn Backend>,
    store: Entity<AppStore>,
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

/// Everything the windows need, also used by tests.
pub fn init(backend: Arc<dyn Backend>, settings: Option<Settings>, cx: &mut App) {
    gpui_kit::init(cx);
    crate::theme::init(cx);
    crate::nav::init(cx);
    crate::pages::library::init(cx);
    let store = cx.new(|cx| AppStore::new(backend.clone(), settings, cx));
    cx.set_global(Services { backend, store });
}

/// How long the first window waits for the settings.
const SETTINGS_PATIENCE: Duration = Duration::from_millis(300);

pub fn run(cli: Cli) {
    let backend = crate::backend::create(&cli);
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let source = backend.clone();
        let settings = cx.background_spawn(async move { source.settings().ok() });
        cx.spawn(async move |cx| {
            // Known before the first frame, so that a window never opens in one
            // theme and then turns to another.
            let patience = cx.background_executor().timer(SETTINGS_PATIENCE);
            let settings = match select(settings, patience).await {
                Either::Left((settings, _)) => settings,
                Either::Right(_) => None,
            };
            cx.update(|cx| {
                init(backend, settings, cx);
                open_window(&cli, cx);
            });
        })
        .detach();
    });
}

fn open_window(cli: &Cli, cx: &mut App) {
    let (width, height) = cli.size.unwrap_or(DEFAULT_SIZE);
    let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(MINIMUM_SIZE.0), px(MINIMUM_SIZE.1))),
        focus: !cli.background,
        ..TitleBar::window_options()
    };
    let start = Start::from_cli(cli);
    gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("UDM");
        cx.new(|cx| Shell::new(start, window, cx))
    })
    .detach_and_log_err(cx);
    if !cli.background {
        cx.activate(true);
    }
}
