//! Bringing into view what has just opened, and showing that there is more
//! below what can be seen.

use gpui_kit::component::scroll::ScrollbarHandle;
use gpui_kit::*;

use crate::theme::{dp, tokens};

/// Room kept around what is scrolled into view.
const ROOM: f32 = 16.0;
/// How high the fade is that says there is more below.
const FADE: f32 = 32.0;

/// How far to move the content down so that `part` is inside `view` with `room`
/// around it. Negative moves it up. The top wins when the part does not fit.
pub fn reveal_correction(part: Bounds<Pixels>, view: Bounds<Pixels>, room: Pixels) -> Pixels {
    let above = view.top() + room - part.top();
    let below = part.bottom() + room - view.bottom();
    if above > px(0.0) { above } else { -below.max(px(0.0)).min(-above) }
}

/// The same with the usual room.
pub fn reveal_by(part: Bounds<Pixels>, view: Bounds<Pixels>, window: &Window) -> Pixels {
    reveal_correction(part, view, dp(ROOM).to_pixels(window.rem_size()))
}

fn more_below(content_bottom: Pixels, visible_bottom: Pixels) -> bool {
    content_bottom > visible_bottom + px(1.0)
}

/// Content of something that scrolls, such as the body of a dialog. While its
/// end is out of sight, the lower edge fades, so that nobody takes a cut for the
/// end.
pub fn fade_when_more(content: impl IntoElement) -> impl IntoElement {
    when_more(content, |bounds, visible, window, cx| {
        let height = dp(FADE).to_pixels(window.rem_size()).min(visible.size.height);
        let edge = Bounds::new(point(bounds.left(), visible.bottom() - height), size(bounds.size.width, height));
        let t = tokens(cx);
        let gradient = linear_gradient(
            180.0,
            linear_color_stop(t.surface_raised.opacity(0.0), 0.0),
            linear_color_stop(t.surface_raised, 1.0),
        );
        window.paint_quad(fill(edge, gradient));
        let line = point(edge.left(), visible.bottom() - px(1.0));
        window.paint_quad(fill(Bounds::new(line, size(edge.size.width, px(1.0))), t.border));
    })
}

/// Lies over something that `scroll` moves and fades its ends into `ground` where
/// it goes on, `height` high.
pub fn fade_ends<S: ScrollbarHandle + Clone>(scroll: &S, ground: Hsla, height: f32) -> impl IntoElement + use<S> {
    let scroll = scroll.clone();
    let paint = move |bounds: Bounds<Pixels>, (): (), window: &mut Window, _: &mut App| {
        let height = dp(height).to_pixels(window.rem_size()).min(bounds.size.height);
        let mut fade = |top: Pixels, from: f32, to: f32| {
            let edge = Bounds::new(point(bounds.left(), top), size(bounds.size.width, height));
            let (from, to) = (ground.opacity(from), ground.opacity(to));
            let colors = linear_gradient(180.0, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0));
            window.paint_quad(fill(edge, colors));
        };
        let moved = -scroll.offset().y;
        let all = scroll.content_size().height - scroll.viewport_bounds().size.height;
        if moved > px(1.0) {
            fade(bounds.top(), 1.0, 0.0);
        }
        if all - moved > px(1.0) {
            fade(bounds.bottom() - height, 0.0, 1.0);
        }
    };
    canvas(|_, _, _| {}, paint).absolute().inset_0()
}

/// Calls `paint` with the bounds of the content and of what can be seen, in every
/// frame in which the end of the content is hidden.
fn when_more(
    content: impl IntoElement,
    paint: impl Fn(Bounds<Pixels>, Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let over = canvas(
        |_, _, _| {},
        move |bounds, (), window, cx| {
            let visible = window.content_mask().bounds;
            if more_below(bounds.bottom(), visible.bottom()) {
                paint(bounds, visible, window, cx);
            }
        },
    );
    // Without the inset it would be laid out below the content, not over it.
    div().relative().child(content).child(over.absolute().inset_0())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Bounds, Context, IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, Window,
        div, point, px, size,
    };

    use super::{more_below, reveal_correction, when_more};

    struct Clipped {
        content: f32,
        told: Rc<Cell<bool>>,
    }

    impl Render for Clipped {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let told = self.told.clone();
            let content = div().h(px(self.content)).w(px(50.0));
            div().h(px(100.0)).overflow_hidden().child(when_more(content, move |_, _, _, _| told.set(true)))
        }
    }

    #[gpui_kit::test]
    async fn only_what_does_not_fit_is_said_to_go_on(cx: &mut TestAppContext) {
        cx.update(crate::app::init_ui);
        for (content, goes_on) in [(60.0, false), (100.0, false), (140.0, true)] {
            let told = Rc::new(Cell::new(false));
            let seen = told.clone();
            let (window, _) = cx
                .update(|cx| {
                    gpui_kit::open_window(Default::default(), cx, move |_, cx| cx.new(|_| Clipped { content, told }))
                })
                .await
                .expect("a test window");
            cx.update_window(window, |_, window, cx| window.render_frame(cx)).expect("open");
            assert_eq!(seen.get(), goes_on, "{content} px of content in 100 px");
        }
    }

    #[test]
    fn it_scrolls_no_further_than_needed() {
        let part = |top: f32, height: f32| Bounds::new(point(px(0.0), px(top)), size(px(100.0), px(height)));
        let view = part(100.0, 400.0);
        let by = |top, height| reveal_correction(part(top, height), view, px(10.0)).as_f32();
        assert_eq!(by(200.0, 50.0), 0.0);
        assert_eq!(by(90.0, 50.0), 20.0);
        assert_eq!(by(480.0, 50.0), -40.0);
        // Taller than the view: its beginning is what matters.
        assert_eq!(by(200.0, 900.0), -90.0);
    }

    #[test]
    fn the_fade_is_only_there_while_something_is_hidden() {
        assert!(more_below(px(600.0), px(500.0)));
        assert!(!more_below(px(500.0), px(500.0)));
        assert!(!more_below(px(300.0), px(500.0)));
    }
}
