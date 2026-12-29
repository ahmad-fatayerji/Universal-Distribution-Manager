//! Rows of a name with one muted line or value, the surface they lie on, and the
//! keys of a list: the arrows move, Enter opens.

use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::room::Room;
use crate::ui::{Tile, Tone, dot};

actions!(list, [SelectPrevious, SelectNext, OpenSelected]);

const CONTEXT: &str = "List";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("enter", OpenSelected, Some(CONTEXT)),
    ]);
}

/// How far the keys of a long way go in a list: `Home` and `End` to its ends,
/// `Page up` and `Page down` over eight rows. The step is to be cut to the list.
pub fn far_step(event: &KeyDownEvent) -> Option<isize> {
    const PAGE: isize = 8;
    if event.keystroke.modifiers.modified() {
        return None;
    }
    match event.keystroke.key.as_str() {
        "home" => Some(isize::MIN),
        "end" => Some(isize::MAX),
        "pageup" => Some(-PAGE),
        "pagedown" => Some(PAGE),
        _ => None,
    }
}

#[allow(dead_code)] // For the pages that are built on the folder next.
type Open = Rc<dyn Fn(&mut Window, &mut App)>;

/// One row of a list, on the lines of the page: a tile, a name with at most one
/// muted line, and a muted value. The chosen one has a bar at its left.
#[allow(dead_code)] // For the pages that are built on the folder next.
#[derive(IntoElement)]
pub struct Row {
    id: ElementId,
    glyph: Option<IconName>,
    name: SharedString,
    second: Option<SharedString>,
    height: Option<f32>,
    chosen: bool,
    value: Option<SharedString>,
    attention: Option<Tone>,
    tooltip: Option<SharedString>,
    selected: bool,
    on_open: Option<Open>,
}

#[allow(dead_code)] // For the pages that are built on the folder next.
impl Row {
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            glyph: None,
            name: name.into(),
            second: None,
            height: None,
            chosen: false,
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

    /// The muted line below the name.
    pub fn second(mut self, line: impl Into<SharedString>) -> Self {
        self.second = Some(line.into());
        self
    }

    /// The least height, if not that of a common row.
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// The row that stands for what is on screen.
    pub fn chosen(mut self, chosen: bool) -> Self {
        self.chosen = chosen;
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
        let parts = [Some(&self.name), self.second.as_ref(), self.value.as_ref()];
        parts.into_iter().flatten().map(|part| part.as_ref()).collect::<Vec<_>>().join(", ")
    }
}

impl RenderOnce for Row {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let room = Room::of(window);
        let description = self.description();
        let selected = self.selected;
        let value = div()
            .flex()
            .flex_none()
            .items_center()
            .max_w(relative(0.6))
            .gap(dp(8.))
            .text_support()
            .text_color(t.fg_muted)
            .children(self.attention.map(|tone| dot(tone.color(&t))))
            .children(self.value.map(|value| div().min_w_0().truncate().child(value)));
        let (hover, on_open, ring) = (t.hover, self.on_open, t.focus_ring_inside());
        let marked = selected || self.chosen;
        let accent = t.accent;
        div()
            .id(self.id)
            .role(Role::ListItem)
            .aria_label(description)
            .aria_selected(marked)
            .relative()
            .flex()
            .items_center()
            .gap(dp(room.tile_gap()))
            .w_full()
            .min_h(dp(self.height.unwrap_or(room.row)))
            .px(dp(room.pad))
            .rounded(px(14.))
            .when(marked, |row| {
                row.bg(hover)
                    .child(div().absolute().left_0().top(dp(22.)).bottom(dp(22.)).w(dp(3.)).rounded_full().bg(accent))
            })
            .when(selected, |row| row.shadow(ring))
            .when_some(on_open, |row, open| {
                row.cursor_pointer()
                    .when(!marked, |row| row.hover(move |s| s.bg(hover)))
                    .on_click(move |_, window, cx| open(window, cx))
            })
            .when_some(self.tooltip, |row, tooltip| {
                row.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            })
            .children(self.glyph.map(|glyph| Tile::new(glyph, &room)))
            .child(
                div().flex_1().min_w_0().child(div().truncate().text_item_name().child(self.name)).children(
                    self.second.map(|line| div().truncate().text_support().text_color(t.fg_muted).child(line)),
                ),
            )
            .child(value)
            .test_support()
    }
}

/// The surface that rows lie on: one box, 4 of padding, no lines between.
pub fn surface(cx: &App) -> Div {
    let t = tokens(cx);
    div().flex().flex_col().p(dp(4.)).rounded(px(14.)).border_1().border_color(t.border).bg(t.surface)
}
