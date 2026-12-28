//! The window and the tray: going there and coming back, what is asked through
//! the icon, and what the icon says about running work. Work, watching folders and
//! sharing go on there; a window that is not on screen draws nothing.

use gpui_kit::*;
use udm_api::{JobInfo, JobKind, JobState};

use super::Shell;
use crate::desktop::{self, TrayEvent, behaviour};
use crate::nav::{Dialog, SettingsSection};

const NOTICE_TITLE: &str = "UDM is still running";
const NOTICE: &str = "It is in the tray, beside the clock. You can change this in Settings, General.";

/// One line about the work that is furthest along being done, such as
/// "Updating Project Meridian, 43 %".
fn work_line<'a>(jobs: impl Iterator<Item = &'a JobInfo> + Clone) -> Option<String> {
    let running = jobs.clone().find(|job| matches!(job.state, JobState::Running(_)));
    let job = running.or_else(|| jobs.clone().find(|job| job.state.is_active()))?;
    let what = match job.kind {
        JobKind::Download | JobKind::InstallPatch | JobKind::SwitchVersion | JobKind::SwitchProfile => {
            format!("Updating {}", job.subject)
        }
        _ => crate::ui::job_title(job),
    };
    Some(match &job.state {
        JobState::Running(live) => match live.overall {
            Some(share) => format!("{what}, {} %", (share.clamp(0.0, 1.0) * 100.0) as u32),
            None => what,
        },
        JobState::Paused(_) => format!("{what}, paused"),
        _ => what,
    })
}

impl Shell {
    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub(super) fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hidden = true;
        desktop::hide(window);
        let store = crate::app::store(cx);
        // Said once, ever.
        if store.read(cx).settings().ready().is_some_and(|settings| !settings.tray_told) {
            desktop::get(cx).tray.notify(NOTICE_TITLE, NOTICE);
            store.update(cx, |store, cx| store.change_settings(|settings| settings.tray_told = true, cx));
        }
        cx.notify();
    }

    /// Brings the window up as it was left, from the tray, from the taskbar or
    /// from behind other windows.
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One that was never on screen is put there by being activated.
        if !std::mem::take(&mut self.unshown) && (self.hidden || desktop::is_minimized(window)) {
            desktop::show(window);
        }
        self.hidden = false;
        window.activate_window();
        cx.notify();
    }

    /// The window has left the screen: minimised, perhaps.
    pub(super) fn minimized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if desktop::is_minimized(window) {
            self.was_minimized(window, cx);
        }
    }

    pub fn was_minimized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let when = crate::app::store(cx).read(cx).settings().ready().map(|settings| settings.when_minimized);
        let has_tray = desktop::get(cx).tray.is_there();
        if !self.hidden && behaviour::hides_when_minimized(when.unwrap_or_default(), has_tray) {
            self.hide(window, cx);
        }
    }

    pub fn tray_event(&mut self, event: TrayEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TrayEvent::Open => self.show(window, cx),
            TrayEvent::Settings => {
                self.show(window, cx);
                // Not over something that is being filled in.
                let typing = self.opened.as_ref().is_some_and(|open| open.holds_work(cx));
                if !(typing && gpui_kit::component::WindowExt::has_active_dialog(window, cx)) {
                    self.open_dialog(Dialog::Settings(SettingsSection::General), window, cx);
                }
            }
            TrayEvent::Quit => {
                if self.may_quit(window, cx) {
                    window.remove_window();
                }
            }
        }
    }

    pub(super) fn tell_tray(&mut self, cx: &mut Context<Self>) {
        let line = crate::app::store(cx).read(cx).jobs().ready().and_then(|jobs| work_line(jobs.iter()));
        if line != self.work_line {
            desktop::get(cx).tray.show_work(line.as_deref());
            self.work_line = line;
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_api::{JobId, JobInfo, JobKind, JobState, LiveProgress, Phase, Progress};

    use super::work_line;

    fn job(kind: JobKind, subject: &str, state: JobState) -> JobInfo {
        JobInfo {
            id: JobId::new(),
            kind,
            subject: subject.into(),
            collection: None,
            state,
            started: 0,
            finished: None,
            can_pause: false,
            can_cancel: true,
            can_retry: false,
            update: None,
        }
    }

    fn live(overall: Option<f32>) -> LiveProgress {
        let progress = Progress::new(Phase::Downloading);
        LiveProgress { progress, overall, bytes_per_second: None, seconds_left: None, peers: 0 }
    }

    #[test]
    fn the_tray_says_what_runs_and_how_far_it_is() {
        let waiting = job(JobKind::CreatePatch, "Docs", JobState::Queued);
        let update = job(JobKind::SwitchVersion, "Project Meridian", JobState::Running(live(Some(0.437))));
        let both = [waiting.clone(), update];
        assert_eq!(work_line(both.iter()).as_deref(), Some("Updating Project Meridian, 43 %"));
        assert_eq!(work_line([waiting].iter()).as_deref(), Some("Creating a patch for Docs"));
        let paused = job(JobKind::Download, "Kit", JobState::Paused(live(Some(0.5))));
        assert_eq!(work_line([paused].iter()).as_deref(), Some("Updating Kit, paused"));
        let over = job(JobKind::Download, "Kit", JobState::Cancelled);
        assert_eq!(work_line([over].iter()), None);
    }
}
