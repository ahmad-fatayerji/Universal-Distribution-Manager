//! Toasts, as Veil's: a glyph, one or two lines, at most one button and an X. They
//! are for what failed or arrived while the user was elsewhere; finished work is
//! a line in the status bar.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::Failure;

use crate::nav::{self, Arrival, Place};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, IconButton, Tone, icon};

type Act = Rc<dyn Fn(&mut Window, &mut App)>;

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
        let t = tokens(cx);
        // Neutral news, as in a callout: a red accent would make it a failure.
        let ink = if self.tone == Tone::Info { t.fg_muted } else { self.tone.color(&t) };
        let glyph = match self.tone {
            Tone::Info | Tone::Neutral | Tone::Success => IconName::Info,
            Tone::Warning => IconName::TriangleAlert,
            Tone::Danger => IconName::CircleAlert,
        };
        let Self { title, text, action, passes, .. } = self;
        let note = Notification::new()
            .autohide(passes)
            // The library's own X shows only under the pointer.
            .closable(false)
            .py(dp(8.))
            .pl(dp(12.))
            .pr(dp(6.))
            .rounded(px(8.))
            .bg(t.surface_raised)
            .border_color(t.border.blend(ink.opacity(0.3)))
            .content(move |_, _, cx| {
                let t = tokens(cx);
                let button = action.clone().map(|(label, act)| {
                    Button::new("toast-action").label(label).slim().on_click(cx.listener(
                        move |note: &mut Notification, _, window, cx| {
                            note.dismiss(window, cx);
                            act(window, cx);
                        },
                    ))
                });
                let line = |words: SharedString| div().text_support().child(words);
                div()
                    .flex()
                    .items_center()
                    .gap(dp(10.))
                    .text_color(t.fg)
                    .child(icon(glyph, 16., ink))
                    .child(div().flex_1().min_w_0().map(|lines| {
                        match title.clone() {
                            Some(title) => lines
                                .child(line(title).font_weight(FontWeight::MEDIUM))
                                .child(line(text.clone()).text_color(t.fg_muted)),
                            None => lines.child(line(text.clone())),
                        }
                    }))
                    .children(button)
                    .child(
                        IconButton::new("toast-close", IconName::X, "Dismiss")
                            .small()
                            .on_click(cx.listener(|note: &mut Notification, _, window, cx| note.dismiss(window, cx))),
                    )
                    .into_any_element()
            });
        window.push_notification(note, cx);
    }
}

/// News that needs no answer.
pub fn toast_info(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    Toast { tone: Tone::Info, title: None, text: text.into(), action: None, passes: true }.show(window, cx);
}

/// News with a place to look at. It goes away by itself as well: that place, and
/// Home, go on saying it.
pub fn toast_news(window: &mut Window, cx: &mut App, text: impl Into<SharedString>, place: Place) {
    let view: Act = Rc::new(move |window, cx| nav::go(place.clone(), window, cx));
    Toast { tone: Tone::Info, title: None, text: text.into(), action: Some(("View", view)), passes: true }
        .show(window, cx);
}

/// Something that waits to be opened. It stays until it is answered: nothing else
/// says it.
pub fn toast_open(window: &mut Window, cx: &mut App, text: impl Into<SharedString>, arrival: Arrival) {
    let open: Act = Rc::new(move |window, cx| match arrival.clone() {
        Arrival::Place(place) => nav::go(place, window, cx),
        Arrival::Dialog(dialog) => nav::open_dialog(dialog, window, cx),
    });
    Toast { tone: Tone::Info, title: None, text: text.into(), action: Some(("Open", open)), passes: false }
        .show(window, cx);
}

/// Something that finished, but not well.
pub fn toast_warning(window: &mut Window, cx: &mut App, text: impl Into<SharedString>) {
    Toast { tone: Tone::Warning, title: None, text: text.into(), action: None, passes: false }.show(window, cx);
}

/// A failure that stays until the user dismisses it.
pub fn toast_failure(window: &mut Window, cx: &mut App, failure: &Failure) {
    let title = Some(failure.title.clone().into());
    Toast { tone: Tone::Danger, title, text: failure.advice.clone().into(), action: None, passes: false }
        .show(window, cx);
}
