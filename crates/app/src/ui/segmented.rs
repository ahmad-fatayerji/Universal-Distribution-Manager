//! The segmented control: one raised thumb whose edges follow two springs.
//! The leading edge runs ahead and the trailing one catches up, so the thumb
//! stretches toward its new option.

use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::motion;
use crate::theme::{TextRole as _, dp, tokens};

/// Where the options sit, measured after layout, and which way the selection
/// last moved.
#[derive(Default)]
struct Track {
    edges: Vec<(f32, f32)>,
    last: Option<usize>,
    rightward: bool,
}

type Select = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A few exclusive options side by side: `[ Fast | Balanced | Smallest ]`.
/// One tab stop, on the chosen option or, without one, on the first. The arrow
/// keys choose the neighbour, `Home` and `End` the first and the last.
#[derive(IntoElement)]
pub struct Segmented {
    id: &'static str,
    name: Option<SharedString>,
    labels: Vec<SharedString>,
    selected: usize,
    focus: Option<FocusHandle>,
    on_select: Select,
    wide: bool,
}

impl Segmented {
    pub fn new(
        id: &'static str,
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        selected: usize,
        on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id,
            name: None,
            labels: labels.into_iter().map(Into::into).collect(),
            selected,
            focus: None,
            on_select: Rc::new(on_select),
            wide: false,
        }
    }

    /// What is chosen, for assistive technology: "Text size: Large". Needed where
    /// the options do not say it themselves.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The options share the whole width.
    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    /// Needed where a choice puts the control into another part of the page, which
    /// would otherwise begin without the focus.
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let (key, selected, count) = (self.id, self.selected, self.labels.len());
        let track = window.use_keyed_state(SharedString::from(format!("{key}-track")), cx, |_, _| Track::default());
        track.update(cx, |track, _| {
            if track.last != Some(selected) {
                if let Some(last) = track.last {
                    track.rightward = selected > last;
                }
                track.last = Some(selected);
            }
        });
        let (edges, rightward) = {
            let track = track.read(cx);
            (track.edges.clone(), track.rightward)
        };
        let measured = edges.len() == count && selected < count;
        let thumb = measured.then(|| {
            let total = edges[count - 1].1;
            let (left, right) = edges[selected];
            let (left_spring, right_spring) =
                if rightward { (motion::TRAIL, motion::LEAD) } else { (motion::LEAD, motion::TRAIL) };
            let fill = div().size_full().rounded(px(8.)).bg(t.button).border_1().border_color(t.border);
            let right_edge = div().size_full().child(fill).with_spring(
                SharedString::from(format!("{key}-right")),
                SpringAnimation::new(right_spring).to(total - right),
                |edge, value: f32| edge.pr(px(value.max(0.))),
            );
            div().absolute().inset_0().flex().child(right_edge).with_spring(
                SharedString::from(format!("{key}-left")),
                SpringAnimation::new(left_spring).to(left),
                |edge, value: f32| edge.pl(px(value.max(0.))),
            )
        });
        let ring = t.focus_ring_inside();
        // One handle that moves with the choice, and the focus with it.
        let focus = self.focus.unwrap_or_else(|| {
            window
                .use_keyed_state(SharedString::from(format!("{key}-focus")), cx, |_, cx| cx.focus_handle())
                .read(cx)
                .clone()
        });
        let stop = if selected < count { selected } else { 0 };
        let wide = self.wide;
        let segments = self.labels.into_iter().enumerate().map(|(at, label)| {
            let on = at == selected;
            let (click, arrows) = (self.on_select.clone(), self.on_select.clone());
            let (ring, focus) = (ring.clone(), focus.clone());
            let stop = (at == stop).then(|| focus.clone().tab_stop(true));
            let spoken = match &self.name {
                Some(name) => SharedString::from(format!("{name}: {label}")),
                None => label.clone(),
            };
            div()
                .id((key, at))
                .role(Role::RadioButton)
                .aria_label(spoken)
                .aria_toggled(if on { accesskit::Toggled::True } else { accesskit::Toggled::False })
                .h(dp(30.))
                .px(dp(16.))
                .when(wide, |segment| segment.flex_1())
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .text_body()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .focus_visible(move |s| s.shadow(ring))
                .map(|segment| match on {
                    true => segment.text_color(t.fg).when(!measured, |segment| segment.bg(t.button)),
                    false => segment.text_color(t.fg_muted).hover(move |s| s.text_color(t.fg)),
                })
                .on_click(move |_, window, cx| {
                    focus.focus(window, cx);
                    click(at, window, cx);
                })
                .on_key_down(move |event, window, cx| {
                    let next = match event.keystroke.key.as_str() {
                        "left" | "up" => at.checked_sub(1),
                        "right" | "down" => Some(at + 1).filter(|next| *next < count),
                        "home" | "pageup" => Some(0).filter(|next| *next != at),
                        "end" | "pagedown" => count.checked_sub(1).filter(|next| *next != at),
                        _ => return,
                    };
                    cx.stop_propagation();
                    if let Some(next) = next {
                        arrows(next, window, cx);
                    }
                })
                .child(label)
                .test_support()
                .when_some(stop, |segment, focus| segment.track_focus(&focus))
        });
        let frame = div()
            .flex()
            .flex_none()
            .when(!wide, |frame| frame.self_start())
            .p(px(2.))
            .rounded(px(10.))
            .bg(t.surface_sunken);
        frame.border_1().border_color(t.border).child(
            div().relative().flex().flex_1().children(thumb).children(segments).on_children_prepainted(
                move |bounds, _, cx| {
                    // The thumb, when there is one, comes before the options.
                    let Some(segments) = bounds.get(bounds.len().saturating_sub(count)..) else { return };
                    let Some(first) = segments.first() else { return };
                    let origin = first.origin.x.as_f32();
                    let edges: Vec<(f32, f32)> = segments
                        .iter()
                        .map(|option| (option.left().as_f32() - origin, option.right().as_f32() - origin))
                        .collect();
                    let known = &track.read(cx).edges;
                    let moved = known.len() != edges.len()
                        || known.iter().zip(&edges).any(|(a, b)| (a.0 - b.0).abs() > 0.5 || (a.1 - b.1).abs() > 0.5);
                    if moved {
                        let track = track.clone();
                        // Nothing can be redrawn while it is being drawn.
                        cx.defer(move |cx| {
                            track.update(cx, |track, cx| {
                                track.edges = edges;
                                cx.notify();
                            });
                        });
                    }
                },
            ),
        )
    }
}
