//! The on/off switch, with the word for its state in front of it.

use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::motion;
use crate::theme::{TextRole as _, dp, tokens};

type Change = Box<dyn Fn(bool, &mut Window, &mut App)>;

/// The whole area answers the pointer, not only the small switch in it.
#[derive(IntoElement)]
pub struct Toggle {
    name: SharedString,
    on: bool,
    off: bool,
    change: Change,
}

impl Toggle {
    /// `name` is what it switches, for assistive technology; usually the words
    /// beside it.
    pub fn new(
        name: impl Into<SharedString>,
        on: bool,
        change: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { name: name.into(), on, off: false, change: Box::new(change) }
    }

    /// It cannot be switched now; the words beside it say why.
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }
}

impl RenderOnce for Toggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let Self { name, on, off, change } = self;
        let ring = t.focus_ring_inside();
        let focus = window.use_keyed_state(ElementId::from(name.clone()), cx, |_, cx| cx.focus_handle().tab_stop(true));
        let focus = focus.read(cx).clone();
        let (fill, line, ink) =
            if on { (t.accent, t.accent, t.on_accent) } else { (t.surface_sunken, t.fg_faint, t.fg_muted) };
        let thumb = div().absolute().top(dp(3.0)).size(dp(12.0)).rounded_full().bg(ink).with_spring(
            "thumb",
            motion::toward(on),
            |thumb, at: f32| thumb.left(dp(3.0 + 20.0 * at)),
        );
        div()
            .id(name.clone())
            .role(Role::Switch)
            .aria_label(name)
            .aria_toggled(if on { accesskit::Toggled::True } else { accesskit::Toggled::False })
            .track_focus(&focus)
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(12.0))
            .h(dp(36.0))
            .px(dp(8.0))
            .mx(dp(-8.0))
            .rounded(px(10.0))
            .focus_visible(move |s| s.shadow(ring))
            .when(!off, |area| area.cursor_pointer().on_click(move |_, window, cx| change(!on, window, cx)))
            .when(off, |area| area.opacity(0.4))
            .child(div().text_support().text_color(t.fg_muted).child(if on { "On" } else { "Off" }))
            .child(
                div()
                    .relative()
                    .flex_none()
                    // The outline is inside these 40 by 20.
                    .w(dp(40.0))
                    .h(dp(20.0))
                    .rounded_full()
                    .border_1()
                    .border_color(line)
                    .bg(fill)
                    .child(thumb.into_any_element()),
            )
            .test_support()
            .track_focus(&focus)
    }
}
