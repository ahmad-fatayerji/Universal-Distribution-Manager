//! The seam: four heavy stitches across the cut of the folder and the thread
//! that runs up it, and the small seam of rows. Work is shown here and nowhere
//! else, so it follows the reported amount closely and never goes beyond it.
//!
//! The thread only ever means bytes, and breathing means that a person is waited
//! for. Work that cannot say how far it is leaves the seam at rest; the words
//! beside it name the step.

use std::time::{Duration, Instant};

use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::motion;
use crate::theme::{dp, tokens};

/// How long the thread takes to reach a newly reported amount.
const FOLLOW: Duration = Duration::from_millis(300);
/// Back to rest after work that failed or was cancelled.
const UNDONE: Duration = Duration::from_millis(320);
const CALM_DELAY: Duration = Duration::from_millis(150);
const CALMING: Duration = Duration::from_millis(900);
const JOINING: Duration = Duration::from_millis(300);
const BREATH: f32 = 2.4;
/// Breathing can last for a long time, and is as calm at this rate.
pub const BREATHS_A_SECOND: f32 = 30.0;
/// A step of the thread shorter than this many pixels is made at once: it takes
/// one picture instead of eighteen, and nobody sees a difference.
const STRIDE: f32 = 2.0;

/// What the seam of a cut folder shows.
#[allow(dead_code)] // For the pages that are built on the folder next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SeamState {
    /// A whole folder: nothing to sew.
    None,
    /// Two versions, nothing decided, or work without a known amount.
    Rest,
    /// Somebody is waited for, who was offered a version or sent an invitation.
    Waiting,
    /// Work that has reached this much, from 0 to 1.
    Sewing(f32),
    Paused(f32),
    /// This much of a group has it, and nobody is getting it at the moment. It
    /// may become less: somebody joins, or breaks off.
    Held(f32),
    /// The result, until the page is left.
    Done,
    /// An interrupted update.
    Stopped,
}

impl SeamState {
    /// The amount, where the state has one.
    pub fn amount(self) -> Option<f32> {
        match self {
            Self::Sewing(at) | Self::Paused(at) | Self::Held(at) => Some(at.clamp(0.0, 1.0)),
            _ => None,
        }
    }
}

/// The measures of the stitches, which grow with the folder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stitching {
    pub thickness: f32,
    pub length: f32,
    pub pitch: f32,
    pub corner: f32,
    pub thread: f32,
}

impl Stitching {
    fn steep(body_height: f32) -> Self {
        let k = (body_height / 330.0).clamp(0.62, 1.3);
        Self { thickness: 21.0 * k, length: 68.0 * k, pitch: 43.0 * k, corner: 0.3 * 21.0 * k, thread: 4.0 }
    }

    fn flat(body_height: f32) -> Self {
        let k = (body_height / 486.0).clamp(0.75, 1.3);
        Self { thickness: 32.0 * k, length: 104.0 * k, pitch: 72.0 * k, corner: 0.22 * 32.0 * k, thread: 6.0 }
    }

    /// `flat` is 0 for the steep seam and 1 for the flat one, and between them
    /// while one becomes the other.
    pub fn of(flat: f32, body_height: f32) -> Self {
        let (from, to) = (Self::steep(body_height), Self::flat(body_height));
        let mix = |from: f32, to: f32| from + (to - from) * flat;
        Self {
            thickness: mix(from.thickness, to.thickness),
            length: mix(from.length, to.length),
            pitch: mix(from.pitch, to.pitch),
            corner: mix(from.corner, to.corner),
            thread: mix(from.thread, to.thread),
        }
    }

    /// The middle of one of the four stitches, from the middle of the line.
    pub fn offset(&self, index: usize) -> f32 {
        (index as f32 - 1.5) * self.pitch
    }

    /// How long a stitch is when the thread has reached `reached` of a line
    /// `line` long, both from its lower end. It begins where the thread touches
    /// it and grows to both sides of the thread. `None` while it is untouched.
    pub fn closed(&self, line: f32, index: usize, reached: f32) -> Option<f32> {
        let middle = line / 2.0 + self.offset(index);
        let grown = ((reached - middle + self.thickness / 2.0) / (1.7 * self.thickness)).clamp(0.0, 1.0);
        let least = 0.5 * self.thickness;
        (grown > 0.0).then_some(least + (self.length - least) * grown)
    }
}

/// With reduced motion the seam moves in quarters.
pub fn quarters(amount: f32) -> f32 {
    (amount.clamp(0.0, 1.0) * 4.0).floor() / 4.0
}

/// A value on its way to another one, evenly.
#[derive(Debug, Clone, Copy)]
struct Glide {
    from: f32,
    to: f32,
    since: Instant,
    takes: Duration,
}

impl Glide {
    fn still(value: f32, now: Instant) -> Self {
        Self { from: value, to: value, since: now, takes: FOLLOW }
    }

    fn at(&self, now: Instant) -> f32 {
        let done = now.saturating_duration_since(self.since).as_secs_f32() / self.takes.as_secs_f32();
        self.from + (self.to - self.from) * done.clamp(0.0, 1.0)
    }

    fn aim(&mut self, to: f32, takes: Duration, now: Instant) {
        if to != self.to {
            *self = Self { from: self.at(now), to, since: now, takes };
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.from != self.to && now.saturating_duration_since(self.since) < self.takes
    }
}

/// What of the seam is drawn now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    /// How far the thread has come, from 0 to 1.
    pub thread: f32,
    /// 0 in the accent, 1 calm.
    pub calm: f32,
    /// 0 two pieces, 1 one.
    pub whole: f32,
    /// Another frame is needed.
    pub moving: bool,
}

/// What the seam remembers between two frames.
#[derive(Debug, Clone, Copy)]
pub struct SeamMotion {
    thread: Glide,
    done_since: Option<Instant>,
    worked: bool,
    /// Nothing was drawn yet: a page that opens shows how far the work is.
    fresh: bool,
}

impl SeamMotion {
    pub fn new(now: Instant) -> Self {
        Self { thread: Glide::still(0.0, now), done_since: None, worked: false, fresh: true }
    }

    /// `line` is the length of the seam in pixels: what would move the end of
    /// the thread by less than half a pixel is not animated.
    pub fn draw(&mut self, state: SeamState, line: f32, reduced: bool, now: Instant) -> Drawn {
        let fresh = std::mem::take(&mut self.fresh);
        match state {
            SeamState::Sewing(amount) | SeamState::Paused(amount) | SeamState::Held(amount) => {
                self.done_since = None;
                self.worked = true;
                let amount = amount.clamp(0.0, 1.0);
                // Never ahead, and what is being sewn never back.
                let back = matches!(state, SeamState::Held(_));
                let target = if back { amount } else { amount.max(self.thread.to) };
                let step = (target - self.thread.to).abs() * line;
                if reduced {
                    self.thread = Glide::still(quarters(target), now);
                } else if fresh || ((0.5..STRIDE).contains(&step) && !self.thread.moving(now)) {
                    self.thread = Glide::still(target, now);
                } else if step >= 0.5 {
                    self.thread.aim(target, FOLLOW, now);
                }
                Drawn { thread: self.thread.at(now), calm: 0.0, whole: 0.0, moving: self.thread.moving(now) }
            }
            SeamState::Done => {
                let since = *self.done_since.get_or_insert(now);
                // A result that was not watched is simply there.
                let spent = match self.worked && !reduced {
                    true => now.saturating_duration_since(since),
                    false => CALM_DELAY + CALMING,
                };
                let part = |from: Duration, takes: Duration| {
                    (spent.saturating_sub(from).as_secs_f32() / takes.as_secs_f32()).clamp(0.0, 1.0)
                };
                let calm = part(CALM_DELAY, CALMING);
                let whole = if self.worked && !reduced { part(Duration::ZERO, JOINING) } else { 1.0 };
                self.thread = Glide::still(1.0, now);
                Drawn { thread: 1.0, calm, whole, moving: calm < 1.0 }
            }
            SeamState::Rest => {
                self.done_since = None;
                if reduced || !self.worked {
                    self.thread = Glide::still(0.0, now);
                } else {
                    self.thread.aim(0.0, UNDONE, now);
                }
                let moving = self.thread.moving(now);
                self.worked &= moving;
                Drawn { thread: self.thread.at(now), calm: 0.0, whole: 0.0, moving }
            }
            SeamState::None | SeamState::Waiting | SeamState::Stopped => {
                *self = Self { fresh: false, ..Self::new(now) };
                let thread = if state == SeamState::Stopped { 0.5 } else { 0.0 };
                let whole = if state == SeamState::None { 1.0 } else { 0.0 };
                let moving = state == SeamState::Waiting && !reduced;
                Drawn { thread, calm: 1.0, whole, moving }
            }
        }
    }
}

/// The opacity of a stitch that breathes while somebody is waited for, `seconds`
/// after the start.
pub fn breath(seconds: f32, index: usize) -> f32 {
    let at = (seconds - index as f32 * 0.2).rem_euclid(BREATH) / BREATH;
    0.675 + 0.325 * (at * std::f32::consts::TAU).cos()
}

/// The stitches of a small seam, and of one beside somebody of a group.
const SMALL: usize = 15;
const SHORT: usize = 9;

/// What a small seam shows.
#[derive(Clone, Copy, PartialEq)]
enum Thread {
    /// `None` while the amount is not known: the line alone.
    Sewn(Option<f32>),
    /// Somebody is waited for: the stitches breathe.
    Waiting,
}

/// The seam of a row: little stitches on a line.
#[derive(IntoElement)]
pub struct SmallSeam {
    id: ElementId,
    thread: Thread,
    name: SharedString,
    count: usize,
    tight: bool,
}

impl SmallSeam {
    /// `amount` from 0 to 1, or `None` while it is unknown. `name` says the work.
    pub fn new(id: impl Into<ElementId>, amount: Option<f32>, name: impl Into<SharedString>) -> Self {
        Self { id: id.into(), thread: Thread::Sewn(amount), name: name.into(), count: SMALL, tight: false }
    }

    /// Another person's PC is waited for.
    #[allow(dead_code)] // For the pages and dialogs that are rebuilt next.
    pub fn waiting(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self {
        Self { thread: Thread::Waiting, ..Self::new(id, None, name) }
    }

    /// Nine stitches, for somebody of a group.
    #[allow(dead_code)] // For the pages and dialogs that are rebuilt next.
    pub fn short(mut self) -> Self {
        self.count = SHORT;
        self
    }

    pub fn tight(mut self, tight: bool) -> Self {
        self.tight = tight;
        self
    }

    /// Between two stitches: 158 and 128 wide in all, the short one 92 and 72.
    fn gap(&self) -> f32 {
        match (self.tight, self.count) {
            (false, _) => 7.0,
            (true, SHORT) => 4.5,
            (true, _) => 4.8,
        }
    }

    /// How many of `count` stitches are there.
    pub fn stitches(amount: f32, count: usize) -> usize {
        (amount.clamp(0.0, 1.0) * count as f32).round() as usize
    }
}

impl RenderOnce for SmallSeam {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let (count, gap) = (self.count, self.gap());
        let width = 4.0 * count as f32 + gap * (count - 1) as f32;
        let waiting = self.thread == Thread::Waiting;
        let amount = match self.thread {
            Thread::Sewn(Some(amount)) if cx.reduce_motion() => Some(quarters(amount)),
            Thread::Sewn(amount) => amount,
            Thread::Waiting => None,
        };
        let there = if waiting { count } else { amount.map_or(0, |amount| Self::stitches(amount, count)) };
        let breathe = waiting && !cx.reduce_motion();
        let stitches = (0..count).map(move |at| {
            let slot = div().relative().w(dp(4.0)).h(dp(14.0)).flex().items_center();
            if at >= there {
                return slot.into_any_element();
            }
            let fill = if waiting { t.thread } else { t.accent };
            let stitch = div().w_full().h(dp(14.0)).rounded(dp(1.5)).bg(fill);
            let stitch = match () {
                () if breathe => stitch
                    .with_animation(
                        at,
                        Animation::new(Duration::from_secs_f32(BREATH)).repeat().with_max_fps(BREATHS_A_SECOND),
                        move |stitch, done| stitch.opacity(breath(done * BREATH, at)),
                    )
                    .into_any_element(),
                () if waiting => stitch.into_any_element(),
                () => stitch
                    .with_animation(at, Animation::new(motion::BASE).with_easing(motion::ease_out), |stitch, done| {
                        stitch.h(dp(14.0 * (0.2 + 0.8 * done)))
                    })
                    .into_any_element(),
            };
            slot.child(stitch).into_any_element()
        });
        div()
            .id(self.id)
            .role(Role::ProgressIndicator)
            .aria_label(self.name)
            .when_some(amount, |seam, amount| seam.aria_numeric_value(f64::from((amount * 100.0).floor())))
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .gap(dp(gap))
            .w(dp(width))
            .h(dp(14.0))
            .child(div().absolute().left_0().top(dp(6.5)).w_full().h(px(1.0)).bg(t.border_strong))
            .children(stitches)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use std::time::{Duration, Instant};

    use super::{SeamMotion, SeamState, SmallSeam, Stitching, quarters};

    const STEEP: f32 = 0.0;
    const FLAT: f32 = 1.0;

    #[test]
    fn stitches_close_where_the_thread_passes() {
        let style = Stitching::of(STEEP, 330.0);
        let line = 347.0;
        let lengths = |reached: f32| [0, 1, 2, 3].map(|at| style.closed(line, at, reached));
        assert_eq!(lengths(0.0), [None; 4]);
        assert_eq!(lengths(line), [Some(68.0); 4]);
        // Halfway, the lower two are whole and the upper ones not begun.
        let half = lengths(line / 2.0);
        assert_eq!(half[0], Some(68.0));
        assert!(half[1].is_some() && half[2].is_none() && half[3].is_none(), "{half:?}");
        // Just touched: as short as half its thickness, and a little more.
        let middle = line / 2.0 + style.offset(0);
        assert_eq!(style.closed(line, 0, middle - style.thickness / 2.0), None);
        let barely = style.closed(line, 0, middle - style.thickness / 2.0 + 0.01).expect("begun");
        assert!((barely - 10.5).abs() < 0.1, "{barely}");
    }

    #[test]
    fn stitches_keep_their_size_within_bounds() {
        for (flat, base, low, high) in [(STEEP, 21.0, 0.62, 1.3), (FLAT, 32.0, 0.75, 1.3)] {
            assert!((Stitching::of(flat, 10.0).thickness - base * low).abs() < 0.01);
            assert!((Stitching::of(flat, 4000.0).thickness - base * high).abs() < 0.01);
        }
        // Four stitches fit on the seam of the smallest window.
        let small = Stitching::of(STEEP, 250.0);
        assert!(small.offset(3) + small.thickness / 2.0 < 250.0 / 2.0);
    }

    #[test]
    fn the_thread_follows_and_never_goes_back_or_ahead() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut seam = SeamMotion::new(start);
        assert_eq!(seam.draw(SeamState::Sewing(0.0), 400.0, false, start).thread, 0.0);
        assert_eq!(seam.draw(SeamState::Sewing(0.5), 400.0, false, start).thread, 0.0);
        let midway = seam.draw(SeamState::Sewing(0.5), 400.0, false, at(150));
        assert!((midway.thread - 0.25).abs() < 0.01 && midway.moving);
        let there = seam.draw(SeamState::Sewing(0.5), 400.0, false, at(400));
        assert_eq!((there.thread, there.moving), (0.5, false));
        assert_eq!(seam.draw(SeamState::Sewing(0.3), 400.0, false, at(500)).thread, 0.5);
        // Less than half a pixel is not worth a frame.
        assert!(!seam.draw(SeamState::Sewing(0.501), 400.0, false, at(600)).moving);
        // Paused stays, and a failure goes back to rest.
        assert_eq!(seam.draw(SeamState::Paused(0.5), 400.0, false, at(700)).thread, 0.5);
        assert!(seam.draw(SeamState::Rest, 400.0, false, at(800)).moving);
        assert_eq!(seam.draw(SeamState::Rest, 400.0, false, at(1200)).thread, 0.0);
    }

    #[test]
    fn what_a_group_has_may_become_less() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut seam = SeamMotion::new(start);
        assert_eq!(seam.draw(SeamState::Sewing(0.6), 400.0, false, start).thread, 0.6);
        // Whoever was getting it broke off, and somebody new is in the group.
        assert!(seam.draw(SeamState::Held(0.4), 400.0, false, at(100)).moving);
        let held = seam.draw(SeamState::Held(0.4), 400.0, false, at(500));
        assert_eq!((held.thread, held.moving), (0.4, false));
        // The next one goes on from there.
        seam.draw(SeamState::Sewing(0.5), 400.0, false, at(600));
        assert_eq!(seam.draw(SeamState::Sewing(0.5), 400.0, false, at(1000)).thread, 0.5);
    }

    #[test]
    fn small_steps_and_a_page_that_opens_take_one_picture() {
        let start = Instant::now();
        let mut seam = SeamMotion::new(start);
        let opened = seam.draw(SeamState::Sewing(0.6), 400.0, false, start);
        assert_eq!((opened.thread, opened.moving), (0.6, false));
        // One pixel of the thread.
        let stepped = seam.draw(SeamState::Sewing(0.6025), 400.0, false, start + Duration::from_millis(100));
        assert_eq!((stepped.thread, stepped.moving), (0.6025, false));
        let strode = seam.draw(SeamState::Sewing(0.7), 400.0, false, start + Duration::from_millis(200));
        assert!(strode.moving);
        // On its way it takes a small step along.
        let on = seam.draw(SeamState::Sewing(0.7025), 400.0, false, start + Duration::from_millis(300));
        assert!(on.moving && on.thread < 0.7);
    }

    #[test]
    fn done_calms_down_and_becomes_one() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut seam = SeamMotion::new(start);
        seam.draw(SeamState::Sewing(1.0), 400.0, false, start);
        let fresh = seam.draw(SeamState::Done, 400.0, false, at(500));
        assert_eq!((fresh.calm, fresh.whole), (0.0, 0.0));
        let later = seam.draw(SeamState::Done, 400.0, false, at(2000));
        assert_eq!((later.calm, later.whole, later.moving), (1.0, 1.0, false));
        // Opened as done, it is simply so.
        let seen = SeamMotion::new(start).draw(SeamState::Done, 400.0, false, start);
        assert_eq!((seen.calm, seen.whole, seen.moving), (1.0, 1.0, false));
    }

    #[test]
    fn reduced_motion_moves_in_quarters() {
        assert_eq!([0.0, 0.24, 0.26, 0.99, 1.0].map(quarters), [0.0, 0.0, 0.25, 0.75, 1.0]);
        let mut seam = SeamMotion::new(Instant::now());
        let drawn = seam.draw(SeamState::Sewing(0.6), 400.0, true, Instant::now());
        assert_eq!((drawn.thread, drawn.moving), (0.5, false));
        assert!(!seam.draw(SeamState::Waiting, 400.0, true, Instant::now()).moving);
    }

    #[test]
    fn the_small_seam_rounds_to_its_stitches() {
        assert_eq!([0.0, 0.5, 0.97, 1.0, 2.0].map(|part| SmallSeam::stitches(part, 15)), [0, 8, 15, 15, 15]);
        assert_eq!([0.0, 0.36, 1.0].map(|part| SmallSeam::stitches(part, 9)), [0, 3, 9]);
    }
}
