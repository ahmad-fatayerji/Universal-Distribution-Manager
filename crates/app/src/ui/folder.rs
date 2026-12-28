//! The folder: one painted surface with a tab, whole or cut along its seam into
//! the old piece and the new one. `geometry` has its shape, `seam` what closes
//! the cut.

mod geometry;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub use geometry::Pose;
use geometry::{APART, Corner, Frame, Line, Segment, contains, pieces, rounded, whole};

use crate::theme::{Tokens, dp, tokens};
use crate::ui::room::Room;
use crate::ui::seam::{Drawn, SeamMotion, SeamState, Stitching, breath};

/// How long the pieces take to move apart or together.
const PARTING: Duration = Duration::from_millis(380);

type Act = Rc<dyn Fn(&mut Window, &mut App)>;
type Dropped = Rc<dyn Fn(&ExternalPaths, &mut Window, &mut App)>;

/// What stands in one piece of a cut folder. Controls inside a piece that is
/// itself a button go into [`own_click`], or their click is the piece's as well.
pub struct Piece {
    content: AnyElement,
    name: Option<SharedString>,
    on_click: Option<Act>,
    on_drop: Option<Dropped>,
}

impl Piece {
    pub fn new(content: impl IntoElement) -> Self {
        Self { content: content.into_any_element(), name: None, on_click: None, on_drop: None }
    }

    /// The whole piece is a button, `name` saying everything on it.
    pub fn button(mut self, name: impl Into<SharedString>, act: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.name = Some(name.into());
        self.on_click = Some(Rc::new(act));
        self
    }

    /// Files can be dropped on the piece.
    pub fn on_drop(mut self, take: impl Fn(&ExternalPaths, &mut Window, &mut App) + 'static) -> Self {
        self.on_drop = Some(Rc::new(take));
        self
    }
}

/// Keeps the click on a control from also being one on the piece it lies on.
pub fn own_click(control: impl IntoElement) -> Div {
    div().flex().occlude().child(control)
}

enum Inside {
    Whole(Option<AnyElement>),
    Pieces([Piece; 2]),
}

#[derive(IntoElement)]
pub struct FolderSurface {
    id: ElementId,
    room: Room,
    tab: Option<AnyElement>,
    tab_min: f32,
    commands: Option<AnyElement>,
    pose: Pose,
    seam: SeamState,
    apart: bool,
    lit: bool,
    work: SharedString,
    text: Option<f32>,
    inside: Inside,
}

impl FolderSurface {
    pub fn new(id: impl Into<ElementId>, room: Room) -> Self {
        Self {
            id: id.into(),
            room,
            tab: None,
            tab_min: 270.0,
            commands: None,
            pose: Pose::Steep { at: 0.5 },
            seam: SeamState::None,
            apart: false,
            lit: false,
            work: "Working".into(),
            text: None,
            inside: Inside::Whole(None),
        }
    }

    /// What stands in the tab: the way back, the name, a second line.
    pub fn tab(mut self, tab: impl IntoElement) -> Self {
        self.tab = Some(tab.into_any_element());
        self
    }

    pub fn tab_min(mut self, width: f32) -> Self {
        self.tab_min = width;
        self
    }

    /// What stands right of the tab, on the window.
    pub fn commands(mut self, commands: impl IntoElement) -> Self {
        self.commands = Some(commands.into_any_element());
        self
    }

    pub fn pose(mut self, pose: Pose) -> Self {
        self.pose = pose;
        self
    }

    /// How the seam of a cut folder is.
    pub fn seam(mut self, seam: SeamState) -> Self {
        self.seam = seam;
        self
    }

    /// The two pieces belong to two devices.
    pub fn apart(mut self, apart: bool) -> Self {
        self.apart = apart;
        self
    }

    /// Waiting stitches in the accent: something is being sent.
    pub fn lit(mut self, lit: bool) -> Self {
        self.lit = lit;
        self
    }

    /// What the seam is doing, for screen readers.
    pub fn work(mut self, name: impl Into<SharedString>) -> Self {
        self.work = name.into();
        self
    }

    /// Where the old piece's text begins, if not on the room's text line.
    pub fn text_line(mut self, text: f32) -> Self {
        self.text = Some(text);
        self
    }

    /// One piece, with whatever stands in it.
    pub fn whole(mut self, body: impl IntoElement) -> Self {
        self.inside = Inside::Whole(Some(body.into_any_element()));
        self
    }

    /// Cut in two: the old or installed version, and the new one.
    pub fn pieces(mut self, old: Piece, new: Piece) -> Self {
        self.inside = Inside::Pieces([old, new]);
        self
    }
}

/// What is kept from one frame to the next.
struct State {
    motion: SeamMotion,
    started: Instant,
    gap: (f32, f32, Instant),
    hovered: Option<usize>,
    pressed: Option<usize>,
    tab: Rc<Cell<Pixels>>,
    /// The pieces as last painted, in window coordinates, for drops.
    shapes: Rc<RefCell<Vec<Vec<Corner>>>>,
}

impl State {
    fn new(gap: f32) -> Self {
        let now = Instant::now();
        Self {
            motion: SeamMotion::new(now),
            started: now,
            gap: (gap, gap, now),
            hovered: None,
            pressed: None,
            tab: Rc::default(),
            shapes: Rc::default(),
        }
    }

    /// The gap now, on its way to `wanted`, and whether it still moves.
    fn gap(&mut self, wanted: f32, reduced: bool, now: Instant) -> (f32, bool) {
        let at = |(from, to, since): (f32, f32, Instant)| {
            let done = (now.saturating_duration_since(since).as_secs_f32() / PARTING.as_secs_f32()).clamp(0.0, 1.0);
            from + (to - from) * (1.0 - (1.0 - done).powi(4))
        };
        if reduced {
            self.gap = (wanted, wanted, now);
        } else if self.gap.1 != wanted {
            self.gap = (at(self.gap), wanted, now);
        }
        let now_at = at(self.gap);
        (now_at, (now_at - wanted).abs() > 0.05)
    }
}

impl RenderOnce for FolderSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, room, tab, tab_min, commands, pose, seam, apart, lit, work, text, inside } = self;
        let wanted_gap = if apart { APART } else { 0.0 };
        let state = window.use_keyed_state(id.clone(), cx, move |_, _| State::new(wanted_gap));
        let (tab_cell, shapes) = {
            let state = state.read(cx);
            (state.tab.clone(), state.shapes.clone())
        };
        let measured = tab_cell.clone();
        let tab = div()
            .relative()
            .flex_none()
            .max_w(relative(0.62))
            .min_w(dp(tab_min))
            .h_full()
            .flex()
            .items_center()
            .child(canvas(move |bounds, _, _| measured.set(bounds.size.width), |_, _, _, _| {}).absolute().inset_0())
            .children(tab);
        let commands = commands.map(|commands| {
            div().ml_auto().pl(dp(room.gap)).flex().flex_none().items_center().gap(dp(12.0)).child(commands)
        });
        let row = div().flex().flex_none().h(dp(room.tab_row())).child(tab).children(commands);

        let mut clicks: [Option<Act>; 2] = [None, None];
        let mut drops: [Option<Dropped>; 2] = [None, None];
        let mut focus: [Option<FocusHandle>; 2] = [None, None];
        let cut = matches!(inside, Inside::Pieces(_));
        let body = div().relative().flex_1().min_h_0();
        let body = match inside {
            Inside::Whole(content) => body.children(content),
            Inside::Pieces(both) => {
                let mut layers = Vec::with_capacity(2);
                for (at, piece) in both.into_iter().enumerate() {
                    let Piece { content, name, on_click, on_drop } = piece;
                    clicks[at] = on_click.clone();
                    drops[at] = on_drop;
                    let block = match on_click {
                        Some(act) => {
                            let handle = window
                                .use_keyed_state(ElementId::from((id.clone(), format!("piece-{at}"))), cx, |_, cx| {
                                    cx.focus_handle().tab_stop(true)
                                })
                                .read(cx)
                                .clone();
                            focus[at] = Some(handle.clone());
                            div()
                                .id(("piece", at))
                                .role(Role::Button)
                                .when_some(name, |block, name| block.aria_label(name))
                                .track_focus(&handle)
                                .max_w_full()
                                // The pointer is answered by the shape of the piece.
                                .on_click(move |event, window, cx| {
                                    if matches!(event, ClickEvent::Keyboard(_)) {
                                        act(window, cx);
                                    }
                                })
                                .child(content)
                                .test_support()
                                .into_any_element()
                        }
                        None => div().max_w_full().child(content).into_any_element(),
                    };
                    layers.push(place(at, pose, &room, text, block));
                }
                body.children(layers)
            }
        };

        let paint = Paint {
            state: state.clone(),
            room,
            pose,
            seam,
            gap: wanted_gap,
            cut,
            lit,
            clickable: [clicks[0].is_some(), clicks[1].is_some()],
            droppable: [drops[0].is_some(), drops[1].is_some()],
            focus,
        };
        let surface = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                paint.run(bounds, window, cx);
                pointer(&paint.state, clicks, hitbox, window);
            },
        )
        .absolute()
        .inset_0();
        let amount = seam.amount().map(|amount| {
            div()
                .id("seam")
                .role(Role::ProgressIndicator)
                .aria_label(work)
                .aria_numeric_value(f64::from((amount * 100.0).floor()))
                .absolute()
                .size_0()
                .test_support()
        });
        let takes_drops = drops.iter().any(Option::is_some);
        div()
            .id(id)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(surface)
            .child(row)
            .child(body)
            .children(amount)
            .when(takes_drops, |surface| {
                surface.on_drop(move |paths: &ExternalPaths, window, cx| {
                    let at = window.mouse_position();
                    let piece = piece_at(&shapes.borrow(), at);
                    // Beside the pieces it goes on to the window.
                    if let Some(take) = piece.and_then(|piece| drops[piece].as_ref()) {
                        cx.stop_propagation();
                        take(paths, window, cx);
                    }
                })
            })
            .test_support()
    }
}

/// Where a piece's block stands in the body.
fn place(at: usize, pose: Pose, room: &Room, text: Option<f32>, block: AnyElement) -> Div {
    let text = text.unwrap_or(room.text);
    let centred = || div().absolute().top_0().bottom_0().flex().flex_col().justify_center().items_start();
    match (pose, at) {
        (Pose::Steep { at: share }, 0) => centred().left_0().w(relative(share)).pl(dp(text)).pr(dp(48.0)).child(block),
        (Pose::Steep { at: share }, _) => {
            let past = if room.tight() { 92.0 } else { 112.0 };
            let past = if room.narrow() { 64.0 } else { past };
            centred().left(relative(share)).right_0().pl(dp(past)).pr(dp(room.pad)).child(block)
        }
        (Pose::Flat, at) => {
            let (side, down) = if room.tight() { (24.0, 28.0) } else { (32.0, 48.0) };
            let corner = div().absolute().flex().max_w(relative(0.56));
            match at {
                0 => corner.left(dp(side)).top(dp(down)).child(block),
                _ => corner.right(dp(side)).bottom(dp(down)).min_w(dp(366.0 - side)).child(block),
            }
        }
    }
}

fn piece_at(shapes: &[Vec<Corner>], at: Point<Pixels>) -> Option<usize> {
    shapes.iter().position(|shape| contains(shape, at.x.as_f32(), at.y.as_f32()))
}

/// Hover and clicks, which follow the shapes rather than rectangles.
fn pointer(state: &Entity<State>, clicks: [Option<Act>; 2], hitbox: Hitbox, window: &mut Window) {
    if clicks.iter().all(Option::is_none) {
        return;
    }
    let clickable = [clicks[0].is_some(), clicks[1].is_some()];
    let under = move |state: &State, window: &Window| {
        hitbox
            .is_hovered(window)
            .then(|| piece_at(&state.shapes.borrow(), window.mouse_position()))
            .flatten()
            .filter(|&piece| clickable[piece])
    };
    let (moved, down, up) = (state.clone(), state.clone(), state.clone());
    let (under_down, under_up) = (under.clone(), under.clone());
    window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            let now = under(moved.read(cx), window);
            moved.update(cx, |state, cx| {
                if state.hovered != now {
                    state.hovered = now;
                    cx.notify();
                }
            });
        }
    });
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
            let now = under_down(down.read(cx), window);
            down.update(cx, |state, _| state.pressed = now);
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
            let now = under_up(up.read(cx), window);
            let pressed = up.update(cx, |state, _| state.pressed.take());
            if let Some(act) = now.filter(|_| now == pressed).and_then(|piece| clicks[piece].as_ref()) {
                act(window, cx);
            }
        }
    });
}

/// Turns a rounded outline into a path, `scale` window pixels to one of ours.
pub(super) fn path(steps: &[Segment], origin: Point<Pixels>, scale: f32, mut path: PathBuilder) -> Option<Path> {
    let at = |x: f32, y: f32| point(origin.x + px(x * scale), origin.y + px(y * scale));
    let mut first = None;
    for &step in steps {
        match step {
            Segment::Move(x, y) => {
                first = Some((x, y));
                path.move_to(at(x, y));
            }
            Segment::Line(x, y) => path.line_to(at(x, y)),
            Segment::Arc { radius, sweep, x, y } => {
                let radius = px(radius * scale);
                path.arc_to(point(radius, radius), px(0.0), false, sweep, at(x, y));
            }
        }
    }
    if let Some((x, y)) = first {
        path.line_to(at(x, y));
    }
    path.close();
    path.build().ok()
}

struct Paint {
    state: Entity<State>,
    room: Room,
    pose: Pose,
    seam: SeamState,
    gap: f32,
    cut: bool,
    lit: bool,
    clickable: [bool; 2],
    droppable: [bool; 2],
    focus: [Option<FocusHandle>; 2],
}

/// Where and how large things are painted.
struct Canvas {
    origin: Point<Pixels>,
    scale: f32,
}

impl Canvas {
    fn fill(&self, corners: &[Corner], color: Hsla, window: &mut Window) {
        if let Some(path) = path(&rounded(corners), self.origin, self.scale, PathBuilder::fill()) {
            window.paint_path(path, color);
        }
    }

    fn line(&self, corners: &[Corner], width: f32, color: Hsla, window: &mut Window) {
        if let Some(path) = path(&rounded(corners), self.origin, self.scale, PathBuilder::stroke(px(width))) {
            window.paint_path(path, color);
        }
    }

    /// A bar along the line from `from` to `to` pixels of its middle, `across`
    /// wide, or a stitch across it.
    #[allow(clippy::too_many_arguments)] // Where along the line, how wide, how round, what colour.
    fn bar(&self, line: Line, from: f32, to: f32, across: f32, radius: f32, color: Hsla, window: &mut Window) {
        let (ux, uy) = line.along();
        let (nx, ny) = (-uy * across / 2.0, ux * across / 2.0);
        let ((ax, ay), (bx, by)) = (line.point(from), line.point(to));
        let corner = |x, y| Corner { x, y, radius };
        let corners =
            [corner(ax + nx, ay + ny), corner(bx + nx, by + ny), corner(bx - nx, by - ny), corner(ax - nx, ay - ny)];
        self.fill(&corners, color, window);
    }
}

impl Paint {
    fn run(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let t = tokens(cx);
        let scale = window.rem_size() / px(16.0);
        let (width, height) = (bounds.size.width.as_f32() / scale, bounds.size.height.as_f32() / scale);
        let now = Instant::now();
        let reduced = cx.reduce_motion();
        let tab = self.state.read(cx).tab.get().as_f32() / scale;
        let frame = Frame {
            left: 0.5,
            right: width - 0.5,
            top: 0.5,
            body: self.room.tab_row() + 0.5,
            bottom: height - 0.5,
            tab: tab.round(),
        };
        if frame.body_height() < 1.0 {
            return;
        }
        let at = Canvas { origin: bounds.origin, scale };
        if !self.cut {
            let outline = whole(frame);
            at.fill(&outline, t.surface, window);
            at.line(&outline, 1.0, t.border, window);
            self.state.read(cx).shapes.borrow_mut().clear();
            return;
        }
        let line = Line::of(frame, self.pose);
        let (drawn, gap, seconds, hovered, moving) = self.state.update(cx, |state, _| {
            let drawn = state.motion.draw(self.seam, line.length * scale, reduced, now);
            let (gap, parting) = state.gap(self.gap, reduced, now);
            let seconds = now.saturating_duration_since(state.started).as_secs_f32();
            (drawn, gap, seconds, state.hovered, drawn.moving || parting)
        });
        if moving {
            window.request_animation_frame();
        }
        let shapes = pieces(frame, line, self.pose, gap);
        // Apart stays apart: two devices never become one folder.
        let joined = if self.gap > 0.0 { 0.0 } else { drawn.whole };
        if joined < 1.0 {
            for (piece, shape) in shapes.iter().enumerate() {
                let under = hovered == Some(piece) && self.clickable[piece];
                let fill = match (piece, under) {
                    (0, false) => t.piece_old,
                    (0, true) => t.piece_old_hover,
                    (_, false) => t.surface,
                    (_, true) => t.piece_hover,
                };
                at.fill(shape, fill, window);
                // Where the pieces touch, the seam is their only line.
                if gap > 0.5 {
                    at.line(shape, 1.0, t.border, window);
                }
            }
        }
        let outline = whole(frame);
        if joined > 0.0 {
            at.fill(&outline, t.surface.opacity(joined), window);
        }
        if gap <= 0.5 {
            at.line(&outline, 1.0, t.border, window);
            if joined < 1.0 {
                let half = line.length / 2.0;
                at.bar(line, -half, half, 1.0, 0.0, t.border.opacity(1.0 - joined), window);
            }
        }
        self.stitches(&at, line, Stitching::of(self.pose, frame.body_height()), drawn, gap, seconds, &t, window);
        self.outlines(&at, &shapes, &t, window, cx);
        // Kept in window coordinates, so that the pointer can be tested at once.
        let placed = shapes.map(|shape| {
            let origin = (bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
            let moved = |c: &Corner| Corner { x: origin.0 + c.x * scale, y: origin.1 + c.y * scale, ..*c };
            shape.iter().map(moved).collect::<Vec<_>>()
        });
        *self.state.read(cx).shapes.borrow_mut() = placed.into();
    }

    #[allow(clippy::too_many_arguments)]
    fn stitches(
        &self,
        at: &Canvas,
        line: Line,
        style: Stitching,
        drawn: Drawn,
        gap: f32,
        seconds: f32,
        t: &Tokens,
        window: &mut Window,
    ) {
        if self.seam == SeamState::None {
            return;
        }
        let stitch = |index: usize, length: f32, color: Hsla, window: &mut Window| {
            let middle = style.offset(index);
            let half = style.thickness / 2.0;
            at.bar(line, middle - half, middle + half, length, style.corner, color, window);
        };
        let half = line.length / 2.0;
        let touching = gap <= 0.5;
        match self.seam {
            SeamState::Waiting => {
                let color = if self.lit { t.accent } else { t.calm };
                for index in 0..4 {
                    let opacity = if drawn.moving { breath(seconds, index) } else { 1.0 };
                    stitch(index, style.length, color.opacity(opacity), window);
                }
            }
            SeamState::Done => {
                let color = t.accent.blend(t.calm.opacity(drawn.calm));
                if touching {
                    at.bar(line, -half, half, style.thread, 0.0, color, window);
                }
                for index in 0..4 {
                    stitch(index, style.length, color, window);
                }
            }
            SeamState::Stopped => {
                for index in 0..4 {
                    stitch(index, style.length, if index < 2 { t.calm } else { t.hole }, window);
                }
                at.bar(line, -half, 0.0, style.thread, 0.0, t.calm, window);
            }
            _ => {
                for index in 0..4 {
                    stitch(index, style.length, t.hole, window);
                }
                let fill = if matches!(self.seam, SeamState::Paused(_)) { t.accent.opacity(0.5) } else { t.accent };
                let reached = drawn.thread * line.length;
                if reached > 0.5 && touching {
                    at.bar(line, -half, -half + reached, style.thread, 0.0, fill, window);
                }
                for index in 0..4 {
                    if let Some(length) = style.closed(line.length, index, reached) {
                        stitch(index, length, fill, window);
                    }
                }
            }
        }
    }

    /// The focus and the files held over a piece, along its outline.
    fn outlines(&self, at: &Canvas, shapes: &[Vec<Corner>; 2], t: &Tokens, window: &mut Window, cx: &App) {
        let dragged = cx.has_active_drag().then(|| window.mouse_position());
        for (piece, shape) in shapes.iter().enumerate() {
            let focused = window.last_input_was_keyboard()
                && self.focus[piece].as_ref().is_some_and(|handle| handle.is_focused(window));
            let under = dragged.filter(|_| self.droppable[piece]).is_some_and(|pointer| {
                let x = (pointer.x - at.origin.x).as_f32() / at.scale;
                let y = (pointer.y - at.origin.y).as_f32() / at.scale;
                contains(shape, x, y)
            });
            if focused || under {
                at.line(shape, 2.0, t.fg, window);
            }
        }
    }
}
