//! Scrolls to a part of the tab that has just moved or appeared.

use gpui_kit::*;
use udm_api::PackageId;

use super::ProfilesTab;
use crate::ui::reveal_by;

/// What should be on screen with the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reveal {
    Form,
    Addon(PackageId),
}

impl ProfilesTab {
    /// Laid over the part that may be asked for; the part must be `relative`.
    pub(super) fn reveal_here(&self, part: Reveal, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        (self.reveal == Some(part)).then(|| {
            let (tab, scroll) = (cx.weak_entity(), self.scroll.clone());
            canvas(
                move |bounds, window, cx| {
                    let by = reveal_by(bounds, scroll.bounds(), window);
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
