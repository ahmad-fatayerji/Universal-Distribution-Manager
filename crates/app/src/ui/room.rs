//! How much room there is, and the measures that follow from it. No page
//! calculates its own margins.

use gpui_kit::Window;

use crate::theme::window_size;

/// Content is at most this wide, and centred from there on.
pub const LIMIT: f32 = 1360.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// At least 1000 wide and 680 high.
    Roomy,
    Tight,
    /// Below 900 wide: the text line moves in and tiles shrink.
    Narrow,
    /// Below 660, only reached with larger text.
    Small,
}

/// All lengths are design pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Room {
    pub step: Step,
    pub width: f32,
    pub height: f32,
    /// To the window's edge.
    pub edge: f32,
    /// Inside a surface.
    pub pad: f32,
    /// Between separate things.
    pub gap: f32,
    /// The least height of a row.
    pub row: f32,
    /// Where names, headings and the foot begin, from the left of the surface.
    pub text: f32,
}

impl Room {
    pub fn of(window: &Window) -> Self {
        let (width, height) = window_size(window);
        Self::at(width, height)
    }

    pub fn at(width: f32, height: f32) -> Self {
        let step = match () {
            () if width < 660.0 => Step::Small,
            () if width < 900.0 => Step::Narrow,
            () if width >= 1000.0 && height >= 680.0 => Step::Roomy,
            () => Step::Tight,
        };
        let roomy = step == Step::Roomy;
        let pick = |large: f32, small: f32| if roomy { large } else { small };
        Self {
            step,
            width,
            height,
            edge: pick(40.0, 24.0),
            pad: pick(28.0, 24.0),
            gap: 24.0,
            row: pick(68.0, 60.0),
            text: match step {
                Step::Roomy => 92.0,
                Step::Tight => 88.0,
                Step::Narrow | Step::Small => 76.0,
            },
        }
    }

    pub fn tight(&self) -> bool {
        self.step != Step::Roomy
    }

    /// Below 900 wide.
    pub fn narrow(&self) -> bool {
        matches!(self.step, Step::Narrow | Step::Small)
    }

    /// The top of the tab, from the top of the window.
    pub fn top(&self) -> f32 {
        if self.tight() { 4.0 } else { 8.0 }
    }

    /// The height of the tab row.
    pub fn tab_row(&self) -> f32 {
        if self.tight() { 60.0 } else { 68.0 }
    }

    #[allow(dead_code)] // For the pages that are built on the folder next.
    /// The text line of the create and send pages.
    pub fn make_text(&self) -> f32 {
        match self.step {
            Step::Roomy => 108.0,
            Step::Tight => 88.0,
            Step::Narrow | Step::Small => 76.0,
        }
    }

    #[allow(dead_code)] // For the pages that are built on the folder next.
    /// The most the folder is high on the folder page, and on the create, send
    /// and apply pages.
    pub fn folder_limit(&self, making: bool) -> f32 {
        if making { 640.0 } else { 560.0 }
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::{Room, Step};

    #[test]
    fn margins_shrink_in_the_order_of_the_design() {
        let steps = [(1120.0, 740.0), (1120.0, 640.0), (880.0, 740.0), (640.0, 480.0)]
            .map(|(width, height)| Room::at(width, height));
        assert_eq!(steps.map(|room| room.step), [Step::Roomy, Step::Tight, Step::Narrow, Step::Small]);
        assert_eq!(steps.map(|room| room.edge), [40.0, 24.0, 24.0, 24.0]);
        assert_eq!(steps.map(|room| room.text), [92.0, 88.0, 76.0, 76.0]);
        assert_eq!(Room::at(760.0, 560.0).row, 60.0);
    }
}
