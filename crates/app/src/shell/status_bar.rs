//! The status bar: what is running, or what finished just now, and the gear.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::*;
use udm_api::{JobInfo, JobState};

use super::Shell;
use crate::nav::{self, Panel, SettingsSection};
use crate::theme::{STATUS_BAR, dp, tokens};
use crate::ui::{IconButton, job_title, percent, phase_label};

/// The running work in a line: the first job, how far it is, and how many more.
pub fn running_line(jobs: &[JobInfo]) -> Option<String> {
    let mut active = jobs.iter().filter(|job| job.state.is_active());
    // A running one says more than one that waits its turn.
    let first = jobs.iter().find(|job| matches!(job.state, JobState::Running(_))).or_else(|| active.next())?;
    let more = jobs.iter().filter(|job| job.state.is_active()).count() - 1;
    let mut line = job_title(first);
    match &first.state {
        JobState::Running(progress) => match progress.overall {
            Some(fraction) => line.push_str(&format!(" · {}", percent(fraction))),
            None => line.push_str(&format!(" · {}", phase_label(progress.progress.phase))),
        },
        JobState::Paused(_) => line.push_str(" · Paused"),
        _ => line.push_str(" · Waiting"),
    }
    if more > 0 {
        line.push_str(&format!(" · {more} more"));
    }
    Some(line)
}

impl Shell {
    pub(super) fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = tokens(cx);
        let running = running_line(crate::app::store(cx).read(cx).jobs().ready().map_or(&[], Vec::as_slice));
        let text: Option<SharedString> = running.map(Into::into).or_else(|| self.last_result.clone());
        let ring = t.focus_ring_inside();
        let (hover, fg) = (t.hover, t.fg);
        let line = text.map(|text| {
            div()
                .id("status")
                .role(Role::Button)
                .aria_label(text.clone())
                .focusable()
                .tab_stop(true)
                .min_w_0()
                .px(dp(6.))
                .h(dp(28.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .hover(move |s| s.bg(hover).text_color(fg))
                .focus_visible(move |s| s.shadow(ring))
                .on_click(|_, window, cx| nav::toggle_panel(Panel::Activity, window, cx))
                .child(div().truncate().child(text))
                .test_support()
        });
        div()
            .id("status-bar")
            .role(Role::Group)
            .aria_label("Status")
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(dp(8.))
            .h(dp(STATUS_BAR))
            .px(dp(6.))
            .border_t_1()
            .border_color(t.border)
            .bg(t.bg)
            .text_size(dp(12.))
            .text_color(t.fg_muted)
            .child(div().flex().min_w_0().children(line))
            .child(
                IconButton::new("settings", IconName::Settings, "Settings")
                    .tooltip("Settings (Ctrl+,)")
                    .small()
                    .turn_on_hover(std::f32::consts::PI / 3.)
                    .on_click(|_, window, cx| nav::open_settings(SettingsSection::default(), window, cx)),
            )
    }
}
