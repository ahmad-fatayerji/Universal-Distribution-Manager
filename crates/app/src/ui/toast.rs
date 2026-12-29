//! Toasts: a glyph, one or two lines, at most one button and an X. They confirm
//! what a page does not show itself, and tell of work that ended while one was
//! looking elsewhere.

use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Theme, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Failure, JobInfo, JobOutcome, JobState};

use crate::nav::{self, Arrival, Place};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, IconButton, Tone, icon};

type Act = Rc<dyn Fn(&mut Window, &mut App)>;

/// Marks a toast that belongs to the page shown and goes with it.
struct OfPage;

struct Toast {
    tone: Tone,
    title: Option<SharedString>,
    text: SharedString,
    action: Option<(&'static str, Act)>,
    /// Goes away by itself after a few seconds.
    passes: bool,
}

impl Toast {
    fn show(self, window: &mut Window, cx: &mut App) {
        let note = self.note(cx);
        window.push_notification(note, cx);
    }

    fn note(self, cx: &App) -> Notification {
        let t = tokens(cx);
        // Neutral news, as in a callout: a red accent would make it a failure.
        let ink = if self.tone == Tone::Info { t.fg_muted } else { self.tone.color(&t) };
        let glyph = match self.tone {
            Tone::Info | Tone::Success => IconName::Info,
            Tone::Warning => IconName::TriangleAlert,
            Tone::Danger => IconName::CircleAlert,
        };
        let Self { title, text, action, passes, .. } = self;
        Notification::new()
            .autohide(passes)
            // The library's own X shows only under the pointer.
            .closable(false)
            .py(dp(10.))
            .pl(dp(20.))
            .pr(dp(12.))
            .rounded(px(14.))
            .min_h(dp(56.))
            .bg(t.surface_raised)
            .border_color(t.border)
            .shadow(t.float_shadow())
            .content(move |_, _, cx| {
                let t = tokens(cx);
                let button = action.clone().map(|(label, act)| {
                    Button::new("toast-action").ghost().caption(label).px(dp(14.)).on_click(cx.listener(
                        move |note: &mut Notification, _, window, cx| {
                            note.dismiss(window, cx);
                            act(window, cx);
                        },
                    ))
                });
                let line = |words: SharedString| div().text_body().child(words);
                let said = [title.as_ref(), Some(&text)].into_iter().flatten().map(|words| words.as_ref());
                let said = said.collect::<Vec<_>>().join(" ");
                div()
                    .flex()
                    .items_center()
                    .gap(dp(12.))
                    .text_color(t.fg)
                    .child(icon(glyph, 18., ink))
                    .child(div().id("toast-text").role(Role::Status).aria_label(said).flex_1().min_w_0().map(|lines| {
                        match title.clone() {
                            Some(title) => lines
                                .child(line(title).font_weight(FontWeight::SEMIBOLD))
                                .child(div().text_support().text_color(t.fg_muted).child(text.clone())),
                            None => lines.child(line(text.clone())),
                        }
                        .test_support()
                    }))
                    .children(button)
                    .child(
                        IconButton::new("toast-close", IconName::X, "Dismiss")
                            .on_click(cx.listener(|note: &mut Notification, _, window, cx| note.dismiss(window, cx))),
                    )
                    .into_any_element()
            })
    }
}

/// At the lower edge, and at the upper one while a dialog is open: the buttons of a
/// high dialog are at the lower edge too, and a toast would take their clicks.
pub fn place_toasts(window: &mut Window, cx: &mut App) {
    let place = if window.has_active_dialog(cx) { Anchor::TopCenter } else { Anchor::BottomCenter };
    if cx.theme().notification.placement != place {
        // Not `Theme::update`: the toasts are drawn after this, in the same frame.
        Theme::global_mut(cx).notification.placement = place;
    }
}

/// News that needs no answer.
pub fn toast_info(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    Toast { tone: Tone::Info, title: None, text: text.into(), action: None, passes: true }.show(window, cx);
}

/// News with a muted second line.
pub fn toast_told(window: &mut Window, cx: &mut App, title: SharedString, text: SharedString) {
    Toast { tone: Tone::Info, title: Some(title), text, action: None, passes: true }.show(window, cx);
}

/// What was just done, with the way to take it back.
pub fn toast_undo(
    window: &mut Window,
    cx: &mut App,
    title: SharedString,
    text: SharedString,
    undo: impl Fn(&mut Window, &mut App) + 'static,
) {
    let action = Some(("Undo", Rc::new(undo) as Act));
    Toast { tone: Tone::Info, title: Some(title), text, action, passes: true }.show(window, cx);
}

/// News with a place to look at. It goes away by itself as well: that place, and
/// Home, go on saying it.
pub fn toast_news(window: &mut Window, cx: &mut App, title: SharedString, text: SharedString, place: Place) {
    let view: Act = Rc::new(move |window: &mut Window, cx: &mut App| nav::go(place.clone(), window, cx));
    Toast { tone: Tone::Info, title: Some(title), text, action: Some(("Open", view)), passes: true }.show(window, cx);
}

/// Something that waits to be opened. It stays until it is answered: nothing else
/// says it.
pub fn toast_open(window: &mut Window, cx: &mut App, text: impl Into<SharedString>, arrival: Arrival) {
    let open: Act = Rc::new(move |window, cx| match arrival.clone() {
        Arrival::Place(place) => nav::go(place, window, cx),
        Arrival::Dialog(dialog) => nav::open_dialog(dialog, window, cx),
    });
    Toast { tone: Tone::Info, title: None, text: text.into(), action: Some(("Open it now", open)), passes: false }
        .show(window, cx);
}

/// Work that ended where nobody was looking, with one way on.
pub fn toast_done(window: &mut Window, cx: &mut App, text: impl Into<SharedString>, job: &JobInfo) {
    let patch = match &job.state {
        JobState::Completed(JobOutcome::PatchCreated(patch)) => Some(patch.path.clone()),
        _ => None,
    };
    let action: Option<(&'static str, Act)> = match (patch, job.collection) {
        (Some(path), _) => {
            Some(("Show in folder", Rc::new(move |_: &mut Window, cx: &mut App| cx.reveal_path(&path)) as Act))
        }
        (None, Some(id)) => {
            Some(("Open", Rc::new(move |window: &mut Window, cx: &mut App| nav::open_folder(id, window, cx)) as Act))
        }
        (None, None) => None,
    };
    Toast { tone: Tone::Info, title: None, text: text.into(), action, passes: true }.show(window, cx);
}

/// Work that failed elsewhere: its title, and the page that says more.
pub fn toast_failed(window: &mut Window, cx: &mut App, failure: &Failure, place: Place) {
    let title = Some(failure.title.clone().into());
    let look: Act = Rc::new(move |window: &mut Window, cx: &mut App| nav::go(place.clone(), window, cx));
    let text = super::advice(failure);
    Toast { tone: Tone::Danger, title, text, action: Some(("Look", look)), passes: false }.show(window, cx);
}

/// Something that finished, but not well.
pub fn toast_warning(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    Toast { tone: Tone::Warning, title: None, text: text.into(), action: None, passes: false }.show(window, cx);
}

/// News with one thing that can be done about it, of the page shown. It goes away
/// by itself and with the page: the same is in the folder's menu, and a toast
/// would lie on the buttons of the next page.
pub fn toast_offer(
    window: &mut Window,
    cx: &mut App,
    text: SharedString,
    label: &'static str,
    act: impl Fn(&mut Window, &mut App) + 'static,
) {
    let action: Act = Rc::new(act);
    let toast = Toast { tone: Tone::Info, title: None, text, action: Some((label, action)), passes: true };
    let note = toast.note(cx).id::<OfPage>();
    window.push_notification(note, cx);
}

/// The page that a [`toast_offer`] was about is left.
pub fn end_offer(window: &mut Window, cx: &mut App) {
    window.remove_notification::<OfPage>(cx);
}

/// A failure that stays until the user dismisses it.
pub fn toast_failure(window: &mut Window, cx: &mut App, failure: &Failure) {
    let title = Some(failure.title.clone().into());
    Toast { tone: Tone::Danger, title, text: super::advice(failure), action: None, passes: false }.show(window, cx);
}
