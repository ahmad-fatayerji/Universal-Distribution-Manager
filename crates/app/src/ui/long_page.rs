use gpui_kit::component::scroll::{ScrollableElement as _, ScrollbarHandle};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::reveal::reveal_by;
use crate::theme::{CONTENT_WIDTH, dp, page_padding};

/// How far lines are drawn beyond both edges. *Tab* reaches only what is drawn,
/// so without the next control below the edge the keyboard would leave the list.
/// It may be some way off: below a text, or in the next section.
const BEYOND: f32 = 360.0;

/// Room for the focus ring between a control and the edge.
const RING: Pixels = px(8.0);

/// A [`super::page_body`] made of lines of any height, of which only the visible
/// ones exist: for a page that ends in a list that can grow long. Keep `list` in
/// the view and tell it when lines are added, removed or change their height.
pub fn long_page(
    id: &'static str,
    list: &ListState,
    line: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> impl IntoElement {
    LongPage { id, list: list.clone(), line: Box::new(line) }
}

type Line = Box<dyn FnMut(usize, &mut Window, &mut App) -> AnyElement>;

#[derive(IntoElement)]
struct LongPage {
    id: &'static str,
    list: ListState,
    line: Line,
}

impl RenderOnce for LongPage {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let padding = page_padding(window);
        let last = self.list.item_count().saturating_sub(1);
        let mut line = self.line;
        let lines = list(self.list.clone(), move |at, window, cx| {
            let content = line(at, window, cx);
            // A list lays out each line on its own, where automatic margins do
            // nothing: a flex row centres the column instead.
            div()
                .w_full()
                .flex()
                .justify_center()
                .when(at == 0, |line| line.pt(dp(BEYOND + padding)))
                .when(at == last, |line| line.pb(dp(BEYOND + padding)))
                .child(div().w_full().max_w(dp(CONTENT_WIDTH + 2.0 * padding)).px(dp(padding)).child(content))
                .into_any_element()
        });
        div()
            .id(self.id)
            .relative()
            .size_full()
            .overflow_hidden()
            .child(div().absolute().left_0().right_0().top(dp(-BEYOND)).bottom(dp(-BEYOND)).child(lines.size_full()))
            .vertical_scrollbar(&Shown { list: self.list, beyond: dp(BEYOND).to_pixels(window.rem_size()) })
    }
}

/// Laid over a line of a [`long_page`], which must be `relative`: scrolls once
/// so that the line is seen, then calls `done`.
pub fn reveal_line(list: &ListState, done: impl FnOnce(&mut App) + 'static) -> impl IntoElement {
    let list = list.clone();
    canvas(
        move |bounds, window, cx| {
            // The list is being laid out and cannot be asked; what clips the
            // line is exactly what can be seen of the page.
            let by = reveal_by(bounds, window.content_mask().bounds, window);
            // This frame is already placed; the next one shows it.
            window.defer(cx, move |window, cx| {
                list.scroll_by(-by);
                window.refresh();
                done(cx);
            });
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full()
}

/// The part of the list that can be seen, for the scrollbar and for scrolling to
/// what has the focus.
#[derive(Clone)]
struct Shown {
    list: ListState,
    beyond: Pixels,
}

impl ScrollbarHandle for Shown {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        let all = self.list.viewport_bounds();
        let height = (all.size.height - self.beyond * 2.0).max(px(0.0));
        Bounds::new(point(all.origin.x, all.origin.y + self.beyond), size(all.size.width, height))
    }

    fn offset(&self) -> Point<Pixels> {
        self.list.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        if self.list.is_scrollbar_dragging() {
            return self.list.set_offset(offset);
        }
        // Scrolling to what has the focus. The list's own way ends at the lines
        // it has measured; a little further, or the edge would cut the focus ring.
        let distance = self.list.offset().y - offset.y;
        let ring = if distance > px(0.0) { RING } else { -RING };
        self.list.scroll_by(distance + ring);
    }

    fn content_size(&self) -> Size<Pixels> {
        let all = self.list.content_size();
        // Lines further down have no exact height before they are drawn, but
        // those just below the edge are, and can have the focus.
        let last = self.list.item_count().saturating_sub(1);
        let unknown = if self.list.bounds_for_item(last).is_none() { self.beyond } else { px(0.0) };
        size(all.width, (all.height - self.beyond * 2.0 + unknown).max(px(0.0)))
    }

    fn start_drag(&self) {
        self.list.start_drag();
    }

    fn end_drag(&self) {
        self.list.end_drag();
    }
}
