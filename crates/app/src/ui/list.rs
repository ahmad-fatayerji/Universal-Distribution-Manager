//! Rows of a name with one muted value, the surface they lie on, and the keys of
//! a list: the arrows move, Enter opens.

use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{Tone, dot, icon};

actions!(list, [SelectPrevious, SelectNext, OpenSelected]);

const CONTEXT: &str = "List";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("enter", OpenSelected, Some(CONTEXT)),
    ]);
}

type Open = Rc<dyn Fn(&mut Window, &mut App)>;

/// One line of a list, 44 high.
#[derive(IntoElement)]
pub struct Row {
    id: ElementId,
    glyph: Option<IconName>,
    name: SharedString,
    value: Option<SharedString>,
    attention: Option<Tone>,
    tooltip: Option<SharedString>,
    selected: bool,
    on_open: Option<Open>,
}

impl Row {
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            glyph: None,
            name: name.into(),
            value: None,
            attention: None,
            tooltip: None,
            selected: false,
            on_open: None,
        }
    }

    pub fn glyph(mut self, glyph: IconName) -> Self {
        self.glyph = Some(glyph);
        self
    }

    /// The muted value at the right.
    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into());
        self
    }

    /// A dot in front of the value: something waits for a decision.
    pub fn attention(mut self, tone: Option<Tone>) -> Self {
        self.attention = tone;
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Chosen with the keyboard.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn on_open(mut self, open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(open));
        self
    }

    /// What assistive technology reads.
    fn description(&self) -> String {
        let parts = [Some(&self.name), self.value.as_ref()];
        parts.into_iter().flatten().map(|part| part.as_ref()).collect::<Vec<_>>().join(", ")
    }
}

impl RenderOnce for Row {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let description = self.description();
        let selected = self.selected;
        let value = div()
            .flex()
            .flex_none()
            .items_center()
            .max_w(relative(0.6))
            .gap(dp(8.))
            .text_small()
            .text_color(t.fg_muted)
            .children(self.attention.map(|tone| dot(tone.color(&t))))
            .children(self.value.map(|value| div().min_w_0().truncate().child(value)));
        let (hover, on_open, ring) = (t.row_hover(), self.on_open, t.focus_ring_inside());
        div()
            .id(self.id)
            .role(Role::ListItem)
            .aria_label(description)
            .aria_selected(selected)
            .flex()
            .items_center()
            .gap(dp(12.))
            .w_full()
            .h(dp(44.))
            .px(dp(12.))
            .rounded(px(6.))
            .when(selected, |row| row.bg(hover).shadow(ring))
            .when_some(on_open, |row, open| {
                row.cursor_pointer()
                    .when(!selected, |row| row.hover(move |s| s.bg(hover)))
                    .on_click(move |_, window, cx| open(window, cx))
            })
            .when_some(self.tooltip, |row, tooltip| {
                row.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            })
            .children(self.glyph.map(|glyph| icon(glyph, 16., t.fg_muted)))
            .child(div().flex_1().min_w_0().truncate().text_item_name().child(self.name))
            .child(value)
            .test_support()
    }
}

/// The surface that rows lie on: one box, 4 of padding, no lines between.
pub fn surface(cx: &App) -> Div {
    let t = tokens(cx);
    div().flex().flex_col().p(dp(4.)).rounded(px(8.)).border_1().border_color(t.border).bg(t.surface)
}
