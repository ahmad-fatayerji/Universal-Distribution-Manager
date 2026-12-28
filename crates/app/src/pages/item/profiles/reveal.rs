//! Scrolls to a part of the tab that has just moved or appeared.

use gpui_kit::*;
use udm_api::PackageId;

use super::ProfilesTab;
use crate::theme::dp;

/// What should be on screen with the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reveal {
    Form,
    Addon(PackageId),
}

/// How far to scroll so that `part` is inside `view` with some room around it.
/// The top wins when it does not fit.
fn correction(part: Bounds<Pixels>, view: Bounds<Pixels>, room: Pixels) -> Pixels {
    let above = view.top() + room - part.top();
    let below = part.bottom() + room - view.bottom();
    if above > px(0.0) { above } else { -below.max(px(0.0)).min(-above) }
}

impl ProfilesTab {
    /// Laid over the part that may be asked for; the part must be `relative`.
    pub(super) fn reveal_here(&self, part: Reveal, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        (self.reveal == Some(part)).then(|| {
            let (tab, scroll) = (cx.weak_entity(), self.scroll.clone());
            canvas(
                move |bounds, window, cx| {
                    let by = correction(bounds, scroll.bounds(), dp(16.0).to_pixels(window.rem_size()));
                    // This frame is already placed; the next one shows it.
                    window.defer(cx, move |_, cx| {
                        let mut offset = scroll.offset();
                        offset.y += by;
                        scroll.set_offset(offset);
                        let _ = tab.update(cx, |tab, cx| {
                            tab.reveal = None;
                            cx.notify();
                        });
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        })
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};

    use super::correction;

    #[test]
    fn it_scrolls_no_further_than_needed() {
        let part = |top: f32, height: f32| Bounds::new(point(px(0.0), px(top)), size(px(100.0), px(height)));
        let view = part(100.0, 400.0);
        let by = |top, height| correction(part(top, height), view, px(10.0)).as_f32();
        assert_eq!(by(200.0, 50.0), 0.0);
        assert_eq!(by(90.0, 50.0), 20.0);
        assert_eq!(by(480.0, 50.0), -40.0);
        // Taller than the view: its beginning is what matters.
        assert_eq!(by(200.0, 900.0), -90.0);
    }
}
