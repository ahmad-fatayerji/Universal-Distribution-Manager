//! The folder: one painted surface with a tab, whole or cut along its seam into
//! the old piece and the new one. `geometry` has its shape, `seam` what closes
//! the cut.

mod geometry;
pub mod lines;
pub mod travel;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub use geometry::Pose;
use geometry::{APART, Corner, Frame, Line, Segment, Shape, contains, pieces, rounded, whole};
pub use lines::Lines;

use crate::motion;
use crate::theme::{Tokens, dp, tokens};
use crate::ui::Tile;
use crate::ui::room::{Room, Step};
use crate::ui::seam::{BREATHS_A_SECOND, Drawn, SeamMotion, SeamState, Stitching, breath};
use travel::Travel;

/// The steep seam where the people a version is offered to need the room.
pub const OFFER: Pose = Pose::Steep { at: 0.6 };

type Act = Rc<dyn Fn(&mut Window, &mut App)>;
type Dropped = Rc<dyn Fn(&ExternalPaths, &mut Window, &mut App)>;

/// What stands in one piece of a cut folder. Controls inside a piece that is
/// itself a button go into [`own_click`], or their click is the piece's as well.
pub struct Piece {
    content: Content,
    glyph: Option<IconName>,
    hollow: bool,
    name: Option<SharedString>,
    on_click: Option<Act>,
    /// The menu of the piece is open.
    open: bool,
    on_drop: Option<Dropped>,
}

enum Content {
    /// Centred in the height by itself.
    Block(AnyElement),
    /// Centred together with the lines of the other piece.
    Lines(Lines),
    /// As high as the piece, for a list that scrolls in it.
    Filling(AnyElement),
}

impl Piece {
    pub fn new(content: impl IntoElement) -> Self {
        Self::of(Content::Block(content.into_any_element()))
    }

    /// Label, name, date and action, which stand beside those of the other piece.
    /// There is no tile beside them.
    pub fn lines(lines: Lines) -> Self {
        Self::of(Content::Lines(lines))
    }

    /// The content shares the height of the piece as an item of a column, so a list
    /// in it can scroll. Its rows have the padding of 16 that brings them to the
    /// text line.
    pub fn filling(content: impl IntoElement) -> Self {
        Self::of(Content::Filling(content.into_any_element()))
    }

    fn of(content: Content) -> Self {
        Self { content, glyph: None, hollow: false, name: None, on_click: None, open: false, on_drop: None }
    }

    /// The lines of this piece for a folder that is not cut, or `None` if it has
    /// no lines.
    pub fn into_alone(self, room: &Room, cx: &App) -> Option<AnyElement> {
        match self.content {
            Content::Lines(lines) => Some(lines.alone(room, cx)),
            _ => None,
        }
    }

    /// Nothing is there yet: a folder that is made when its files come.
    pub fn hollow(mut self, hollow: bool) -> Self {
        self.hollow = hollow;
        self
    }

    /// A tile to the left of the content, which begins on the text line.
    pub fn tile(mut self, glyph: IconName) -> Self {
        self.glyph = Some(glyph);
        self
    }

    /// The whole piece is a button, `name` saying everything on it.
    pub fn button(mut self, name: impl Into<SharedString>, act: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.name = Some(name.into());
        self.on_click = Some(Rc::new(act));
        self
    }

    /// The menu that the button opens is open. A click beside it only closes it,
    /// also one on the piece.
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Files can be dropped on the piece.
    pub fn on_drop(mut self, take: impl Fn(&ExternalPaths, &mut Window, &mut App) + 'static) -> Self {
        self.on_drop = Some(Rc::new(take));
        self
    }
}

/// Keeps the click on a control from also being one on the piece it lies on. What
/// is beside the control on its line still belongs to the piece.
pub fn own_click(control: impl IntoElement) -> Div {
    div().flex().child(div().occlude().child(control))
}

enum Inside {
    Whole(Option<AnyElement>),
    Pieces(Box<[Piece; 2]>),
}

#[derive(IntoElement)]
pub struct FolderSurface {
    id: ElementId,
    room: Room,
    tab: Option<AnyElement>,
    commands: Option<AnyElement>,
    pose: Pose,
    seam: SeamState,
    apart: bool,
    about: Option<ElementId>,
    work: SharedString,
    part: ElementId,
    inside: Inside,
}

impl FolderSurface {
    pub fn new(id: impl Into<ElementId>, room: Room) -> Self {
        Self {
            id: id.into(),
            room,
            tab: None,
            commands: None,
            pose: Pose::Steep { at: 0.5 },
            seam: SeamState::None,
            apart: false,
            about: None,
            work: "Working".into(),
            part: "content".into(),
            inside: Inside::Whole(None),
        }
    }

    /// What stands in the tab: the way back, the name, a second line.
    pub fn tab(mut self, tab: impl IntoElement) -> Self {
        self.tab = Some(tab.into_any_element());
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

    /// The two pieces are on two PCs.
    pub fn apart(mut self, apart: bool) -> Self {
        self.apart = apart;
        self
    }

    /// Whose work the seam shows, where a page can turn to somebody else: their
    /// seam begins anew instead of going on from the last one.
    pub fn about(mut self, whom: impl Into<ElementId>) -> Self {
        self.about = Some(whom.into());
        self
    }

    /// What the seam is doing, for screen readers.
    pub fn work(mut self, name: impl Into<SharedString>) -> Self {
        self.work = name.into();
        self
    }

    /// Names what stands in the folder, where a page shows one thing after the
    /// other in it: new content fades in.
    pub fn part(mut self, part: impl Into<ElementId>) -> Self {
        self.part = part.into();
        self
    }

    /// One piece, with whatever stands in it.
    pub fn whole(mut self, body: impl IntoElement) -> Self {
        self.inside = Inside::Whole(Some(body.into_any_element()));
        self
    }

    /// Cut in two: the old or installed version, and the new one.
    pub fn pieces(mut self, old: Piece, new: Piece) -> Self {
        self.inside = Inside::Pieces(Box::new([old, new]));
        self
    }
}

/// What is kept from one frame to the next.
struct State {
    motion: SeamMotion,
    about: Option<ElementId>,
    started: Instant,
    /// What was asked for last: the pose, the gap, and whether it is cut.
    wanted: Option<(Pose, f32, bool)>,
    painted: Option<Shape>,
    travel: Option<Travel>,
    /// A picture of breathing stitches is on its way.
    breathing: bool,
    hovered: Option<usize>,
    pressed: Option<usize>,
    tab: Rc<Cell<Pixels>>,
    /// The pieces as last painted, in window coordinates, for the pointer.
    shapes: Rc<RefCell<Vec<Vec<Corner>>>>,
}

impl State {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            motion: SeamMotion::new(now),
            about: None,
            started: now,
            wanted: None,
            painted: None,
            travel: None,
            breathing: false,
            hovered: None,
            pressed: None,
            tab: Rc::default(),
            shapes: Rc::default(),
        }
    }

    /// The shape now, on its way to `to`, and whether it still moves. A window
    /// that changes its size is followed at once; only what the page asks for
    /// glides. `before` is where the folder of the last page was.
    fn shape(
        &mut self,
        to: Shape,
        wanted: (Pose, f32, bool),
        before: Option<Travel>,
        reduced: bool,
        now: Instant,
    ) -> (Shape, bool) {
        if self.wanted != Some(wanted) {
            let from = if self.wanted.is_none() { before } else { self.painted.map(Travel::new) };
            self.travel = from.filter(|travel| !reduced && travel.from != to);
            self.wanted = Some(wanted);
        }
        let on_the_way = self.travel.and_then(|travel| Some(travel.from.toward(to, travel.part(now)?)));
        if on_the_way.is_none() {
            self.travel = None;
        }
        let shape = on_the_way.unwrap_or(to);
        self.painted = Some(shape);
        (shape, on_the_way.is_some())
    }
}

impl RenderOnce for FolderSurface {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, room, tab, commands, pose, seam, apart, about, work, part, inside } = self;
        let wanted_gap = if apart { APART } else { 0.0 };
        let state = window.use_keyed_state(id.clone(), cx, |_, _| State::new());
        if state.read(cx).about != about {
            state.update(cx, |state, _| {
                state.motion = SeamMotion::new(Instant::now());
                state.about = about;
            });
        }
        let (tab_cell, shapes) = {
            let state = state.read(cx);
            (state.tab.clone(), state.shapes.clone())
        };
        let measured = tab_cell.clone();
        // It gives way to what stands beside it: a long name or path is cut short
        // rather than pushing the menu out of a narrow window.
        let tab = div()
            .relative()
            .max_w(relative(0.62))
            .min_w(dp(room.tab))
            .flex_shrink(100.0)
            .h_full()
            .flex()
            .items_center()
            .child(travel::measure(move |bounds| measured.set(bounds.size.width)))
            .children(tab);
        let commands = commands.map(|commands| {
            let commands = div().flex().items_center().gap(dp(12.0)).child(commands);
            let commands = motion::content_in("commands", commands);
            div().flex().flex_none().items_center().child(commands)
        });
        // The tab slopes down over as much as it is high, and only what is even
        // narrower than the tab can be puts the commands on the slope.
        let slope = div().flex_grow(1.0).flex_shrink(1.0).flex_basis(dp(room.tab_row())).min_w(dp(room.gap));
        let row = div().flex().flex_none().h(dp(room.tab_row())).child(tab).child(slope).children(commands);

        let mut clicks: [Option<Act>; 2] = [None, None];
        let mut drops: [Option<Dropped>; 2] = [None, None];
        let mut focus: [Option<FocusHandle>; 2] = [None, None];
        let cut = matches!(inside, Inside::Pieces(_));
        let mut hollow = [false; 2];
        let body = div().relative().size_full();
        let body = match inside {
            Inside::Whole(content) => body.children(content),
            Inside::Pieces(both) => {
                let mut layers = Vec::with_capacity(2);
                let mut lines = Vec::with_capacity(2);
                for (at, piece) in both.into_iter().enumerate() {
                    let Piece { content, glyph, hollow: empty, name, on_click, open, on_drop } = piece;
                    hollow[at] = empty;
                    clicks[at] = on_click.clone().filter(|_| !open);
                    drops[at] = on_drop;
                    // What of the piece is a button for the keyboard and for screen
                    // readers. The pointer is answered by the shape of the piece.
                    let button = on_click.map(|act| {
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
                            .test_support()
                            .track_focus(&handle)
                            .max_w_full()
                            .on_click(move |event, window, cx| {
                                if matches!(event, ClickEvent::Keyboard(_)) {
                                    act(window, cx);
                                }
                            })
                    });
                    let wrap = |content: AnyElement| match button {
                        Some(button) => button.child(content).into_any_element(),
                        None => div().max_w_full().child(content).into_any_element(),
                    };
                    let block = match content {
                        Content::Block(content) => match glyph {
                            None => wrap(content),
                            Some(glyph) => wrap(
                                div()
                                    .flex()
                                    .gap(dp(room.tile_gap()))
                                    .child(Tile::new(glyph, &room))
                                    .child(div().flex_1().min_w_0().child(content))
                                    .into_any_element(),
                            ),
                        },
                        Content::Lines(content) => {
                            // The name is what a screen reader and the focus go to.
                            let content = content.name_in(wrap);
                            match pose {
                                Pose::Steep { at: share } => {
                                    lines.push((at, share, content));
                                    continue;
                                }
                                Pose::Flat => content.stacked(&room, &tokens(cx)),
                            }
                        }
                        Content::Filling(content) => {
                            layers.push(fill(at, pose, &room, content));
                            continue;
                        }
                    };
                    layers.push(place(at, pose, &room, glyph.is_some(), block));
                }
                body.children(layers).children((!lines.is_empty()).then(|| lines::beside(lines, &room, &tokens(cx))))
            }
        };

        let paint = Paint {
            state: state.clone(),
            room,
            pose,
            seam,
            gap: wanted_gap,
            cut,
            hollow,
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
            .child(div().flex_1().min_h_0().child(motion::content_in(part, body)))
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

/// How far from the middle of a steep seam the new piece's text begins, and how
/// much of the old piece stays free beside it.
fn beside_seam(room: &Room) -> (f32, f32) {
    let past = if room.tight() { 92.0 } else { 112.0 };
    (if room.narrow() { 72.0 } else { past }, if room.tight() { 56.0 } else { 68.0 })
}

/// A list in a piece: from edge to edge, and clear of the seam.
fn fill(at: usize, pose: Pose, room: &Room, content: AnyElement) -> Div {
    let share = match pose {
        Pose::Steep { at } => at,
        Pose::Flat => 0.5,
    };
    let (edge, seam, ends) = if room.tight() { (8.0, 96.0, 16.0) } else { (12.0, 116.0, 28.0) };
    let piece = div().absolute().top_0().bottom_0().flex().flex_col().justify_center().py(dp(ends));
    match at {
        0 => piece.left_0().w(relative(share)).pl(dp(edge)).pr(dp(seam)).child(content),
        _ => piece.left(relative(share)).right_0().pl(dp(seam)).pr(dp(edge)).child(content),
    }
}

/// Where a piece's block stands in the body.
fn place(at: usize, pose: Pose, room: &Room, tile: bool, block: AnyElement) -> Div {
    let left = if tile { room.tile_left } else { room.text };
    let centred = || div().absolute().top_0().bottom_0().flex().flex_col().justify_center().items_start();
    match (pose, at) {
        (Pose::Steep { at: share }, 0) => {
            centred().left_0().w(relative(share)).pl(dp(left)).pr(dp(beside_seam(room).1)).child(block)
        }
        (Pose::Steep { at: share }, _) => {
            let (past, _) = beside_seam(room);
            centred().left(relative(share)).right_0().pl(dp(past)).pr(dp(room.pad)).child(block)
        }
        (Pose::Flat, at) => {
            let side = room.tile_left;
            let down = if room.tight() { 28.0 } else { 48.0 };
            // So wide that the new piece's block begins past the seam.
            let least = match room.step {
                Step::Small => 250.0,
                Step::Narrow => 300.0,
                Step::Roomy | Step::Tight => 366.0 - side,
            };
            let corner = div().absolute().flex().max_w(relative(0.56));
            match at {
                0 => corner.left(dp(left)).top(dp(down)).child(block),
                _ => corner.right(dp(side)).bottom(dp(down)).min_w(dp(least)).child(block),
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
    hollow: [bool; 2],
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

/// A folder in one piece that is on its way to a row of Home, fading.
fn paint_plain(shape: Shape, opacity: f32, window: &mut Window, cx: &App) {
    let t = tokens(cx);
    let at = Canvas { origin: Point::default(), scale: window.rem_size() / px(16.0) };
    let outline = whole(shape.frame);
    at.fill(&outline, t.piece.opacity(opacity), window);
    at.line(&outline, 1.0, t.border.opacity(opacity), window);
}

impl Paint {
    /// Everything is painted in window coordinates, so that a folder can begin
    /// where that of another page was.
    fn run(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let t = tokens(cx);
        let scale = window.rem_size() / px(16.0);
        let edge = |pixels: Pixels| pixels.as_f32() / scale;
        let now = Instant::now();
        let reduced = cx.reduce_motion();
        let top = edge(bounds.top()) + 0.5;
        let frame = Frame {
            left: edge(bounds.left()) + 0.5,
            right: edge(bounds.right()) - 0.5,
            top,
            body: top + self.room.tab_row(),
            bottom: edge(bounds.bottom()) - 0.5,
            tab: edge(self.state.read(cx).tab.get()).round(),
        };
        if frame.body_height() < 1.0 {
            return;
        }
        let at = Canvas { origin: Point::default(), scale };
        let before = self.state.read(cx).wanted.is_none().then(|| travel::before(cx)).flatten();
        let (shape, drawn, seconds, hovered, moving) = self.state.update(cx, |state, _| {
            let length = Line::of(frame, self.pose).length * scale;
            let drawn = state.motion.draw(self.seam, length, reduced, now);
            // Apart stays apart: what is on two PCs is never one folder.
            let one = match (self.cut, self.gap > 0.0) {
                (false, _) => 1.0,
                (true, true) => 0.0,
                (true, false) => drawn.whole,
            };
            let to = Shape::of(frame, self.pose, self.gap, one);
            let (shape, travels) = state.shape(to, (self.pose, self.gap, self.cut), before, reduced, now);
            let seconds = now.saturating_duration_since(state.started).as_secs_f32();
            (shape, drawn, seconds, state.hovered, drawn.moving || travels)
        });
        travel::now_at(shape, cx);
        match (moving, self.seam) {
            (true, SeamState::Waiting) if self.state.read(cx).travel.is_none() => self.breathe(window, cx),
            (true, _) => window.request_animation_frame(),
            (false, _) => {}
        }
        let (gap, joined, line) = (shape.gap, shape.whole, shape.line());
        let cut = pieces(shape.frame, line, gap);
        if joined < 1.0 {
            for (piece, corners) in cut.iter().enumerate() {
                let under = hovered == Some(piece) && self.clickable[piece];
                let fill = match (piece, under) {
                    _ if self.hollow[piece] => t.bg,
                    (0, false) => t.piece_old,
                    (0, true) => t.piece_old_hover,
                    (_, false) => t.piece,
                    (_, true) => t.piece_hover,
                };
                at.fill(corners, fill, window);
                // Where the pieces touch, the seam is their only line.
                if gap > 0.5 {
                    at.line(corners, 1.0, if self.hollow[piece] { t.border_strong } else { t.border }, window);
                }
            }
        }
        let outline = whole(shape.frame);
        if joined > 0.0 {
            at.fill(&outline, t.piece.opacity(joined), window);
        }
        if gap <= 0.5 {
            at.line(&outline, 1.0, t.border, window);
            if joined < 1.0 {
                let half = line.length / 2.0;
                at.bar(line, -half, half, 1.0, 0.0, t.border.opacity(1.0 - joined), window);
            }
        }
        let style = Stitching::of(shape.flat, shape.frame.body_height());
        if !self.cut {
            self.state.read(cx).shapes.borrow_mut().clear();
            // The empty stitches go as the cut does.
            if joined < 1.0 {
                self.stitches(&at, line, style, SeamState::Rest, drawn, seconds, 1.0 - joined, &t, window);
            }
            return;
        }
        // A row that grows into a folder is cut on the way.
        let shown = (1.0 + drawn.whole - joined).min(1.0);
        self.stitches(&at, line, style, self.seam, drawn, seconds, shown, &t, window);
        self.outlines(&at, &cut, &t, window, cx);
        let placed = cut.map(|corners| {
            corners.into_iter().map(|c| Corner { x: c.x * scale, y: c.y * scale, ..c }).collect::<Vec<_>>()
        });
        *self.state.read(cx).shapes.borrow_mut() = placed.into();
    }

    /// The next picture of stitches that breathe, which may go on for long.
    fn breathe(&self, window: &mut Window, cx: &mut App) {
        if self.state.update(cx, |state, _| std::mem::replace(&mut state.breathing, true)) {
            return;
        }
        let (view, state) = (window.current_view(), self.state.downgrade());
        let next = cx.background_executor().timer(Duration::from_secs_f32(1.0 / BREATHS_A_SECOND));
        window
            .spawn(cx, async move |cx| {
                next.await;
                let _ = state.update(cx, |state, _| state.breathing = false);
                let _ = cx.update(|_, cx| cx.notify(view));
            })
            .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn stitches(
        &self,
        at: &Canvas,
        line: Line,
        style: Stitching,
        seam: SeamState,
        drawn: Drawn,
        seconds: f32,
        shown: f32,
        t: &Tokens,
        window: &mut Window,
    ) {
        if seam == SeamState::None {
            return;
        }
        let stitch = |index: usize, length: f32, color: Hsla, window: &mut Window| {
            let middle = style.offset(index);
            let half = style.thickness / 2.0;
            at.bar(line, middle - half, middle + half, length, style.corner, color.opacity(shown), window);
        };
        // The square ends of the thread stay inside the outline.
        let first = 1.0 - line.length / 2.0;
        match seam {
            SeamState::Waiting => {
                for index in 0..4 {
                    let opacity = if drawn.moving { breath(seconds, index) } else { 1.0 };
                    stitch(index, style.length, t.hole.opacity(opacity), window);
                }
            }
            SeamState::Done => {
                let color = t.accent.blend(t.calm.opacity(drawn.calm));
                at.bar(line, first, -first, style.thread, 0.0, color.opacity(shown), window);
                for index in 0..4 {
                    stitch(index, style.length, color, window);
                }
            }
            SeamState::Stopped => {
                for index in 0..4 {
                    stitch(index, style.length, if index < 2 { t.calm } else { t.hole }, window);
                }
                at.bar(line, first, 0.0, style.thread, 0.0, t.calm.opacity(shown), window);
            }
            _ => {
                for index in 0..4 {
                    stitch(index, style.length, t.hole, window);
                }
                // One solid tone: thread and stitches lie on each other.
                let fill = match seam {
                    SeamState::Paused(_) | SeamState::Held(_) => t.piece.blend(t.accent.opacity(0.5)),
                    _ => t.accent,
                };
                let reached = drawn.thread * line.length;
                if reached > 2.0 {
                    at.bar(line, first, first + reached - 2.0, style.thread, 0.0, fill.opacity(shown), window);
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
