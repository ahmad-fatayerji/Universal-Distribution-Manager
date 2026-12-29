//! How the folder gets from one page to the next: every page's folder starts as
//! the one before it was, and a row of Home grows into it and back. The name goes
//! along. With reduced motion everything is in its place at once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use udm_api::CollectionId;

use super::geometry::Shape;
use crate::theme::{FONT_DISPLAY, tokens};

/// Between two pages, or two poses on one.
const GLIDE: Duration = Duration::from_millis(380);
/// Between a row of Home and a page.
const GROW: Duration = Duration::from_millis(320);

/// What was on screen last, in window coordinates.
#[derive(Default)]
struct Seen {
    folder: Option<Shape>,
    name: Option<Bounds<Pixels>>,
    /// It is a row of Home, or the way back to one.
    row: bool,
}

impl Global for Seen {}

fn scale(window: &Window) -> f32 {
    window.rem_size() / px(16.0)
}

/// The box of a row as a folder, in design pixels.
fn row_shape(row: Bounds<Pixels>, window: &Window) -> Shape {
    let at = |edge: Pixels| edge.as_f32() / scale(window);
    Shape::row(at(row.left()), at(row.right()), at(row.top()), at(row.bottom()))
}

/// Where a row of Home and the name in it are.
#[derive(Debug, Default, Clone, Copy)]
pub struct RowPlace {
    pub row: Bounds<Pixels>,
    pub name: Bounds<Pixels>,
}

/// The rows on screen.
pub type Rows = Rc<RefCell<HashMap<CollectionId, RowPlace>>>;

/// Tells where its parent is, before anything is painted.
pub fn measure(tell: impl FnOnce(Bounds<Pixels>) + 'static) -> impl IntoElement {
    canvas(move |bounds, _, _| tell(bounds), |_, _, _, _| {}).absolute().inset_0()
}

/// The page that opens next grows out of this row.
pub fn leave_row(place: RowPlace, window: &Window, cx: &mut App) {
    let folder = Some(row_shape(place.row, window));
    cx.set_global(Seen { folder, name: Some(place.name), row: true });
}

/// A page without a folder: what comes next starts from nothing.
pub fn forget(cx: &mut App) {
    cx.set_global(Seen::default());
}

/// Where the folder of the page before this one was, for the first picture of a
/// new one.
pub(super) fn before(cx: &mut App) -> Option<Travel> {
    let seen = cx.default_global::<Seen>();
    Some(Travel { from: seen.folder?, since: Instant::now(), row: seen.row })
}

pub(super) fn now_at(shape: Shape, cx: &mut App) {
    let seen = cx.default_global::<Seen>();
    (seen.folder, seen.row) = (Some(shape), false);
}

/// A shape on its way.
#[derive(Debug, Clone, Copy)]
pub(super) struct Travel {
    pub from: Shape,
    since: Instant,
    row: bool,
}

impl Travel {
    pub fn new(from: Shape) -> Self {
        Self { from, since: Instant::now(), row: false }
    }

    /// How much of the way is done, or `None` once all of it is.
    pub fn part(&self, now: Instant) -> Option<f32> {
        let (takes, power) = if self.row { (GROW, 3.4) } else { (GLIDE, 4.0) };
        part(self.since, takes, power, now)
    }
}

fn part(since: Instant, takes: Duration, power: f32, now: Instant) -> Option<f32> {
    let spent = now.saturating_duration_since(since).as_secs_f32() / takes.as_secs_f32();
    (spent < 1.0).then(|| 1.0 - (1.0 - spent).powf(power))
}

/// A name on its way from one page to the next, painted where it is now. The
/// real one is hidden meanwhile.
#[derive(Clone, Copy)]
struct Flight {
    from: Bounds<Pixels>,
    since: Instant,
}

/// The name in the tab: it comes flying from the row of Home that was opened.
/// Also tells how much of what stands around it is to be seen.
pub fn tab_name(heading: impl IntoElement, text: SharedString, window: &mut Window, cx: &mut App) -> (Div, f32) {
    let flight = window.use_keyed_state("name-flight", cx, |_, cx| {
        let from = cx.default_global::<Seen>();
        let from = from.name.take().filter(|_| from.row);
        from.map(|from| Flight { from, since: Instant::now() })
    });
    let flight = flight.read(cx).filter(|_| !cx.reduce_motion());
    let flying = flight.and_then(|flight| Some((flight.from, part(flight.since, GROW, 3.4, Instant::now())?)));
    // Deferred, because on its way it is outside of what cuts off the tab.
    let over = canvas(
        |_, _, _| {},
        move |to, (), window, cx| {
            cx.default_global::<Seen>().name = Some(to);
            if let Some((from, part)) = flying {
                paint_name(&text, (from, ROW), (to, TAB), part, window, cx);
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .inset_0();
    let (shown, around) = flying.map_or((1.0, 1.0), |(_, part)| (0.0, ((part - 0.8) / 0.2).max(0.0)));
    let name = div().relative().min_w_0().child(div().min_w_0().opacity(shown).child(heading)).child(deferred(over));
    (name, around)
}

/// The size of the name's letters, as a share of its line.
const ROW: f32 = 15.0 / 22.0;
const TAB: f32 = 22.0 / 30.0;

/// Between two boxes that hold the name on one line each.
fn paint_name(
    text: &SharedString,
    from: (Bounds<Pixels>, f32),
    to: (Bounds<Pixels>, f32),
    part: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let ((from, small), (to, large)) = (from, to);
    let mix = |a: Pixels, b: Pixels| a + (b - a) * part;
    let height = mix(from.size.height, to.size.height);
    let style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: Font { family: FONT_DISPLAY.into(), weight: FontWeight::SEMIBOLD, ..style.font() },
        color: tokens(cx).fg,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let size = height * (small + (large - small) * part);
    let line = window.text_system().shape_line(text.clone(), size, &[run], None);
    let origin = point(mix(from.left(), to.left()), mix(from.top(), to.top()));
    let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
}

/// The way back to Home: the folder shrinks into its row and fades, the name goes
/// to its place in it.
pub struct Homecoming {
    pub id: CollectionId,
    folder: Shape,
    name: Option<Bounds<Pixels>>,
    since: Instant,
    /// Filled while the rows are laid out, before anything is painted.
    rows: Rows,
}

impl Homecoming {
    /// `None` if the page left had no folder.
    pub fn new(id: CollectionId, rows: Rows, cx: &mut App) -> Option<Self> {
        if cx.reduce_motion() {
            return None;
        }
        let seen = std::mem::take(cx.default_global::<Seen>());
        Some(Self { id, folder: seen.folder?, name: seen.name, since: Instant::now(), rows })
    }

    /// Not any more once it is `None`.
    fn part(&self) -> Option<f32> {
        part(self.since, GROW, 3.4, Instant::now())
    }

    pub fn is_over(&self) -> bool {
        self.part().is_none()
    }

    /// The folder on its way, behind the rows. It asks for the next picture.
    pub fn folder(&self) -> impl IntoElement + use<> {
        let (id, folder, rows, part) = (self.id, self.folder, self.rows.clone(), self.part().unwrap_or(1.0));
        let paint = move |_, (), window: &mut Window, cx: &mut App| {
            // The row may be out of sight.
            let row = rows.borrow().get(&id).map(|place| place.row);
            if let Some(row) = row {
                let shape = folder.toward(row_shape(row, window), part);
                super::paint_plain(shape, 1.0 - part, window, cx);
            }
            window.request_animation_frame();
        };
        canvas(|_, _, _| {}, paint).absolute().inset_0()
    }

    /// The name on its way, above the rows.
    pub fn name(&self, text: SharedString) -> impl IntoElement + use<> {
        let (id, from, rows, part) = (self.id, self.name, self.rows.clone(), self.part().unwrap_or(1.0));
        let paint = move |_, (), window: &mut Window, cx: &mut App| {
            let to = rows.borrow().get(&id).map(|place| place.name);
            if let (Some(from), Some(to)) = (from, to) {
                paint_name(&text, (from, TAB), (to, ROW), part, window, cx);
            }
        };
        canvas(|_, _, _| {}, paint).absolute().inset_0()
    }
}
