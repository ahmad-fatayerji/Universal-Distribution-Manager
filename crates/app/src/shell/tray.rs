//! The window and the tray: going there and coming back, what is asked through
//! the icon, and what the icon says about running work. Work, watching folders and
//! sharing go on there; a window that is not on screen draws nothing.

use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use udm_api::{JobInfo, JobKind, JobState};

use super::Shell;
use crate::desktop::{self, TrayEvent, behaviour};
use crate::nav::{Dialog, Place, SettingsSection};

const NOTICE_TITLE: &str = "UDM is still running";
const NOTICE: &str = "It is in the tray, beside the clock. You can change this in Settings, General.";

/// How long what the icon says stands at least. Each change is a call to the
/// taskbar, which the window would wait for.
const LINE_STANDS: Duration = Duration::from_secs(1);

/// The tooltip has room for 127, and the share of the work comes last.
const LONGEST_LINE: usize = 80;

/// On one line, however long a name is and whatever is in it.
pub(super) fn one_line(text: &str) -> String {
    let mut line: String = text.chars().map(|letter| if letter.is_control() { ' ' } else { letter }).collect();
    if line.encode_utf16().count() > LONGEST_LINE {
        while line.encode_utf16().count() >= LONGEST_LINE {
            line.pop();
        }
        line.truncate(line.trim_end().len());
        line.push('\u{2026}');
    }
    line
}

/// One line about the first task that runs, or else the first that waits, such as
/// "Updating Project Meridian, 43 %".
fn work_line<'a>(jobs: impl Iterator<Item = &'a JobInfo> + Clone) -> Option<String> {
    let running = jobs.clone().find(|job| matches!(job.state, JobState::Running(_)));
    let job = running.or_else(|| jobs.clone().find(|job| job.state.is_active()))?;
    let what = one_line(&match job.kind {
        JobKind::Download | JobKind::InstallPatch | JobKind::SwitchVersion | JobKind::SwitchProfile => {
            format!("Updating {}", job.subject)
        }
        _ => crate::ui::job_title(job),
    });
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
        // Said once, ever, and only when somebody can see it.
        if store.read(cx).settings().ready().is_some_and(|settings| !settings.tray_told)
            && desktop::get(cx).tray.notify(NOTICE_TITLE, NOTICE)
        {
            self.notice = None;
            store.update(cx, |store, cx| store.change_settings(|settings| settings.tray_told = true, cx));
        }
        cx.notify();
    }

    /// Brings the window up as it was left, from the tray, from the taskbar or
    /// from behind other windows.
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One that was never on screen is put there by being activated.
        if std::mem::take(&mut self.unshown) {
            window.activate_window();
            desktop::bring_up(window, cx);
        } else {
            desktop::bring_up(window, cx);
            window.activate_window();
        }
        self.hidden = false;
        cx.notify();
    }

    /// The window came to the screen or left it, perhaps by the hand of another
    /// program.
    pub(super) fn seen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if desktop::is_minimized(window) {
            return self.was_minimized(window, cx);
        }
        let hidden = desktop::is_on_screen(window).map_or(self.hidden, |on_screen| !on_screen);
        if hidden != self.hidden {
            self.hidden = hidden;
            cx.notify();
        }
    }

    pub fn was_minimized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hidden || desktop::has_system_dialog(window) {
            return;
        }
        let when = crate::app::store(cx).read(cx).settings().ready().map(|settings| settings.when_minimized);
        if behaviour::hides_when_minimized(when.unwrap_or_default(), desktop::get(cx).tray.is_there()) {
            self.hide(window, cx);
        }
    }

    pub fn tray_event(&mut self, event: TrayEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TrayEvent::Open => self.show(window, cx),
            TrayEvent::Settings => self.show_from_tray(None, window, cx),
            TrayEvent::Notice => {
                let place = self.notice.take();
                self.show_from_tray(place, window, cx);
            }
            TrayEvent::Quit => self.quit(window, cx),
            // Nobody could reach it any more.
            TrayEvent::Lost if self.hidden => self.show(window, cx),
            TrayEvent::Lost => {}
        }
    }

    /// Shows the window with a page, or else with the settings, as the notice about
    /// the tray says.
    fn show_from_tray(&mut self, place: Option<Place>, window: &mut Window, cx: &mut Context<Self>) {
        self.show(window, cx);
        // Not over something that is being filled in, nor on the way out.
        let typing = self.opened.as_ref().is_some_and(|open| open.holds_work(cx));
        if self.is_closing() || typing && window.has_active_dialog(cx) {
            return;
        }
        match place {
            Some(place) => self.go(place, window, cx),
            None => self.open_dialog(Dialog::Settings(SettingsSection::General), window, cx),
        }
    }

    /// Says beside the icon what runs, or that UDM is about to end.
    pub(super) fn tell_tray(&mut self, cx: &mut Context<Self>) {
        // Said when the line before has stood long enough.
        if self.telling.is_some() {
            return;
        }
        let line = match self.is_closing() {
            true => Some("Quitting. Tasks are being stopped safely.".into()),
            false => crate::app::store(cx).read(cx).jobs().ready().and_then(|jobs| work_line(jobs.iter())),
        };
        if line == self.work_line {
            return;
        }
        desktop::get(cx).tray.show_work(line.as_deref());
        self.work_line = line;
        self.telling = Some(cx.spawn(async move |shell, cx| {
            cx.background_executor().timer(LINE_STANDS).await;
            let _ = shell.update(cx, |shell, cx| {
                shell.telling = None;
                shell.tell_tray(cx);
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::{TestAppContext, VisualTestContext};
    use udm_api::{Backend as _, JobId, JobInfo, JobKind, JobState, LiveProgress, Phase, Progress};

    use super::work_line;
    use crate::cli::DemoState;
    use crate::desktop::TrayEvent;
    use crate::nav::Dialog;
    use crate::shell::Start;
    use crate::testing::App;

    fn job(kind: JobKind, subject: &str, state: JobState) -> JobInfo {
        JobInfo {
            id: JobId::new(),
            kind,
            subject: subject.into(),
            collection: None,
            person: None,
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

    #[test]
    fn a_long_or_odd_name_leaves_the_line_whole() {
        let line = |name: &str| {
            let running = JobState::Running(live(Some(1.0)));
            work_line([job(JobKind::SwitchVersion, name, running)].iter()).expect("work")
        };
        assert_eq!(line("Two\r\nlines\tand a tab"), "Updating Two  lines and a tab, 100 %");
        for letter in ["a", "\u{1f600}", "\u{4e2d}"] {
            let long = line(&letter.repeat(300));
            assert!(long.ends_with("\u{2026}, 100 %"), "{long}");
            assert!("UDM, sample data\n".len() + long.encode_utf16().count() < 127, "{long}");
        }
        let fits = "n".repeat(super::LONGEST_LINE - "Updating ".len());
        assert_eq!(line(&fits), format!("Updating {fits}, 100 %"));
    }

    fn close(app: &App, cx: &mut TestAppContext) {
        assert!(!VisualTestContext::from_window(app.window, cx).simulate_close(), "it only goes to the tray");
        cx.run_until_parked();
    }

    fn ask(app: &App, cx: &mut TestAppContext, event: TrayEvent) {
        app.act(cx, |window, cx| app.shell.update(cx, |shell, cx| shell.tray_event(event, window, cx)));
    }

    fn is_hidden(app: &App, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| app.shell.read(cx).is_hidden())
    }

    #[gpui_kit::test]
    async fn the_icon_follows_the_work_once_a_second_at_most(cx: &mut TestAppContext) {
        let app = App::open(cx, 900.0).await;
        let line = |app: &App| app.tray.work.borrow().clone();
        app.advance(cx, 0.1);
        let first = line(&app).expect("the sample world works");
        app.advance(cx, 3.0);
        assert_eq!(line(&app).as_ref(), Some(&first), "the taskbar is left alone for a while");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let now = cx.read(|cx| work_line(crate::app::store(cx).read(cx).jobs().ready().expect("jobs").iter()));
        assert!(now.is_some() && now.as_ref() != Some(&first), "it went on");
        assert_eq!(line(&app), now, "and then says what is true, also if nothing follows");
    }

    #[gpui_kit::test]
    async fn a_notice_that_nobody_would_see_is_kept_for_the_next_time(cx: &mut TestAppContext) {
        let app = App::start(cx, DemoState::Calm, Start::default(), 1120.0, 740.0).await;
        let told = |app: &App| app.backend.settings().expect("settings").tray_told;
        app.tray.busy.set(true);
        close(&app, cx);
        assert!(is_hidden(&app, cx) && !told(&app));
        ask(&app, cx, TrayEvent::Open);
        app.tray.busy.set(false);
        close(&app, cx);
        assert!(told(&app));
        assert_eq!(app.tray.notices.borrow().len(), 1);
    }

    #[gpui_kit::test]
    async fn a_window_without_its_icon_comes_up(cx: &mut TestAppContext) {
        let app = App::start(cx, DemoState::Calm, Start::default(), 1120.0, 740.0).await;
        close(&app, cx);
        ask(&app, cx, TrayEvent::Lost);
        assert!(!is_hidden(&app, cx));
    }

    #[gpui_kit::test]
    async fn what_is_being_filled_in_is_still_there_after_the_tray(cx: &mut TestAppContext) {
        let app = App::start(cx, DemoState::Calm, Start::default(), 1120.0, 740.0).await;
        app.dialog(cx, Dialog::Group { id: None });
        app.input(cx, "Testers");
        for event in [TrayEvent::Open, TrayEvent::Settings] {
            close(&app, cx);
            ask(&app, cx, event);
            assert!(!is_hidden(&app, cx));
            assert!(matches!(app.open_dialog(cx), Some(Dialog::Group { .. })), "{event:?}");
            assert!(!app.is_disabled(cx, "Create group"), "with its name");
        }
        app.press(cx, "escape");
        ask(&app, cx, TrayEvent::Settings);
        assert!(matches!(app.open_dialog(cx), Some(Dialog::Settings(_))));
    }
}
