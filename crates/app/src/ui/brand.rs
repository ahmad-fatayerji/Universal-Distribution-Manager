//! The brand mark: two overlapping rounded squares, the old and the new version.
//! Their overlap is what stays. `build.rs` draws the same shape into the icon.

use gpui_kit::*;

use crate::motion;
use crate::theme::tokens;

/// The side of one square and how far the second is moved, as parts of the
/// whole mark.
const SIDE: f32 = 0.66;
const SHIFT: f32 = 1.0 - SIDE;
const CORNER: f32 = 0.16;

fn rounded_square(origin: Point<Pixels>, side: f32, radius: f32) -> Option<Path> {
    let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
    let mut path = PathBuilder::fill();
    path.move_to(at(radius, 0.));
    path.line_to(at(side - radius, 0.));
    path.curve_to(at(side, radius), at(side, 0.));
    path.line_to(at(side, side - radius));
    path.curve_to(at(side - radius, side), at(side, side));
    path.line_to(at(radius, side));
    path.curve_to(at(0., side - radius), at(0., side));
    path.line_to(at(0., radius));
    path.curve_to(at(radius, 0.), at(0., 0.));
    path.close();
    path.build().ok()
}

/// Large and faint behind a page, inset from the bottom right, as Veil's mark.
/// Two washes of the same tint, so the overlap is the darker part.
pub fn watermark() -> impl IntoElement {
    let mark = canvas(
        |_, _, cx| tokens(cx).watermark().opacity(0.75),
        |bounds: Bounds<Pixels>, tint, window, _| {
            let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
            let size = (height * 0.86).min(width * 0.7);
            let left = width - size - (width * 0.04);
            let top = (height - size) / 2.;
            let origin = bounds.origin + point(px(left), px(top));
            for moved in [0., SHIFT * size] {
                let corner = origin + point(px(moved), px(moved));
                if let Some(square) = rounded_square(corner, SIDE * size, CORNER * size) {
                    window.paint_path(square, tint);
                }
            }
        },
    )
    .size_full();
    motion::fade_in("watermark", div().absolute().inset_0().child(mark))
}
