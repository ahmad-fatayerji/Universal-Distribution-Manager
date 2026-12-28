//! The shared pieces, used with the keyboard and the mouse in a window of their
//! own.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyElement, AnyWindowHandle, AppContext as _, Context, Entity, ExternalPaths, FileDropEvent, FocusHandle,
    IntoElement, MouseButton, ParentElement as _, PlatformInput, Render, Styled as _, TestAppContext, Window,
    WindowOptions, div,
};

use super::folder::{FolderSurface, Piece as Half, Pose, own_click};
use super::page::{Foot, PageFrame};
use super::seam::SeamState;
use super::{Disclosure, DropZone, ErrorNotice, Segmented, neutral_button};
use crate::cli::DemoState;
use crate::demo::DemoBackend;
use crate::system::System;

type Piece = fn(&Entity<Host>, &Host, &gpui_kit::App) -> AnyElement;

/// Holds what the piece under test changes.
struct Host {
    piece: Piece,
    chosen: usize,
    open: bool,
    heard: Vec<String>,
    /// The focus of a page that takes one.
    focus: FocusHandle,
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
        div().size_full().child((self.piece)(&cx.entity(), self, cx))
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
                cx.new(|cx| Host { piece, chosen: 1, open: false, heard: Vec::new(), focus: cx.focus_handle() })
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
    let stage = Stage::open(cx, |host, state, _| {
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
    let stage = Stage::open(cx, |host, state, _| {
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
    let stage = Stage::open(cx, |host, _, _| {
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
    let stage = Stage::open(cx, |host, _, _| failed(udm_core::ErrorKind::InsufficientSpace, host)).await;
    stage.click(cx, "Try again");
    assert_eq!(stage.heard(cx), ["again"]);
    let stage = Stage::open(cx, |host, _, _| failed(udm_core::ErrorKind::Unsupported, host)).await;
    let retries = stage.act(cx, |window, _| window.find_all_by_label("Try again").len());
    assert_eq!(retries, 0);
}

#[gpui_kit::test]
async fn a_refusal_says_why_without_being_asked(cx: &mut TestAppContext) {
    let stage = Stage::open(cx, |_, _, _| {
        let refused = udm_core::Error::new(udm_core::ErrorKind::NotPossible, "this belongs to Windows");
        ErrorNotice::new("error", udm_api::explain::failure(&refused)).into_any_element()
    })
    .await;
    let count = |cx: &mut TestAppContext, label: &str| stage.act(cx, |window, _| window.find_all_by_label(label).len());
    assert_eq!(count(cx, "This is not possible. This belongs to Windows."), 1);
    assert_eq!(count(cx, "Details"), 0, "there is nothing more to say");
}

/// A create page as the pieces make it, with a control lying on the old piece.
fn create_page(host: &Entity<Host>, state: &Host, ready: bool, cx: &gpui_kit::App) -> AnyElement {
    let hear = |what: &'static str| {
        let host = host.clone();
        move |cx: &mut gpui_kit::App| Host::hear(&host, what, cx)
    };
    let (old, new, change, make, send) = (hear("old"), hear("new"), hear("change"), hear("make"), hear("send"));
    let change = neutral_button("change", "Change").on_click(move |_, _, cx| change(cx));
    let old =
        Half::new(div().w(gpui_kit::px(400.0)).child(own_click(change))).button("Old, V1.4.0", move |_, cx| old(cx));
    let new = Half::new(div().child("V1.4.2")).button("New, V1.4.2", move |_, cx| new(cx));
    let foot = Foot::new("1.4 GB instead of 48 GB")
        .button(neutral_button("send", "Send to a device…").on_click(move |_, _, cx| send(cx)))
        .main("Make it", !ready, move |_, cx| make(cx), cx);
    PageFrame::new("page", "Project Meridian", move |room| {
        FolderSurface::new("folder", room).pose(Pose::Flat).seam(SeamState::Rest).pieces(old, new)
    })
    .making()
    .foot(foot)
    .focus(&state.focus)
    .into_any_element()
}

#[gpui_kit::test]
async fn enter_presses_the_main_button_of_a_page_and_nothing_twice(cx: &mut TestAppContext) {
    let stage = Stage::open(cx, |host, state, cx| create_page(host, state, true, cx)).await;
    let focus = stage.host.read_with(cx, |host, _| host.focus.clone());
    stage.act(cx, |window, cx| focus.focus(window, cx));
    stage.press(cx, &["enter"]);
    assert_eq!(stage.heard(cx), ["make"]);
    stage.press(cx, &["ctrl-enter", "shift-enter"]);
    assert!(stage.heard(cx).is_empty(), "only Enter alone presses it");
    // With a control in focus Enter belongs to that one.
    let send = stage.act(cx, |window, _| window.find_by_label("Send to a device…").bounds().center());
    stage.act(cx, |window, cx| {
        window.pointer_down(send, MouseButton::Left, cx);
        window.pointer_up(send, MouseButton::Left, cx);
    });
    assert_eq!(stage.heard(cx), ["send"]);

    let stage = Stage::open(cx, |host, state, cx| create_page(host, state, false, cx)).await;
    let focus = stage.host.read_with(cx, |host, _| host.focus.clone());
    stage.act(cx, |window, cx| focus.focus(window, cx));
    stage.press(cx, &["enter"]);
    stage.click(cx, "Make it");
    assert!(stage.heard(cx).is_empty(), "a button that is off does nothing");
}

#[gpui_kit::test]
async fn the_pieces_are_buttons_and_a_control_on_them_is_its_own(cx: &mut TestAppContext) {
    let stage = Stage::open(cx, |host, state, cx| create_page(host, state, true, cx)).await;
    stage.click(cx, "Change");
    assert_eq!(stage.heard(cx), ["change"]);
    // What was pressed is decided by the slanted cut, also beside the words.
    let folder = stage.act(cx, |window, _| window.find("folder").bounds());
    let mut click_at = |x: f32, y: f32| {
        stage.act(cx, |window, cx| {
            let at = folder.origin + gpui_kit::point(folder.size.width * x, folder.size.height * y);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        });
        stage.heard(cx)
    };
    assert_eq!(click_at(0.05, 0.6), ["old"]);
    assert_eq!(click_at(0.95, 0.6), ["new"]);
    assert!(click_at(0.95, 0.02).is_empty(), "beside the tab there is no folder");
    let beside = stage.act(cx, |window, _| window.find_by_label("Change").bounds());
    stage.act(cx, |window, cx| {
        let at = gpui_kit::point(beside.right() + gpui_kit::px(40.0), beside.center().y);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    });
    assert_eq!(stage.heard(cx), ["old"], "beside the control it is the piece's again");
    // With the keys, in the order in which they are read, starting after the
    // control that was clicked first.
    for _ in 0..12 {
        stage.press(cx, &["tab", "enter"]);
    }
    let heard = stage.heard(cx);
    let from = heard.iter().position(|what| what == "old").expect("Tab leads to the old piece");
    assert_eq!(heard[from..from + 5], ["old", "change", "new", "send", "make"]);
}
