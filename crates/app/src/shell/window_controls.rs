//! Minimize, maximize and close, drawn as Veil draws them. On Windows they are
//! hit-test areas, so the system runs them and offers its snap layouts.

use gpui_kit::TestSupportExt as _;
use gpui_kit::*;

use crate::theme::tokens;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Glyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

pub fn window_controls(window: &Window, cx: &App) -> Div {
    let middle = if window.is_maximized() { Glyph::Restore } else { Glyph::Maximize };
    div()
        .flex()
        .flex_none()
        .h_full()
        .child(button(Glyph::Minimize, cx))
        .child(button(middle, cx))
        .child(button(Glyph::Close, cx))
}

/// For a window of one size: no maximize. `closable` is false while closing
/// would leave something half done.
pub fn minimize_and_close(closable: bool, cx: &App) -> Div {
    let buttons = div().flex().flex_none().h_full().child(button(Glyph::Minimize, cx));
    if closable {
        return buttons.child(button(Glyph::Close, cx));
    }
    let ink = tokens(cx).fg_faint;
    buttons.child(
        div().w(px(46.)).h_full().flex().items_center().justify_center().text_color(ink).child(strokes(Glyph::Close)),
    )
}

fn button(glyph: Glyph, cx: &App) -> impl IntoElement {
    let t = tokens(cx);
    let (name, area) = match glyph {
        Glyph::Minimize => ("Minimize", WindowControlArea::Min),
        Glyph::Maximize => ("Maximize", WindowControlArea::Max),
        Glyph::Restore => ("Restore", WindowControlArea::Max),
        Glyph::Close => ("Close window", WindowControlArea::Close),
    };
    let close = glyph == Glyph::Close;
    let (hover, pressed, ink) = (
        if close { t.caption_close } else { t.hover },
        if close { t.caption_close } else { t.pressed },
        if close { t.on_caption_close } else { t.fg },
    );
    let button = div()
        .id(name)
        .role(Role::Button)
        .aria_label(name)
        .w(px(46.))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .hover(move |s| s.bg(hover).text_color(ink))
        .active(move |s| s.bg(pressed))
        .window_control_area(area)
        .child(strokes(glyph))
        .test_support();
    #[cfg(not(windows))]
    let button = button.on_click(move |_, window, _| match glyph {
        Glyph::Minimize => window.minimize_window(),
        Glyph::Maximize | Glyph::Restore => window.zoom_window(),
        Glyph::Close => window.remove_window(),
    });
    button
}

/// 10 by 10 strokes in the text colour.
fn strokes(glyph: Glyph) -> impl IntoElement {
    canvas(
        |_, window, _| window.text_style().color,
        move |bounds: Bounds<Pixels>, color, window, _| {
            let o = bounds.origin;
            let at = |x: f32, y: f32| point(o.x + px(x), o.y + px(y));
            let mut path = PathBuilder::stroke(px(1.));
            let mut lines = |points: &[(f32, f32)]| {
                if let Some(((x, y), rest)) = points.split_first() {
                    path.move_to(at(*x, *y));
                    for (x, y) in rest {
                        path.line_to(at(*x, *y));
                    }
                }
            };
            match glyph {
                Glyph::Minimize => lines(&[(0., 5.5), (10., 5.5)]),
                Glyph::Maximize => lines(&[(0.5, 0.5), (9.5, 0.5), (9.5, 9.5), (0.5, 9.5), (0.5, 0.5)]),
                Glyph::Restore => {
                    lines(&[(2.5, 2.5), (2.5, 0.5), (9.5, 0.5), (9.5, 7.5), (7.5, 7.5)]);
                    lines(&[(0.5, 2.5), (7.5, 2.5), (7.5, 9.5), (0.5, 9.5), (0.5, 2.5)]);
                }
                Glyph::Close => {
                    lines(&[(0., 0.), (10., 10.)]);
                    lines(&[(10., 0.), (0., 10.)]);
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(10.))
}
