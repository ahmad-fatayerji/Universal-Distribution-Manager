use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Icon;
use gpui_kit::*;
use udm_api::{Availability, ItemStatus, Relationship, VersionStatus};

use crate::theme::{TextRole as _, Tokens, dp, tokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

impl Tone {
    pub fn color(self, t: &Tokens) -> Hsla {
        match self {
            Self::Neutral => t.secondary,
            Self::Info => t.link,
            Self::Success => t.success,
            Self::Warning => t.warning,
            Self::Danger => t.danger,
        }
    }
}

/// A state as icon, word and colour; never colour alone.
#[derive(IntoElement)]
pub struct StatusBadge {
    text: SharedString,
    icon: Icons,
    tone: Tone,
}

impl StatusBadge {
    pub fn new(text: impl Into<SharedString>, icon: Icons, tone: Tone) -> Self {
        Self { text: text.into(), icon, tone }
    }

    /// The words of [`Self::item`].
    pub fn item_text(status: &ItemStatus) -> &'static str {
        match status {
            ItemStatus::Preparing => "Preparing",
            ItemStatus::Ready => "Ready",
            ItemStatus::OtherVersionAvailable { relationship, .. } => match relationship {
                Relationship::Newer(_) => "Newer version available",
                Relationship::Older(_) => "Previous version available",
                _ => "Different version available",
            },
            ItemStatus::ChangedLocally => "Changed on this PC",
            ItemStatus::NeedsRecovery => "Update interrupted",
            ItemStatus::Missing => "Folder not found",
            ItemStatus::Busy => "Working",
        }
    }

    pub fn item(status: &ItemStatus) -> Self {
        let (icon, tone) = match status {
            ItemStatus::Preparing => (Icons::Hourglass, Tone::Neutral),
            ItemStatus::Ready => (Icons::CircleCheck, Tone::Success),
            ItemStatus::OtherVersionAvailable { relationship, .. } => match relationship {
                Relationship::Newer(_) => (Icons::CircleArrowUp, Tone::Info),
                Relationship::Older(_) => (Icons::RotateCcwClock, Tone::Neutral),
                _ => (Icons::ArrowLeftRight, Tone::Info),
            },
            ItemStatus::ChangedLocally => (Icons::PencilLine, Tone::Warning),
            ItemStatus::NeedsRecovery => (Icons::TriangleAlert, Tone::Danger),
            ItemStatus::Missing => (Icons::FolderSearch, Tone::Danger),
            ItemStatus::Busy => (Icons::RefreshCw, Tone::Info),
        };
        Self::new(Self::item_text(status), icon, tone)
    }

    pub fn version(status: VersionStatus) -> Self {
        let (icon, tone) = match status {
            VersionStatus::Current => (Icons::CircleCheck, Tone::Success),
            VersionStatus::Same => (Icons::Equal, Tone::Neutral),
            VersionStatus::Newer => (Icons::CircleArrowUp, Tone::Info),
            VersionStatus::Previous => (Icons::RotateCcwClock, Tone::Neutral),
            VersionStatus::Different => (Icons::ArrowLeftRight, Tone::Info),
            VersionStatus::Unknown => (Icons::CircleQuestionMark, Tone::Neutral),
            VersionStatus::Alternative => (Icons::GitBranch, Tone::Neutral),
        };
        Self::new(status.label(), icon, tone)
    }

    pub fn availability(availability: Availability) -> Self {
        let (icon, tone) = match availability {
            Availability::Installed => (Icons::CircleCheck, Tone::Success),
            Availability::Offline => (Icons::HardDrive, Tone::Neutral),
            Availability::NeedsDownload => (Icons::Download, Tone::Neutral),
            Availability::Unavailable => (Icons::CloudOff, Tone::Warning),
        };
        Self::new(availability.label(), icon, tone)
    }
}

impl RenderOnce for StatusBadge {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let ink = self.tone.color(&t);
        div()
            .flex()
            .flex_none()
            .max_w_full()
            .items_center()
            .gap(dp(6.0))
            .px(dp(8.0))
            .py(dp(3.0))
            .rounded(dp(6.0))
            .bg(t.muted)
            .text_color(ink)
            .text_badge()
            .child(Icon::new(self.icon).size(dp(14.0)).text_color(ink))
            .child(div().min_w_0().truncate().child(self.text))
    }
}
