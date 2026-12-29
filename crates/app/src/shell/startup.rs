//! The screen for an app that could not open its data: what happened in plain
//! words, another try, and the details for somebody who helps.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{Error, ErrorKind, Failure, explain};

use crate::backend::{Opened, Opener};
use crate::shell::window_controls::window_controls;
use crate::theme::{TITLE_BAR, TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, FailureDetails, ghost_logo};

/// Goes on with the app once it has opened.
pub type Ready = Rc<dyn Fn(Opened, &mut Window, &mut App)>;

const UNTOUCHED: &str = "Your folders are not affected.";
const ASK_FOR_HELP: &str =
    "Try again. If it stays like this, save the details and show them to somebody who helps you with UDM.";

/// [`explain::failure`] speaks about folders and points to pages of the app. Here
/// only the app's own data can be meant, and there is no page yet.
fn failure(error: &Error) -> Failure {
    let mut failure = explain::failure(error);
    match failure.kind {
        ErrorKind::Busy => {
            failure.title = "UDM is already running".into();
            failure.advice =
                "Use the window that is open, or quit UDM from its icon beside the clock and try again. If you cannot find it, restart your PC."
                    .into();
        }
        ErrorKind::Database | ErrorKind::Corrupted | ErrorKind::Malformed => {
            failure.title = explain::describe(ErrorKind::Database).0.into();
            failure.advice = format!("{UNTOUCHED} {ASK_FOR_HELP}");
        }
        ErrorKind::Internal => failure.advice = ASK_FOR_HELP.into(),
        _ => {}
    }
    failure
}

pub struct StartupScreen {
    failure: Failure,
    opener: Opener,
    ready: Ready,
    trying: Option<Task<()>>,
    saving: Option<Task<()>>,
    /// What became of the last attempt to save the details.
    saved: Option<SharedString>,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl StartupScreen {
    pub fn new(error: &Error, opener: Opener, ready: Ready, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            failure: failure(error),
            opener,
            ready,
            trying: None,
            saving: None,
            saved: None,
            scroll: ScrollHandle::new(),
            focus,
        }
    }

    #[cfg(test)]
    pub fn failure(&self) -> &Failure {
        &self.failure
    }

    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.trying.is_some() {
            return;
        }
        self.saved = None;
        let opener = Arc::clone(&self.opener);
        self.trying = Some(cx.spawn_in(window, async move |screen, cx| {
            let opened = cx.background_spawn(async move { opener() }).await;
            let _ = screen.update_in(cx, |screen, window, cx| {
                screen.trying = None;
                match opened {
                    Ok(opened) => (screen.ready)(opened, window, cx),
                    Err(error) => screen.failure = failure(&error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_file_name("udm-start-problem.txt")
            .add_filter("Text", &["txt"]);
        let text = details(&self.failure, &user_folders());
        self.saving = Some(cx.spawn_in(window, async move |screen, cx| {
            let picked = dialog.save_file().await.map(|file| file.path().to_path_buf());
            let saved = match picked {
                Some(path) => Some(cx.background_spawn(async move { write_details(&path, &text) }).await),
                None => None,
            };
            let _ = screen.update(cx, |screen, cx| {
                screen.saving = None;
                screen.saved = saved.map(|saved| match saved {
                    Ok(()) => "The details are saved.".into(),
                    Err(error) => {
                        let why = explain::failure(&error);
                        format!("The details were not saved. {}. {}", why.title, why.advice).into()
                    }
                });
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// Folders whose names say who the user is, and what to write instead.
fn user_folders() -> Vec<(String, &'static str)> {
    [("LOCALAPPDATA", "%LOCALAPPDATA%"), ("APPDATA", "%APPDATA%"), ("USERPROFILE", "%USERPROFILE%")]
        .into_iter()
        .filter_map(|(variable, name)| Some((std::env::var(variable).ok()?, name)))
        .filter(|(value, _)| !value.is_empty())
        .collect()
}

/// Replaces every `name`, however it is capitalised: paths come back from Windows
/// in either form.
fn without(text: &str, name: &str, instead: &str) -> String {
    let (searched, name) = (text.to_ascii_lowercase(), name.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    while let Some(at) = searched[from..].find(&name) {
        out.push_str(&text[from..from + at]);
        out.push_str(instead);
        from += at + name.len();
    }
    out + &text[from..]
}

/// What is written to the file: without the user's own folder names.
fn details(failure: &Failure, private: &[(String, &str)]) -> String {
    let detail = private.iter().fold(failure.detail.clone(), |text, (value, name)| without(&text, value, name));
    format!(
        "UDM {} could not start.\n\n{}\n{}\n\nDetails: {detail}\n",
        env!("CARGO_PKG_VERSION"),
        failure.title,
        failure.advice
    )
}

fn write_details(path: &Path, text: &str) -> udm_api::Result<()> {
    std::fs::write(path, text).map_err(Error::io("could not write", path))
}

impl Render for StartupScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let busy = self.trying.is_some();
        // What is going on, or what became of saving.
        let news = if busy { Some("Trying again…".into()) } else { self.saved.clone() };
        let news = news.map(|words: SharedString| {
            div().id("startup-news").role(Role::Status).aria_label(words.clone()).text_support().child(words)
        });
        let heading = |id: &'static str, text: SharedString| {
            div().id(id).role(Role::Heading).aria_label(text.clone()).child(text)
        };
        // Another UDM that is open is no failure to start: that says it all.
        let running = self.failure.kind == ErrorKind::Busy;
        let title = if running { self.failure.title.clone() } else { "UDM could not start".into() };
        let what = (!running).then(|| div().text_item_name().child(self.failure.title.clone()));
        let content = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(dp(16.0))
            .child(heading("startup-title", title.into()).aria_level(1).text_page_title())
            .child(
                div()
                    .id("startup-failure")
                    .role(Role::Alert)
                    .aria_label(format!("{}. {}", self.failure.title, self.failure.advice))
                    .flex()
                    .flex_col()
                    .gap(dp(4.0))
                    .children(what)
                    .child(div().text_color(t.fg_muted).child(self.failure.advice.clone())),
            )
            // Said once, whether the advice says it already or not.
            .children(
                (!self.failure.advice.starts_with(UNTOUCHED)).then(|| div().text_color(t.fg_muted).child(UNTOUCHED)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(dp(8.0))
                    // Not switched off while it tries, or the keyboard would lose
                    // its place; a second press does nothing.
                    .child(
                        Button::new("retry")
                            .primary()
                            .caption("Try again")
                            .on_click(cx.listener(|screen, _, window, cx| screen.retry(window, cx))),
                    )
                    .child(
                        Button::new("save-details")
                            .caption("Save details…")
                            .off(busy || self.saving.is_some(), &t)
                            .on_click(cx.listener(|screen, _, window, cx| screen.save_details(window, cx))),
                    ),
            )
            .children(news)
            .child(div().w_full().child(FailureDetails::new("startup-details", &self.failure)));
        div()
            .id("startup")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.fg)
            .text_body()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .h(dp(TITLE_BAR))
                    .bg(t.surface_sunken)
                    .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
                    .child(window_controls(window, cx)),
            )
            .child(
                div().relative().flex_1().min_h_0().child(ghost_logo(cx)).child(
                    div()
                        .id("startup-body")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .flex()
                        .flex_col()
                        .p(dp(24.0))
                        // A folder without a tab: there is nothing to name yet.
                        .child(
                            div()
                                .w_full()
                                .max_w(dp(560.0))
                                .m_auto()
                                .p(dp(28.0))
                                .rounded(px(20.0))
                                .border_1()
                                .border_color(t.border)
                                .bg(t.panel)
                                .child(content),
                        ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{AppContext as _, TestAppContext};
    use udm_api::{Error, ErrorKind, Failure};

    use super::{Opened, Opener, Ready, StartupScreen, details, failure, write_details};
    use crate::backend::Data;
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    fn said(kind: ErrorKind, detail: &str) -> Failure {
        failure(&Error::new(kind, detail))
    }

    #[test]
    fn saved_details_do_not_name_the_user() {
        let failure = said(ErrorKind::Database, r"cannot open c:\users\jordan\udm.db or C:\Users\Jordan\b");
        let text = details(&failure, &[(r"C:\Users\Jordan".into(), "%USERPROFILE%")]);
        assert!(text.contains(r"cannot open %USERPROFILE%\udm.db or %USERPROFILE%\b"), "{text}");
        assert!(text.contains(&failure.title) && !text.to_lowercase().contains("jordan"));
        let folder = tempfile::tempdir().expect("a temporary folder");
        write_details(&folder.path().join("a.txt"), &text).expect("written");
        assert_eq!(std::fs::read_to_string(folder.path().join("a.txt")).expect("there"), text);
        assert_eq!(write_details(&folder.path().join("no/a.txt"), &text).unwrap_err().kind(), ErrorKind::NotFound);
    }

    #[test]
    fn nothing_is_said_about_folders_or_pages_that_are_not_there() {
        use ErrorKind::*;
        for kind in [Busy, Corrupted, Malformed, Internal, Database, PermissionDenied, Io, Unsupported] {
            let failure = said(kind, "");
            let text = format!("{}. {}", failure.title, failure.advice);
            for wrong in ["This folder", "Settings", "Restart the app", "Check files", "Ask for it", "current task"] {
                assert!(!text.contains(wrong), "{kind:?}: {text}");
            }
        }
        assert_eq!(said(Busy, "").title, "UDM is already running");
    }

    #[gpui_kit::test]
    async fn trying_again_says_what_went_wrong_or_goes_on(cx: &mut TestAppContext) {
        cx.update(crate::app::init_ui);
        // Refused once more for another reason, then opened.
        let answers = Mutex::new(vec![false, true]);
        let opener: Opener = Arc::new(move || {
            if answers.lock().expect("not poisoned").pop() == Some(true) {
                Err(Error::new(ErrorKind::PermissionDenied, "still closed"))
            } else {
                let backend = Arc::new(DemoBackend::manual(DemoState::Full));
                Ok(Opened::Ready(Data { backend, is_sample: true, lifecycle: None }))
            }
        });
        let opened = Rc::new(Cell::new(false));
        let seen = opened.clone();
        let ready: Ready = Rc::new(move |_, _, _| seen.set(true));
        let first = Error::new(ErrorKind::Database, "damaged");
        let (window, screen) = cx
            .update(|cx| {
                gpui_kit::open_window(Default::default(), cx, move |window, cx| {
                    cx.new(|cx| StartupScreen::new(&first, opener, ready, window, cx))
                })
            })
            .await
            .expect("a test window");
        let press = |cx: &mut TestAppContext, key: &str| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.press(key, cx);
                window.render_frame(cx);
            })
            .expect("open");
            cx.run_until_parked();
        };
        let focused = |cx: &mut TestAppContext, label: &str| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find_by_label(label).focused() == Some(true)
            })
            .expect("open")
        };
        // The keyboard alone will do.
        let reached = (0..10).any(|_| {
            press(cx, "tab");
            focused(cx, "Try again")
        });
        assert!(reached);
        press(cx, "enter");
        assert_eq!(cx.read(|cx| screen.read(cx).failure().kind), ErrorKind::PermissionDenied);
        assert!(!opened.get());
        assert!(focused(cx, "Try again"), "the keyboard stays where it was");
        press(cx, "enter");
        assert!(opened.get());
    }
}
