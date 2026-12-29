//! For the UI tests: the real shell, mostly over the sample backend with a manual
//! clock, used as a person would, with keys and with clicks on what is on screen.
//! `real_tests.rs` runs the same shell over the engine.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{ElementSnapshot, TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, ExternalPaths, FileDropEvent, MouseButton, PlatformInput, Role,
    ScrollDelta, ScrollEvent, TestAppContext, Window, WindowBounds, WindowOptions, point, px, size,
};
use udm_api::Backend as _;

use crate::cli::DemoState;
use crate::demo::DemoBackend;
use crate::desktop::{Autostart, Desktop, StandInAutostart, StandInTray};
use crate::nav::{Dialog, Place};
use crate::shell::{Shell, Start};
use crate::system::System;

pub struct App<B = DemoBackend> {
    pub window: AnyWindowHandle,
    pub shell: Entity<Shell>,
    pub backend: Arc<B>,
    /// The stand-in for the icon beside the clock.
    pub tray: Rc<StandInTray>,
}

impl App {
    /// Pointer events end at the height of the test screen, 1080 pixels; what lies
    /// below in a taller window is reached with the keyboard.
    pub async fn start(cx: &mut TestAppContext, mode: DemoState, start: Start, width: f32, height: f32) -> Self {
        Self::over(cx, Arc::new(DemoBackend::manual(mode)), start, width, height).await
    }

    /// The full sample world in a window of that height.
    pub async fn open(cx: &mut TestAppContext, height: f32) -> Self {
        Self::start(cx, DemoState::Full, Start::default(), 1120.0, height).await
    }

    /// Lets the sample backend work, then draws what came of it.
    pub fn advance(&self, cx: &mut TestAppContext, seconds: f32) {
        self.backend.advance(seconds);
        cx.run_until_parked();
        self.act(cx, |_, _| ());
    }

    /// The first folder of the sample world.
    pub fn meridian(&self) -> udm_api::CollectionId {
        self.backend.library().expect("sample library")[0].id
    }

    /// A version of it by name.
    pub fn version(&self, title: &str) -> (udm_api::CollectionId, udm_api::BuildId) {
        let item = self.meridian();
        let versions = self.backend.versions(item).expect("sample versions");
        let version = versions.iter().find(|v| v.title() == title).expect("a sample version");
        (item, version.build)
    }
}

impl<B: udm_api::Backend> App<B> {
    pub async fn over(cx: &mut TestAppContext, backend: Arc<B>, start: Start, width: f32, height: f32) -> Self {
        let tray = Rc::<StandInTray>::default();
        let shown = tray.clone();
        cx.update(|cx| {
            crate::app::init(backend.clone(), None, cx);
            let autostart = Some(Arc::new(StandInAutostart::default()) as Arc<dyn Autostart>);
            cx.set_global(Desktop { tray: shown, autostart });
            // Things are where they belong from the first frame on.
            crate::theme::set_system(System { reduce_motion: true, ..System::default() }, cx);
        });
        let opened = cx.update(|cx| {
            let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
            let options =
                WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..WindowOptions::default() };
            gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Shell::new(start, window, cx)))
        });
        let (window, shell) = opened.await.expect("a test window opens");
        cx.run_until_parked();
        let app = Self { window, shell, backend, tray };
        app.act(cx, |_, _| ());
        app
    }

    /// Acts on the window, then lets everything that follows happen.
    pub fn act<T>(&self, cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut gpui_kit::App) -> T) -> T {
        let result = cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                act(window, cx)
            })
            .expect("the window is open");
        cx.run_until_parked();
        cx.update_window(self.window, |_, window, cx| window.render_frame(cx)).expect("the window is open");
        cx.run_until_parked();
        result
    }

    /// The last of that name: a dialog is above the page, and its button is below
    /// what the text says.
    pub fn find(&self, cx: &mut TestAppContext, label: &str) -> Option<ElementSnapshot> {
        self.act(cx, |window, _| window.find_all_by_label(label).pop())
    }

    /// Everything that has words for a screen reader, from the top down.
    pub fn labels(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.act(cx, |window, _| {
            window.elements().iter().filter_map(|element| element.label().map(str::to_string)).collect()
        })
    }

    /// Clicks on the last thing with these words somewhere in its label.
    pub fn click_containing(&self, cx: &mut TestAppContext, words: &str) {
        let label = self.labels(cx).into_iter().rfind(|label| label.contains(words));
        self.click(cx, &label.unwrap_or_else(|| panic!("nothing says {words:?}")));
    }

    /// Like [`Self::find`], but goes through a long list of Activity, which
    /// only draws what is near, from its top.
    pub fn seek(&self, cx: &mut TestAppContext, label: &str) -> Option<ElementSnapshot> {
        let found = self.find(cx, label);
        if found.is_some() || self.has_dialog(cx) || self.place(cx) != Place::Activity {
            return found;
        }
        self.wheel_page(cx, -100_000.0);
        (0..16).find_map(|_| {
            let found = self.find(cx, label);
            if found.is_none() {
                self.wheel_page(cx, 300.0);
            }
            found
        })
    }

    pub fn shows(&self, cx: &mut TestAppContext, label: &str) -> bool {
        self.find(cx, label).is_some()
    }

    pub fn top_of(&self, cx: &mut TestAppContext, label: &str) -> f32 {
        self.find(cx, label).unwrap_or_else(|| panic!("nothing is called {label:?}")).bounds().top().as_f32()
    }

    pub fn is_disabled(&self, cx: &mut TestAppContext, label: &str) -> bool {
        self.find(cx, label).unwrap_or_else(|| panic!("nothing is called {label:?}")).disabled() == Some(true)
    }

    pub fn is_checked(&self, cx: &mut TestAppContext, label: &str) -> bool {
        self.find(cx, label).unwrap_or_else(|| panic!("nothing is called {label:?}")).checked() == Some(true)
    }

    pub fn has_focus(&self, cx: &mut TestAppContext, label: &str) -> bool {
        self.find(cx, label).is_some_and(|element| element.focused() == Some(true))
    }

    pub fn click(&self, cx: &mut TestAppContext, label: &str) {
        let mut element = self.seek(cx, label).unwrap_or_else(|| panic!("nothing is called {label:?}"));
        // What lies outside its scrolled region is scrolled to first.
        for _ in 0..4 {
            if element.visible() || self.has_dialog(cx) {
                break;
            }
            let at = element.bounds().center();
            let event = ScrollEvent {
                position: point(at.x, px(400.0)),
                delta: ScrollDelta::Pixels(point(px(0.0), px(400.0) - at.y)),
                ..ScrollEvent::default()
            };
            self.act(cx, |window, cx| window.dispatch_event(PlatformInput::Scroll(event), cx));
            element = self.seek(cx, label).unwrap_or_else(|| panic!("nothing is called {label:?}"));
        }
        assert!(element.visible(), "{label:?} is on screen, not at {:?}", element.bounds());
        self.act(cx, |window, cx| {
            let position = element.bounds().center();
            window.pointer_down(position, MouseButton::Left, cx);
            window.pointer_up(position, MouseButton::Left, cx);
        });
    }

    pub fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.act(cx, |window, cx| window.press(key, cx));
    }

    pub fn input(&self, cx: &mut TestAppContext, text: &str) {
        self.act(cx, |window, cx| window.input(text, cx));
    }

    /// Drops files onto whatever has that label, as from the Explorer.
    pub fn drop_on(&self, cx: &mut TestAppContext, label: &str, paths: &[&str]) {
        let target = self.seek(cx, label).unwrap_or_else(|| panic!("nothing is called {label:?}"));
        let position = target.bounds().center();
        let paths = ExternalPaths(paths.iter().map(std::path::PathBuf::from).collect());
        for event in [FileDropEvent::Entered { position, paths }, FileDropEvent::Submit { position }] {
            self.act(cx, |window, cx| window.dispatch_event(PlatformInput::FileDrop(event), cx));
        }
    }

    /// Goes there with the keyboard alone.
    pub fn tab_to(&self, cx: &mut TestAppContext, label: &str) {
        let reached = (0..100).any(|_| {
            self.press(cx, "tab");
            self.has_focus(cx, label)
        });
        assert!(reached, "Tab never reaches {label:?}");
    }

    fn wheel_page(&self, cx: &mut TestAppContext, distance: f32) {
        let event = ScrollEvent {
            position: point(px(560.0), px(400.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-distance))),
            ..ScrollEvent::default()
        };
        self.act(cx, |window, cx| window.dispatch_event(PlatformInput::Scroll(event), cx));
    }

    /// The wheel over the middle of the page.
    pub fn scroll_down(&self, cx: &mut TestAppContext, distance: f32) {
        let event = ScrollEvent {
            position: point(px(600.0), px(400.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-distance))),
            ..ScrollEvent::default()
        };
        self.act(cx, |window, cx| window.dispatch_event(PlatformInput::Scroll(event), cx));
    }

    pub fn go(&self, cx: &mut TestAppContext, place: Place) {
        self.act(cx, |window, cx| crate::nav::go(place, window, cx));
    }

    /// What the page shown is.
    pub fn place(&self, cx: &mut TestAppContext) -> Place {
        cx.read(|cx| self.shell.read(cx).place())
    }

    pub fn dialog(&self, cx: &mut TestAppContext, dialog: Dialog) {
        self.act(cx, |window, cx| crate::nav::open_dialog(dialog, window, cx));
    }

    /// What is open now, if anything is.
    pub fn open_dialog(&self, cx: &mut TestAppContext) -> Option<Dialog> {
        self.has_dialog(cx).then(|| cx.read(|cx| self.shell.read(cx).dialog().cloned())).flatten()
    }

    /// Clicks on the window beside whatever is open.
    pub fn click_beside(&self, cx: &mut TestAppContext) {
        self.act(cx, |window, cx| {
            let place = point(px(12.0), window.viewport_size().height - px(12.0));
            window.pointer_down(place, MouseButton::Left, cx);
            window.pointer_up(place, MouseButton::Left, cx);
        });
    }

    pub fn has_dialog(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, window, cx| window.has_active_dialog(cx)).expect("the window is open")
    }

    /// Whether a failure is told where it happened, not only in a toast.
    pub fn tells_failure(&self, cx: &mut TestAppContext) -> bool {
        // Toasts are alerts as well, whatever they say.
        self.act(cx, |window, _| {
            window
                .find_all_by_role(Role::Alert)
                .iter()
                .any(|alert| !format!("{:?}", alert.path()).contains("ToastStack"))
        })
    }

    pub fn toasts(&self, cx: &mut TestAppContext) -> usize {
        cx.update_window(self.window, |_, window, cx| window.notifications(cx).len()).expect("the window is open")
    }
}
