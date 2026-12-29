//! The shape of the folder: the outline with its tab, the cut along the seam and
//! the rounding. Plain numbers in design pixels, so that it can be tested.

/// The radius of a corner of the folder, and of one at a gap between pieces.
pub const CORNER: f32 = 21.0;
pub const GAP_CORNER: f32 = 9.0;
/// How far the pieces stand apart where one is on another PC.
pub const APART: f32 = 26.0;

/// Where the folder lies. The tab reaches from `top` to `body` and is `tab`
/// wide before it slopes down at 45 degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub body: f32,
    pub bottom: f32,
    pub tab: f32,
}

impl Frame {
    pub fn body_height(&self) -> f32 {
        self.bottom - self.body
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }
}

/// How the seam lies in the folder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pose {
    /// At 72 degrees; it passes through the body at `at` of the width.
    Steep { at: f32 },
    /// At 20 degrees or less, so that it always ends at the two sides.
    Flat,
}

/// The line of the seam: it rises to the right through `x`, `y`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub x: f32,
    pub y: f32,
    /// To the horizontal, in radians.
    pub angle: f32,
    pub length: f32,
}

impl Line {
    pub fn of(frame: Frame, pose: Pose) -> Self {
        let y = (frame.body + frame.bottom) / 2.0;
        let height = frame.body_height();
        match pose {
            Pose::Steep { at } => {
                let angle = 72.0_f32.to_radians();
                Self { x: frame.left + frame.width() * at, y, angle, length: height / angle.sin() }
            }
            Pose::Flat => {
                let angle = (0.364_f32.min(0.78 * height / frame.width().max(1.0))).atan();
                Self { x: (frame.left + frame.right) / 2.0, y, angle, length: frame.width() / angle.cos() }
            }
        }
    }

    /// One pixel along the line, from its lower end to its upper one.
    pub fn along(&self) -> (f32, f32) {
        (self.angle.cos(), -self.angle.sin())
    }

    /// The point `distance` from the middle along the line.
    pub fn point(&self, distance: f32) -> (f32, f32) {
        let (x, y) = self.along();
        (self.x + x * distance, self.y + y * distance)
    }

    /// Where the line is at the height `y`; only for a line that is not level.
    pub fn x_at(&self, y: f32) -> f32 {
        self.x + (self.y - y) / self.angle.tan()
    }

    /// Where the line is at `x`.
    #[cfg(test)]
    pub fn y_at(&self, x: f32) -> f32 {
        self.y - (x - self.x) * self.angle.tan()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Corner {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
}

fn corner(x: f32, y: f32, radius: f32) -> Corner {
    Corner { x, y, radius }
}

/// The three corners of the tab.
fn tab(f: Frame) -> [Corner; 3] {
    // It never reaches past the right side, however long the name is.
    let width = f.tab.min(f.width() - (f.body - f.top)).max(0.0);
    [
        corner(f.left, f.top, CORNER),
        corner(f.left + width, f.top, CORNER),
        corner(f.left + width + (f.body - f.top), f.body, CORNER),
    ]
}

/// The folder in one piece.
pub fn whole(f: Frame) -> Vec<Corner> {
    let mut corners = tab(f).to_vec();
    corners.extend([corner(f.right, f.body, CORNER), corner(f.right, f.bottom, CORNER)]);
    corners.push(corner(f.left, f.bottom, CORNER));
    corners
}

/// The folder cut along `line`: the old piece, with the tab, and the new one.
/// `gap` is measured across the cut. It holds for every angle, so the seam can
/// turn from one pose to the other.
pub fn pieces(f: Frame, line: Line, gap: f32) -> [Vec<Corner>; 2] {
    // The tab may not run into the cut.
    let slope = f.body - f.top;
    let clear = line.x_at(f.body) - gap / 2.0 / line.angle.sin() - slope - CORNER;
    let outline = whole(Frame { tab: f.tab.min((clear - f.left).max(0.0)), ..f });
    [side(&outline, line, -1.0, gap), side(&outline, line, 1.0, gap)]
}

/// What of an outline lies on one side of the line, half a gap away from it.
/// `sign` is -1 for the upper left and 1 for the lower right.
fn side(outline: &[Corner], line: Line, sign: f32, gap: f32) -> Vec<Corner> {
    let radius = GAP_CORNER.min(gap * 0.4);
    let (nx, ny) = (line.angle.sin() * sign, line.angle.cos() * sign);
    // How far past the cut a point is; what is negative is cut off.
    let past = |c: &Corner| (c.x - line.x) * nx + (c.y - line.y) * ny - gap / 2.0;
    let mut out = Vec::with_capacity(outline.len() + 2);
    for (at, here) in outline.iter().enumerate() {
        let next = &outline[(at + 1) % outline.len()];
        let (from, to) = (past(here), past(next));
        if from >= 0.0 {
            out.push(*here);
        }
        if (from >= 0.0) != (to >= 0.0) {
            let part = from / (from - to);
            out.push(corner(here.x + (next.x - here.x) * part, here.y + (next.y - here.y) * part, radius));
        }
    }
    out
}

/// Everything that decides how the folder is painted at rest, so that one can
/// become another: another pose, another page, or a row of Home.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub frame: Frame,
    /// Where the seam passes the middle of the body, as a share of the width.
    at: f32,
    /// To the horizontal, in radians.
    angle: f32,
    /// 0 with the stitches of the steep seam, 1 with those of the flat one.
    pub flat: f32,
    pub gap: f32,
    /// 0 two pieces, 1 one.
    pub whole: f32,
}

impl Shape {
    pub fn of(frame: Frame, pose: Pose, gap: f32, whole: f32) -> Self {
        let line = Line::of(frame, pose);
        let at = (line.x - frame.left) / frame.width().max(1.0);
        Self { frame, at, angle: line.angle, flat: if pose == Pose::Flat { 1.0 } else { 0.0 }, gap, whole }
    }

    /// A row of Home, which grows into a folder: a box with next to no tab.
    pub fn row(left: f32, right: f32, top: f32, bottom: f32) -> Self {
        let frame = Frame { left: left + 0.5, right: right - 0.5, top: top + 0.5, body: top + 1.5, bottom, tab: 200.0 };
        Self::of(Frame { bottom: bottom - 0.5, ..frame }, Pose::Steep { at: 0.5 }, 0.0, 1.0)
    }

    pub fn line(&self) -> Line {
        let f = self.frame;
        let length = (f.body_height() / self.angle.sin()).min(f.width() / self.angle.cos());
        Line { x: f.left + f.width() * self.at, y: (f.body + f.bottom) / 2.0, angle: self.angle, length }
    }

    /// The shape that has gone `part` of the way to another one.
    pub fn toward(self, to: Self, part: f32) -> Self {
        let mix = |from: f32, to: f32| from + (to - from) * part;
        let (a, b) = (self.frame, to.frame);
        Self {
            frame: Frame {
                left: mix(a.left, b.left),
                right: mix(a.right, b.right),
                top: mix(a.top, b.top),
                body: mix(a.body, b.body),
                bottom: mix(a.bottom, b.bottom),
                tab: mix(a.tab, b.tab),
            },
            at: mix(self.at, to.at),
            angle: mix(self.angle, to.angle),
            flat: mix(self.flat, to.flat),
            gap: mix(self.gap, to.gap),
            whole: mix(self.whole, to.whole),
        }
    }
}

/// A step of a rounded outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    /// A circular arc; `sweep` as in SVG.
    Arc {
        radius: f32,
        sweep: bool,
        x: f32,
        y: f32,
    },
}

/// Every corner rounded with its radius, with less where the two edges are too
/// short for it. The outline ends where it began.
pub fn rounded(corners: &[Corner]) -> Vec<Segment> {
    let count = corners.len();
    let mut out = Vec::with_capacity(count * 2);
    for (at, here) in corners.iter().enumerate() {
        let before = corners[(at + count - 1) % count];
        let after = corners[(at + 1) % count];
        let toward = |other: Corner| {
            let (dx, dy) = (other.x - here.x, other.y - here.y);
            let length = dx.hypot(dy).max(f32::EPSILON);
            (dx / length, dy / length, length)
        };
        let ((ux, uy, first), (vx, vy, second)) = (toward(before), toward(after));
        let angle = (ux * vx + uy * vy).clamp(-1.0, 1.0).acos();
        let half = (angle / 2.0).tan().max(0.001);
        // How far from the corner the arc begins.
        let reach = (here.radius / half).min(first / 2.0).min(second / 2.0).max(0.0);
        let radius = reach * half;
        let (x, y) = (here.x + ux * reach, here.y + uy * reach);
        out.push(if at == 0 { Segment::Move(x, y) } else { Segment::Line(x, y) });
        if radius > 0.1 {
            let sweep = ux * vy - uy * vx < 0.0;
            out.push(Segment::Arc { radius, sweep, x: here.x + vx * reach, y: here.y + vy * reach });
        }
    }
    out
}

/// Whether a point lies inside, taking the corners as sharp.
pub fn contains(corners: &[Corner], x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut before = match corners.last() {
        Some(last) => *last,
        None => return false,
    };
    for &here in corners {
        if (here.y > y) != (before.y > y) && x < here.x + (y - here.y) / (before.y - here.y) * (before.x - here.x) {
            inside = !inside;
        }
        before = here;
    }
    inside
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::{Frame, Line, Pose, Segment, Shape, contains, pieces, rounded, whole};

    /// The window at its start, at its smallest and large, without the edges.
    const FRAMES: [Frame; 3] = [
        Frame { left: 40.5, right: 1079.5, top: 52.5, body: 120.5, bottom: 551.5, tab: 270.0 },
        Frame { left: 24.5, right: 735.5, top: 48.5, body: 108.5, bottom: 420.5, tab: 270.0 },
        Frame { left: 280.5, right: 1639.5, top: 52.5, body: 120.5, bottom: 680.5, tab: 336.0 },
    ];
    const POSES: [Pose; 3] = [Pose::Steep { at: 0.5 }, Pose::Steep { at: 0.6 }, Pose::Flat];

    #[test]
    fn the_tab_slopes_at_45_degrees() {
        for frame in FRAMES {
            let corners = whole(frame);
            let (top, down) = (corners[1], corners[2]);
            assert!((down.x - top.x - (down.y - top.y)).abs() < 0.01);
            assert_eq!((corners[0].x, corners[3].x), (frame.left, frame.right));
        }
    }

    #[test]
    fn the_cut_is_shared_and_stays_inside_the_folder() {
        for frame in FRAMES {
            for pose in POSES {
                let line = Line::of(frame, pose);
                for gap in [0.0, 26.0] {
                    let [old, new] = pieces(frame, line, gap);
                    for corner in old.iter().chain(&new) {
                        assert!(corner.x >= frame.left - 0.01 && corner.x <= frame.right + 0.01, "{pose:?} {corner:?}");
                        assert!(corner.y >= frame.top - 0.01 && corner.y <= frame.bottom + 0.01, "{pose:?} {corner:?}");
                    }
                    // Each piece has its own points, and none of the other's.
                    let middle = (frame.left + 60.0, frame.body + 40.0);
                    assert!(contains(&old, middle.0, middle.1), "{pose:?}");
                    assert!(!contains(&new, middle.0, middle.1));
                    let far = (frame.right - 60.0, frame.bottom - 40.0);
                    assert!(contains(&new, far.0, far.1), "{pose:?}");
                    assert!(!contains(&old, far.0, far.1));
                    // The middle of the seam belongs to nobody when apart.
                    if gap > 0.0 {
                        let (x, y) = line.point(0.0);
                        assert!(!contains(&old, x, y) && !contains(&new, x, y));
                    }
                }
            }
        }
    }

    #[test]
    fn a_flat_seam_ends_at_the_two_sides() {
        for frame in FRAMES {
            let line = Line::of(frame, Pose::Flat);
            assert!(line.angle.to_degrees() <= 20.01);
            for x in [frame.left, frame.right] {
                let y = line.y_at(x);
                assert!(y > frame.body && y < frame.bottom, "{y} in {frame:?}");
            }
        }
    }

    #[test]
    fn a_steep_seam_ends_at_top_and_bottom_through_its_place() {
        let frame = FRAMES[0];
        let line = Line::of(frame, Pose::Steep { at: 0.5 });
        let (low, high) = (line.point(-line.length / 2.0), line.point(line.length / 2.0));
        assert!((low.1 - frame.bottom).abs() < 0.01 && (high.1 - frame.body).abs() < 0.01);
        assert!(low.0 < high.0);
        assert!((line.x - (frame.left + frame.right) / 2.0).abs() < 0.01);
    }

    #[test]
    fn rounding_gives_way_where_edges_are_short() {
        let frame = Frame { left: 0.0, right: 120.0, top: 0.0, body: 20.0, bottom: 44.0, tab: 40.0 };
        let steps = rounded(&whole(frame));
        let mut radii = steps.iter().filter_map(|step| match step {
            Segment::Arc { radius, .. } => Some(*radius),
            _ => None,
        });
        assert!(radii.all(|radius| radius <= 21.01));
        assert!(matches!(steps[0], Segment::Move(..)));
    }

    #[test]
    fn the_pieces_share_the_outline_of_the_whole_and_the_line() {
        let [old, new] = pieces(FRAMES[0], Line::of(FRAMES[0], POSES[0]), 0.0);
        // Three of the tab, two at the cut and one at the lower left; four.
        assert_eq!((old.len(), new.len()), (6, 4));
        let sharp = |corner: &&super::Corner| corner.radius == 0.0;
        assert_eq!((old.iter().filter(sharp).count(), new.iter().filter(sharp).count()), (2, 2));
        let [old, new] = pieces(FRAMES[0], Line::of(FRAMES[0], POSES[2]), 26.0);
        assert_eq!((old.len(), new.len()), (6, 4));
        assert!(new.iter().filter(|corner| corner.radius == 9.0).count() == 2);
    }

    #[test]
    fn a_long_name_ends_before_the_cut() {
        let frame = Frame { tab: 900.0, ..FRAMES[0] };
        let line = Line::of(frame, POSES[0]);
        let [old, _] = pieces(frame, line, 0.0);
        assert!(old[2].x < line.x_at(frame.body));
    }

    #[test]
    fn one_shape_becomes_another() {
        for (from, to) in [(POSES[0], POSES[2]), (POSES[2], POSES[1])] {
            let (from, to) = (Shape::of(FRAMES[0], from, 0.0, 0.0), Shape::of(FRAMES[1], to, 26.0, 0.0));
            assert_eq!(from.toward(to, 0.0), from);
            for part in [0.25, 0.5, 0.75] {
                let between = from.toward(to, part);
                let [old, new] = pieces(between.frame, between.line(), between.gap);
                assert!(old.len() >= 3 && new.len() >= 3, "{part}");
            }
            let line = to.line();
            let wanted = Line::of(FRAMES[1], if to.flat == 1.0 { POSES[2] } else { POSES[1] });
            assert!((line.length - wanted.length).abs() < 0.1 && (line.x - wanted.x).abs() < 0.1);
        }
        let row = Shape::row(40.0, 1080.0, 136.0, 204.0);
        assert_eq!((row.frame.left, row.frame.bottom, row.whole), (40.5, 203.5, 1.0));
    }
}
