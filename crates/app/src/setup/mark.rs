//! The logo of the setup window: two pieces of a folder that lie apart, come
//! together and are sewn, the same way work is shown in the app. Uninstalling
//! opens the seam again. Drawn in the 48 units of `assets/logo.svg`.

use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::motion;
use crate::theme::{Tokens, dp, tokens};

/// Where the four stitches are on the seam, how long and wide they are.
const STITCHES: [f32; 4] = [-13.5, -4.5, 4.5, 13.5];
const LENGTH: f32 = 13.8;
const WIDTH: f32 = 4.0;
const CORNER: f32 = 1.2;
/// The thread runs from one end of the seam to the other.
const HALF: f32 = 21.5;
/// The middle of the seam and its slope.
const MIDDLE: (f32, f32) = (24.0, 26.0);
const COS: f32 = 0.894_427;
const SIN: f32 = -0.447_214;
/// How far a piece lies from its place when they are apart.
const APART: (f32, f32) = (1.1, 2.2);
/// How much of a circle's radius a corner's handles take.
const ROUND: f32 = 0.5523;

const BIG: f32 = 216.0;
const SMALL: f32 = 84.0;

/// What the logo is to look like.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// The two pieces lie apart, without stitches.
    pub apart: bool,
    /// Two pieces of a folder being worked on, not the finished logo.
    pub working: bool,
    pub small: bool,
    /// How far the thread has come, from 0 to 1.
    pub thread: f32,
}

/// One value on its way to another.
#[derive(Debug, Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    since: Instant,
    takes: Duration,
}

impl Tween {
    fn still(value: f32, takes: u64) -> Self {
        Self { from: value, to: value, since: Instant::now(), takes: Duration::from_millis(takes) }
    }

    fn at(&self, now: Instant) -> f32 {
        let part = now.saturating_duration_since(self.since).as_secs_f32() / self.takes.as_secs_f32();
        self.from + (self.to - self.from) * motion::ease_out(part)
    }

    fn aim(&mut self, to: f32, reduced: bool, now: Instant) {
        if reduced {
            (self.from, self.to) = (to, to);
        } else if to != self.to {
            (self.from, self.to, self.since) = (self.at(now), to, now);
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.from != self.to && now.saturating_duration_since(self.since) < self.takes
    }
}

/// The logo as it was last drawn.
#[derive(Debug, Clone, Copy)]
pub struct Mark {
    apart: Tween,
    working: Tween,
    stitched: Tween,
    small: Tween,
    look: Look,
}

impl Mark {
    pub fn new(look: Look) -> Self {
        let value = |on: bool| if on { 1.0 } else { 0.0 };
        Self {
            apart: Tween::still(value(look.apart), 700),
            working: Tween::still(value(look.working), 600),
            stitched: Tween::still(value(!look.apart), 300),
            small: Tween::still(value(look.small), 450),
            look,
        }
    }

    /// The element for this frame, and whether another one is needed. `lack` is
    /// how much lower than planned the window is: the logo gives way first, so
    /// that what is to be read and decided stays in view.
    pub fn draw(&mut self, look: Look, lack: f32, cx: &App) -> (impl IntoElement + use<>, bool) {
        let now = Instant::now();
        let reduced = cx.reduce_motion();
        let value = |on: bool| if on { 1.0 } else { 0.0 };
        self.apart.aim(value(look.apart), reduced, now);
        self.working.aim(value(look.working), reduced, now);
        self.stitched.aim(value(!look.apart), reduced, now);
        self.small.aim(value(look.small), reduced, now);
        self.look = look;
        let tweens = [self.apart, self.working, self.stitched, self.small];
        let moving = tweens.iter().any(|tween| tween.moving(now));
        let [apart, working, stitched, small] = tweens.map(|tween| tween.at(now));
        let big = (BIG - lack.max(0.0)).max(SMALL);
        let size = big + (SMALL - big) * small;
        let t = tokens(cx);
        let thread = look.thread;
        let drawing = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                Frame { bounds, apart, working, stitched, thread, reduced }.paint(&t, window);
            },
        )
        .size_full();
        let element = div()
            .id("logo")
            .flex_none()
            .size(dp(size))
            .mt(dp(36.0 + (12.0 - 36.0) * small))
            .role(Role::Image)
            .aria_label("UDM")
            .child(drawing);
        (element, moving)
    }
}

/// Between two colours, `part` of the way.
fn mix(from: Hsla, to: Hsla, part: f32) -> Hsla {
    let (a, b) = (from.to_rgb(), to.to_rgb());
    let at = |a: f32, b: f32| a + (b - a) * part;
    Rgba { r: at(a.r, b.r), g: at(a.g, b.g), b: at(a.b, b.b), a: at(a.a, b.a) }.into()
}

/// One part of an outline.
#[derive(Clone, Copy)]
enum Part {
    Line(f32, f32),
    Curve([f32; 6]),
}

/// The upper left piece, the old version, from (4, 8).
const UPPER: (f32, f32, [Part; 11]) = (
    4.0,
    8.0,
    [
        Part::Curve([4.0, 5.791, 5.791, 4.0, 8.0, 4.0]),
        Part::Line(15.172, 4.0),
        Part::Curve([15.702, 4.0, 16.211, 4.211, 16.586, 4.586]),
        Part::Line(21.414, 9.414),
        Part::Curve([21.789, 9.789, 22.298, 10.0, 22.828, 10.0]),
        Part::Line(36.0, 10.0),
        Part::Curve([38.209, 10.0, 40.0, 11.791, 40.0, 14.0]),
        Part::Line(40.0, 15.358),
        Part::Curve([40.0, 15.813, 39.744, 16.229, 39.337, 16.432]),
        Part::Line(5.736, 33.232),
        Part::Curve([4.922, 33.64, 3.999, 33.07, 3.999, 32.158]),
    ],
);

/// The lower right piece, the new version, from (8, 36.642).
const LOWER: (f32, f32, [Part; 9]) = (
    8.0,
    36.642,
    [
        Part::Curve([8.0, 36.187, 8.256, 35.772, 8.663, 35.568]),
        Part::Line(42.263, 18.768),
        Part::Curve([43.078, 18.36, 44.0, 18.93, 44.0, 19.842]),
        Part::Line(44.0, 38.0),
        Part::Curve([44.0, 40.209, 42.209, 42.0, 40.0, 42.0]),
        Part::Line(12.0, 42.0),
        Part::Curve([9.791, 42.0, 8.0, 40.209, 8.0, 38.0]),
        Part::Line(8.0, 36.642),
        Part::Line(8.0, 36.642),
    ],
);

struct Frame {
    bounds: Bounds<Pixels>,
    apart: f32,
    working: f32,
    stitched: f32,
    thread: f32,
    reduced: bool,
}

impl Frame {
    fn point(&self, x: f32, y: f32) -> Point<Pixels> {
        let unit = self.bounds.size.width / 48.0;
        self.bounds.origin + point(unit * x, unit * y)
    }

    fn outline(&self, mut path: PathBuilder, from: (f32, f32), parts: &[Part], shift: (f32, f32)) -> PathBuilder {
        let at = |x: f32, y: f32| self.point(x + shift.0, y + shift.1);
        path.move_to(at(from.0, from.1));
        for &part in parts {
            match part {
                Part::Line(x, y) => path.line_to(at(x, y)),
                Part::Curve([ax, ay, bx, by, x, y]) => path.cubic_bezier_to(at(x, y), at(ax, ay), at(bx, by)),
            }
        }
        path.close();
        path
    }

    fn piece(&self, piece: (f32, f32, &[Part]), shift: (f32, f32), fill: Hsla, line: Hsla, window: &mut Window) {
        let (x, y, parts) = piece;
        if let Ok(path) = self.outline(PathBuilder::fill(), (x, y), parts, shift).build() {
            window.paint_path(path, fill);
        }
        let width = self.bounds.size.width / 48.0 * 0.25;
        if let Ok(path) = self.outline(PathBuilder::stroke(width), (x, y), parts, shift).build() {
            window.paint_path(path, line);
        }
    }

    /// A rounded bar given along the seam and across it.
    fn bar(&self, from: f32, to: f32, across: f32, corner: f32, color: Hsla, window: &mut Window) {
        let at = |along: f32, side: f32| {
            self.point(MIDDLE.0 + along * COS - side * SIN, MIDDLE.1 + along * SIN + side * COS)
        };
        let half = across / 2.0;
        let r = corner.min(half).min((to - from) / 2.0).max(0.0);
        let k = r * (1.0 - ROUND);
        let mut path = PathBuilder::fill();
        path.move_to(at(from + r, -half));
        path.line_to(at(to - r, -half));
        path.cubic_bezier_to(at(to, -half + r), at(to - k, -half), at(to, -half + k));
        path.line_to(at(to, half - r));
        path.cubic_bezier_to(at(to - r, half), at(to, half - k), at(to - k, half));
        path.line_to(at(from + r, half));
        path.cubic_bezier_to(at(from, half - r), at(from + k, half), at(from, half - k));
        path.line_to(at(from, -half + r));
        path.cubic_bezier_to(at(from + r, -half), at(from, -half + k), at(from + k, -half));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }

    fn paint(&self, t: &Tokens, window: &mut Window) {
        let w = self.working;
        let clear = t.border_strong.opacity(0.0);
        let line = mix(clear, t.border_strong, w);
        let upper = mix(t.fg, t.piece_old, w);
        let lower = mix(t.fg.opacity(0.45), t.surface, w);
        let shift = (APART.0 * self.apart, APART.1 * self.apart);
        self.piece((UPPER.0, UPPER.1, &UPPER.2), (-shift.0, -shift.1), upper, line, window);
        self.piece((LOWER.0, LOWER.1, &LOWER.2), shift, lower, line, window);
        if self.stitched <= 0.0 {
            return;
        }
        // In the finished logo the stitches are cut out of it.
        let hole = mix(t.bg, t.hole, w).opacity(self.stitched);
        let thread = mix(t.bg, t.accent, w).opacity(self.stitched);
        for at in STITCHES {
            self.bar(at - WIDTH / 2.0, at + WIDTH / 2.0, LENGTH, CORNER, hole, window);
        }
        let reached = -HALF + 2.0 * HALF * self.thread.clamp(0.0, 1.0);
        if self.thread > 0.0 && self.thread < 1.0 {
            self.bar(-HALF, reached, 0.9, 0.0, thread, window);
        }
        for at in STITCHES {
            if let Some(length) = closed(at, reached, self.reduced) {
                self.bar(at - WIDTH / 2.0, at + WIDTH / 2.0, length, CORNER, thread, window);
            }
        }
    }
}

/// How long the stitch at `at` is when the thread has reached `reached`, both
/// along the seam. With reduced motion it is there all at once.
fn closed(at: f32, reached: f32, reduced: bool) -> Option<f32> {
    let part = ((reached - at + 2.0) / 9.0).clamp(0.0, 1.0);
    let part = if reduced { part.floor() } else { part };
    (part > 0.0).then_some(0.9 + 12.9 * (1.0 - (1.0 - part) * (1.0 - part)))
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::{LENGTH, STITCHES, closed};

    #[test]
    fn the_thread_closes_one_stitch_after_the_other() {
        let lengths = |reached| STITCHES.map(|at| closed(at, reached, false));
        assert_eq!(lengths(-21.5), [None; 4]);
        for length in lengths(21.5) {
            assert!((length.expect("sewn") - LENGTH).abs() < 0.01);
        }
        let half = lengths(0.0);
        assert!(half[1].is_some() && half[2].is_none(), "{half:?}");
        assert_eq!(closed(STITCHES[0], STITCHES[0] + 1.0, true), None);
    }
}
