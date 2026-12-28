//! Motion as in Veil's `motion.rs`: 120 and 180 ms on
//! `cubic-bezier(0.2, 0, 0, 1)`, and critically damped springs for what follows
//! the pointer. Everything goes through gpui's `AnimationExt`, which shows the
//! end state at once when `App::reduce_motion` is set. Only entering is
//! animated: gpui has no unmount hook.

use std::time::Duration;

use gpui_kit::{
    Animation, AnimationElement, AnimationExt as _, App, ElementId, Entity, IntoElement, SpringAnimation, SpringConfig,
    Styled, Window, px,
};

pub const BASE: Duration = Duration::from_millis(180);

/// Critically damped, settling in about 120 ms: no overshoot. Also the faster
/// edge of a moving selection.
pub const LEAD: SpringConfig = SpringConfig::new(1000., 63.25, 1.);
/// The trailing edge catches up a moment later, so a moving selection stretches
/// toward its target and settles back to size.
pub const TRAIL: SpringConfig = SpringConfig::new(420., 41., 1.);

/// `cubic-bezier(0.2, 0, 0, 1)`.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    let curve = |a: f32, b: f32, s: f32| {
        let u = 1. - s;
        3. * u * u * s * a + 3. * u * s * s * b + s * s * s
    };
    // x(s) rises steadily, so bisection always finds s.
    let (mut low, mut high) = (0., 1.);
    for _ in 0..24 {
        let middle = (low + high) / 2.;
        if curve(0.2, 0., middle) < t {
            low = middle;
        } else {
            high = middle;
        }
    }
    curve(0., 1., (low + high) / 2.)
}

fn enter(duration: Duration, delay: Duration) -> Animation {
    let total = duration + delay;
    let start = delay.as_secs_f32() / total.as_secs_f32();
    Animation::new(total).with_easing(move |t| if t <= start { 0. } else { ease_out((t - start) / (1. - start)) })
}

/// Fades `element` in once it is first drawn.
pub fn fade_in<E: IntoElement + Styled + 'static>(id: impl Into<ElementId>, element: E) -> AnimationElement<E> {
    element.with_animation(id, enter(BASE, Duration::ZERO), |e, t| e.opacity(t))
}

/// Fades `element` in while it rises `distance` pixels into place, after
/// `delay`, for things that come one after another.
pub fn rise_in<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    element: E,
    distance: f32,
    delay: Duration,
) -> AnimationElement<E> {
    element.with_animation(id, enter(BASE, delay), move |e, t| e.relative().top(px(distance * (1. - t))).opacity(t))
}

/// Slides `element` `distance` pixels to the left into place while it fades in,
/// for what comes in from the right edge.
pub fn slide_in<E: IntoElement + Styled + 'static>(
    id: impl Into<ElementId>,
    element: E,
    distance: f32,
) -> AnimationElement<E> {
    element.with_animation(id, enter(BASE, Duration::ZERO), move |e, t| {
        e.relative().left(px(distance * (1. - t))).opacity(t)
    })
}

/// Whether an element is hovered, kept across frames under its key.
#[derive(Clone)]
pub struct Hover(Entity<bool>);

impl Hover {
    pub fn of(key: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Self {
        Self(window.use_keyed_state(key, cx, |_, _| false))
    }

    pub fn hovered(&self, cx: &App) -> bool {
        *self.0.read(cx)
    }

    /// The listener to pass to `on_hover`.
    pub fn listener(&self) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let state = self.0.clone();
        move |hovered, _, cx| {
            let hovered = *hovered;
            state.update(cx, |state, cx| {
                if *state != hovered {
                    *state = hovered;
                    cx.notify();
                }
            });
        }
    }
}

/// A quick spring toward 1 when `on`, else 0, for colours between two states.
pub fn toward(on: bool) -> SpringAnimation<f32> {
    SpringAnimation::new(LEAD).to(if on { 1. } else { 0. })
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::ease_out;

    #[test]
    fn the_curve_is_steep_early_and_never_goes_back() {
        assert!(ease_out(0.) < 1e-4);
        assert!((ease_out(1.) - 1.).abs() < 1e-4);
        assert!(ease_out(0.5) > 0.8);
        let values: Vec<f32> = (0..=20).map(|i| ease_out(i as f32 / 20.)).collect();
        assert!(values.windows(2).all(|pair| pair[1] >= pair[0]));
    }
}
