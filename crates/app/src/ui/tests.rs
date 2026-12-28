//! The shared pieces, used with the keyboard and the mouse in a window of their
//! own.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyElement, AnyWindowHandle, AppContext as _, Context, Entity, ExternalPaths, FileDropEvent, IntoElement,
    MouseButton, ParentElement as _, PlatformInput, Render, Styled as _, TestAppContext, Window, WindowOptions, div,
};

use super::{Disclosure, DropZone, ErrorNotice, Segmented};
use crate::cli::DemoState;
use crate::demo::DemoBackend;
use crate::system::System;

type Piece = fn(&Entity<Host>, &Host) -> AnyElement;

/// Holds what the piece under test changes.
struct Host {
    piece: Piece,
    chosen: usize,
    open: bool,
    heard: Vec<String>,
}

impl Host {
    fn hear(host: &Entity<Self>, what: impl Into<String>, cx: &mut gpui_kit::App) {
        host.update(cx, |host, cx| {
            host.heard.push(what.into());
            cx.notify();
        });
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child((self.piece)(&cx.entity(), self))
    }
}

struct Stage {
    window: AnyWindowHandle,
    host: Entity<Host>,
}

impl Stage {
    async fn open(cx: &mut TestAppContext, piece: Piece) -> Self {
        let backend = Arc::new(DemoBackend::manual(DemoState::Full));
        let opened = cx.update(|cx| {
            crate::app::init(backend, None, cx);
            crate::theme::set_system(System { reduce_motion: true, ..System::default() }, cx);
            crate::theme::apply(&Default::default(), None, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| {
                cx.new(|_| Host { piece, chosen: 1, open: false, heard: Vec::new() })
            })
        });
        let (window, host) = opened.await.expect("a test window opens");
        let stage = Self { window, host };
        stage.act(cx, |_, _| ());
        stage
    }

    fn act<T>(&self, cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut gpui_kit::App) -> T) -> T {
        let result = cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            act(window, cx)
        });
        cx.run_until_parked();
        cx.update_window(self.window, |_, window, cx| window.render_frame(cx)).expect("the window is open");
        result.expect("the window is open")
    }

    fn press(&self, cx: &mut TestAppContext, keys: &[&str]) {
        for key in keys {
            self.act(cx, |window, cx| window.press(key, cx));
        }
    }

    fn click(&self, cx: &mut TestAppContext, label: &str) {
        self.act(cx, |window, cx| {
            let at = window.find_by_label(label).bounds().center();
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        });
    }

    /// What was heard since the last time.
    fn heard(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.host.update(cx, |host, _| std::mem::take(&mut host.heard))
    }
}

#[gpui_kit::test]
async fn the_arrows_choose_the_neighbour_in_a_segmented_control(cx: &mut TestAppContext) {
    let stage = Stage::open(cx, |host, state| {
        let host = host.clone();
        Segmented::new("size", ["Fast", "Balanced", "Smallest"], state.chosen, move |at, _, cx| {
            host.update(cx, |host, cx| {
                host.chosen = at;
                cx.notify();
            });
        })
        .into_any_element()
    })
    .await;
    let chosen = |cx: &mut TestAppContext| stage.host.read_with(cx, |host, _| host.chosen);
    // One stop for Tab: the second one goes round to it again.
    stage.press(cx, &["tab", "tab", "right", "right"]);
    assert_eq!(chosen(cx), 2);
    stage.press(cx, &["right"]);
    assert_eq!(chosen(cx), 2, "nothing comes after the last");
    // The focus went along.
    stage.press(cx, &["left", "left"]);
    assert_eq!(chosen(cx), 0);
    stage.click(cx, "Balanced");
    assert_eq!(chosen(cx), 1);
    // And it goes to what was clicked.
    stage.press(cx, &["right"]);
    assert_eq!(chosen(cx), 2);
}

#[gpui_kit::test]
async fn a_disclosure_says_whether_it_is_open(cx: &mut TestAppContext) {
    let stage = Stage::open(cx, |host, state| {
        let host = host.clone();
        let toggle = move |cx: &mut gpui_kit::App| {
            host.update(cx, |host, cx| {
                host.open = !host.open;
                cx.notify();
            });
        };
        Disclosure::new("details", "Details", state.open).on_toggle(move |_, _, cx| toggle(cx)).into_any_element()
    })
    .await;
    let expanded = |cx: &mut TestAppContext| stage.act(cx, |window, _| window.find_by_label("Details").expanded());
    assert_eq!(expanded(cx), Some(false));
    stage.press(cx, &["tab", "enter"]);
    assert_eq!(expanded(cx), Some(true));
    stage.click(cx, "Details");
    assert_eq!(expanded(cx), Some(false));
}

#[gpui_kit::test]
async fn a_drop_zone_takes_what_lands_on_it_and_nothing_else(cx: &mut TestAppContext) {
    let stage = Stage::open(cx, |host, _| {
        let (zone, around) = (host.clone(), host.clone());
        let names =
            |paths: &[PathBuf]| paths.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(", ");
        use gpui_kit::InteractiveElement as _;
        div()
            .size_full()
            .on_drop(move |paths: &ExternalPaths, _, cx| {
                Host::hear(&around, format!("window: {}", names(paths.paths())), cx);
            })
            .child(DropZone::new("zone", "Drop a folder", move |paths, _, cx| {
                Host::hear(&zone, format!("zone: {}", names(&paths)), cx);
            }))
            .into_any_element()
    })
    .await;
    let mut drop_at = |beside: bool| {
        stage.act(cx, |window, cx| {
            let zone = window.find_by_label("Drop a folder").bounds();
            let mut position = zone.center();
            if beside {
                position.y = zone.bottom() + gpui_kit::px(40.0);
            }
            let paths = ExternalPaths(["D:/Old", "D:/New"].map(PathBuf::from).into_iter().collect());
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Entered { position, paths }), cx);
            window.render_frame(cx);
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position }), cx);
        });
        stage.heard(cx)
    };
    assert_eq!(drop_at(false), ["zone: D:/Old, D:/New"]);
    assert_eq!(drop_at(true), ["window: D:/Old, D:/New"]);
}

#[gpui_kit::test]
async fn an_error_offers_another_try_only_where_one_can_help(cx: &mut TestAppContext) {
    fn failed(kind: udm_core::ErrorKind, host: &Entity<Host>) -> AnyElement {
        let host = host.clone();
        let failure = udm_api::explain::failure(&udm_core::Error::new(kind, "secret words"));
        ErrorNotice::new("error", failure).on_retry(move |_, cx| Host::hear(&host, "again", cx)).into_any_element()
    }
    let stage = Stage::open(cx, |host, _| failed(udm_core::ErrorKind::InsufficientSpace, host)).await;
    stage.click(cx, "Try again");
    assert_eq!(stage.heard(cx), ["again"]);
    let stage = Stage::open(cx, |host, _| failed(udm_core::ErrorKind::Unsupported, host)).await;
    let retries = stage.act(cx, |window, _| window.find_all_by_label("Try again").len());
    assert_eq!(retries, 0);
}

#[gpui_kit::test]
async fn a_refusal_says_why_without_being_asked(cx: &mut TestAppContext) {
    let stage = Stage::open(cx, |_, _| {
        let refused = udm_core::Error::new(udm_core::ErrorKind::NotPossible, "this belongs to Windows");
        ErrorNotice::new("error", udm_api::explain::failure(&refused)).into_any_element()
    })
    .await;
    let count = |cx: &mut TestAppContext, label: &str| stage.act(cx, |window, _| window.find_all_by_label(label).len());
    assert_eq!(count(cx, "This is not possible. This belongs to Windows."), 1);
    assert_eq!(count(cx, "Details"), 0, "there is nothing more to say");
}
