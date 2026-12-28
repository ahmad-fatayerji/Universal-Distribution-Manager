//! The shape of the folder: the outline with its tab, the cut along the seam and
//! the rounding. Plain numbers in design pixels, so that it can be tested.

/// The radius of a corner of the folder, and of one at a gap between pieces.
pub const CORNER: f32 = 21.0;
pub const GAP_CORNER: f32 = 9.0;
/// How far the pieces of two devices stand apart.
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

/// The folder cut along the seam: the old piece, with the tab, and the new one.
/// `gap` is measured across the cut.
pub fn pieces(f: Frame, line: Line, pose: Pose, gap: f32) -> [Vec<Corner>; 2] {
    let inner = if gap > 0.0 { GAP_CORNER.min(gap * 0.4) } else { 0.0 };
    let mut old = tab(f).to_vec();
    let new = match pose {
        Pose::Steep { .. } => {
            let shift = gap / 2.0 / line.angle.sin();
            let (top, bottom) = (line.x_at(f.body), line.x_at(f.bottom));
            // The tab may not run into the cut.
            let room = top - shift - (f.body - f.top) - CORNER;
            if old[1].x > room {
                old[1].x = room;
                old[2].x = room + (f.body - f.top);
            }
            old.extend([
                corner(top - shift, f.body, inner),
                corner(bottom - shift, f.bottom, inner),
                corner(f.left, f.bottom, CORNER),
            ]);
            vec![
                corner(top + shift, f.body, inner),
                corner(f.right, f.body, CORNER),
                corner(f.right, f.bottom, CORNER),
                corner(bottom + shift, f.bottom, inner),
            ]
        }
        Pose::Flat => {
            let shift = gap / 2.0 / line.angle.cos();
            let (left, right) = (line.y_at(f.left), line.y_at(f.right));
            old.extend([
                corner(f.right, f.body, CORNER),
                corner(f.right, right - shift, inner),
                corner(f.left, left - shift, inner),
            ]);
            vec![
                corner(f.left, left + shift, inner),
                corner(f.right, right + shift, inner),
                corner(f.right, f.bottom, CORNER),
                corner(f.left, f.bottom, CORNER),
            ]
        }
    };
    [old, new]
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
    use super::{Frame, Line, Pose, Segment, contains, pieces, rounded, whole};

    /// The window at its start, at its smallest and large, without the edges.
    const FRAMES: [Frame; 3] = [
        Frame { left: 40.5, right: 1079.5, top: 52.5, body: 120.5, bottom: 551.5, tab: 270.0 },
        Frame { left: 24.5, right: 735.5, top: 48.5, body: 108.5, bottom: 420.5, tab: 270.0 },
        Frame { left: 280.5, right: 1639.5, top: 52.5, body: 120.5, bottom: 680.5, tab: 336.0 },
    ];
    const POSES: [Pose; 3] = [Pose::Steep { at: 0.5 }, Pose::Steep { at: 0.39 }, Pose::Flat];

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
                    let [old, new] = pieces(frame, line, pose, gap);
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
}
