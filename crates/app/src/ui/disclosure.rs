use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::motion;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::icon;

type Toggle = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Veil's `<details>` summary: a chevron that turns as it opens, and the label.
/// The owner shows or hides what belongs to it.
#[derive(IntoElement)]
pub struct Disclosure {
    id: ElementId,
    label: SharedString,
    /// For assistive technology, where the label alone repeats.
    name: Option<SharedString>,
    open: bool,
    on_toggle: Option<Toggle>,
}

impl Disclosure {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, open: bool) -> Self {
        Self { id: id.into(), label: label.into(), name: None, open, on_toggle: None }
    }

    pub fn accessible_name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn on_toggle(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Disclosure {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let (fill, ink, ring) = (t.hover_fill(1.), t.fg, t.focus_ring_inside());
        let chevron = icon(IconName::ChevronRight, 14., t.fg_muted).with_spring(
            "chevron",
            motion::toward(self.open),
            |glyph, at: f32| glyph.rotate(Radians(at * std::f32::consts::FRAC_PI_2)),
        );
        div()
            .id(self.id)
            .role(Role::Button)
            .aria_label(self.name.unwrap_or_else(|| self.label.clone()))
            .aria_expanded(self.open)
            .focusable()
            .tab_stop(true)
            // As wide as its words, also in a column.
            .self_start()
            .flex()
            .items_center()
            .gap(dp(6.))
            .h(dp(28.))
            .px(dp(6.))
            .mx(dp(-6.))
            .rounded(px(4.))
            .text_support()
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.fg_muted)
            .hover(move |s| s.bg(fill).text_color(ink))
            .focus_visible(move |s| s.shadow(ring))
            .child(chevron)
            .child(self.label)
            .when_some(self.on_toggle, |row, handler| row.on_click(move |event, window, cx| handler(event, window, cx)))
            .test_support()
    }
}
