//! Getting a version, going back and switching from the folder itself: the
//! comparison, the work on the seam, and what is said once it has ended.
//! Whatever needs a decision is decided in the dialog that compares.

use gpui_kit::*;
use udm_api::{
    BuildId, CollectionId, ConflictChoice, Failure, InstallRequest, ItemDetail, JobId, JobInfo, JobOutcome, JobState,
    Relationship, UpdatePreview, UpdateSource, format,
};

use super::super::ItemPage;
use super::super::versions::date_line;
use super::{Folded, named, warned};
use crate::flows::change::model::{Choices, blocker, can_choose_history, loses_edits, nothing_to_do};
use crate::flows::request::JobRequest;
use crate::nav::{self, Dialog};
use crate::store::{JobWatch, perform, run_in};
use crate::theme::{dp, tokens};
use crate::ui::folder::lines::version_name;
use crate::ui::folder::{Lines, Piece};
use crate::ui::room::Room;
use crate::ui::seam::SeamState;
use crate::ui::{big, main_button, neutral_button, progress_line};

/// The comparison that was asked for. Dropping it cancels it.
struct Comparing {
    build: BuildId,
    _request: JobRequest,
    _task: Task<()>,
    watch: Option<JobWatch>,
}

/// What the folder page remembers about its own work.
#[derive(Default)]
pub(crate) struct Work {
    comparing: Option<Comparing>,
    /// The job that is changing the folder, and what was installed before it.
    running: Option<(JobId, Option<BuildId>)>,
    /// What was installed before the change that has just been made.
    done: Option<BuildId>,
    /// The version that could not be installed, and why.
    failed: Option<(BuildId, Failure)>,
}

impl Work {
    pub(super) fn comparing(&self) -> Option<BuildId> {
        self.comparing.as_ref().map(|comparing| comparing.build)
    }

    pub(super) fn stop_comparing(&mut self) {
        self.comparing = None;
    }

    pub(super) fn done(&self) -> Option<BuildId> {
        self.done
    }

    pub(super) fn failed(&self) -> Option<&(BuildId, Failure)> {
        self.failed.as_ref()
    }

    pub(super) fn running(&mut self, job: JobId, installed: Option<BuildId>) {
        if self.running.is_none_or(|(running, _)| running != job) {
            self.running = Some((job, installed));
            self.done = None;
            self.failed = None;
        }
    }

    /// What was told only until the page is left.
    pub(crate) fn forget_results(&mut self) {
        self.done = None;
        self.failed = None;
        self.comparing = None;
    }

    /// The details were read again: what they have overtaken is gone.
    pub(crate) fn known(&mut self, data: &ItemDetail) {
        let installed = data.versions.iter().find(|version| version.is_current).map(|version| version.build);
        if self.done.is_some() && self.done == installed {
            self.done = None;
        }
        if self.failed.as_ref().is_some_and(|(build, _)| installed == Some(*build)) {
            self.failed = None;
        }
    }

    pub(crate) fn finished(&mut self, item: CollectionId, job: &JobId, cx: &App) {
        let Some((running, before)) = self.running else { return };
        if running != *job {
            return;
        }
        self.running = None;
        let store = crate::app::store(cx);
        let Some(job) = store.read(cx).job(*job).filter(|job| job.collection == Some(item)) else { return };
        match (&job.state, job.update.as_ref().map(|update| &update.source)) {
            (JobState::Completed(_), _) => self.done = before,
            (JobState::Failed(failure), Some(UpdateSource::Version { build, .. })) => {
                self.failed = Some((*build, failure.clone()));
            }
            _ => {}
        }
    }
}

/// Whether the change needs no word from anybody: it loses nothing, switches
/// nothing off and nothing stands in its way.
fn goes_ahead(preview: &UpdatePreview) -> Option<InstallRequest> {
    let keep_previous = can_choose_history(preview) && preview.keep_previous_default;
    let choices = Choices { keep_previous, conflicts: ConflictChoice::Stop };
    // Only forward, to what is known to be newer, with what is there now kept.
    let clear = matches!(preview.relationship, Relationship::Newer(_))
        && (preview.from.is_none() || keep_previous)
        && blocker(preview, choices).is_none()
        && preview.conflicts.is_empty()
        && preview.dropped_packages.is_empty()
        && !loses_edits(preview, choices)
        && !nothing_to_do(preview);
    clear.then_some(InstallRequest { preview: preview.id, keep_previous, conflicts: ConflictChoice::Stop })
}

impl ItemPage {
    /// *Get*, *Update*, *Go back*, *Switch*: compare on the page, then go ahead,
    /// or show the decision.
    pub(crate) fn start(&mut self, source: UpdateSource, window: &mut Window, cx: &mut Context<Self>) {
        let UpdateSource::Version { build, .. } = source else {
            return nav::open_dialog(Dialog::Preview(source), window, cx);
        };
        self.work.failed = None;
        self.work.done = None;
        let request = JobRequest::new(cx);
        let ticket = request.ticket();
        let asked = source.clone();
        let task = run_in(
            window,
            cx,
            move |backend| {
                let job = backend.preview_update(asked)?;
                Ok(ticket.started(backend, job))
            },
            move |page: &mut Self, result, window, cx| match result {
                Ok(job) => {
                    let source = source.clone();
                    let watch = JobWatch::new(job, window, cx, move |page: &mut Self, job, window, cx| {
                        page.compared(&source, &job.state, window, cx)
                    });
                    if let Some(comparing) = &mut page.work.comparing {
                        comparing.watch = Some(watch);
                    }
                }
                Err(failure) => {
                    page.work.comparing = None;
                    page.work.failed = Some((build, failure));
                    cx.notify();
                }
            },
        );
        self.work.comparing = Some(Comparing { build, _request: request, _task: task, watch: None });
        cx.notify();
    }

    fn compared(&mut self, source: &UpdateSource, state: &JobState, window: &mut Window, cx: &mut Context<Self>) {
        let Some(build) = self.work.comparing() else { return };
        match state {
            JobState::Completed(JobOutcome::Preview(preview)) => {
                // The comparison has ended, so dropping its request cancels nothing.
                self.work.comparing = None;
                match goes_ahead(preview) {
                    Some(install) => perform(window, cx, None, move |backend| backend.install(install)),
                    None => nav::open_dialog(Dialog::Preview(source.clone()), window, cx),
                }
            }
            JobState::Failed(failure) => {
                self.work.comparing = None;
                self.work.failed = Some((build, failure.clone()));
            }
            JobState::Cancelled => self.work.comparing = None,
            _ => return,
        }
        cx.notify();
    }

    /// The change under way: the version it brings, the seam and its controls.
    pub(super) fn working(
        &self,
        data: &ItemDetail,
        job: &JobInfo,
        room: &Room,
        mut shown: Vec<BuildId>,
        cx: &mut Context<Self>,
    ) -> Folded {
        let t = tokens(cx);
        let page = cx.weak_entity();
        let installed = data.versions.iter().find(|version| version.is_current);
        let mut old = match installed {
            Some(version) => Lines::new("Installed", named(version, room, &page, cx))
                .date(div().text_color(t.fg_muted).child(date_line(version, &data.versions))),
            None => Lines::new("Installed", div().text_color(t.fg_muted).child("Nothing downloaded yet")),
        };
        old = old.note_plain("Your files are changed only when everything is ready.");
        let to = job.update.as_ref().map(|update| update.to.clone());
        let title = to.as_ref().and_then(|to| to.title.clone()).unwrap_or_else(|| "Unknown version".into());
        let (amount, paused) = match &job.state {
            JobState::Running(live) => (live.overall.unwrap_or(0.), false),
            JobState::Paused(live) => (live.overall.unwrap_or(0.), true),
            _ => (0., false),
        };
        let seam = match &job.state {
            JobState::Queued => SeamState::Waiting,
            _ if paused => SeamState::Paused(amount),
            _ => SeamState::Sewing(amount),
        };
        // The version that is coming stands in the folder, not below it as well.
        let coming = match job.update.as_ref().map(|update| &update.source) {
            Some(UpdateSource::Version { build, .. }) => data.versions.iter().find(|version| version.build == *build),
            _ => None,
        };
        shown.extend(coming.map(|version| version.build));
        let name = match coming {
            Some(version) => named(version, room, &page, cx),
            None => version_name(title, room).truncate().into_any_element(),
        };
        let id = job.id;
        let pause = job.can_pause.then(|| {
            let (label, name) = if paused { ("Resume", "resume-work") } else { ("Pause", "pause-work") };
            big(neutral_button(name, label))
                .on_click(move |_, window, cx| {
                    perform(window, cx, None, move |b| if paused { b.resume_job(id) } else { b.pause_job(id) });
                })
                .into_any_element()
        });
        let cancel = job.can_cancel.then(|| {
            big(neutral_button("cancel-work", "Cancel"))
                .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.cancel_job(id)))
                .into_any_element()
        });
        let size = job
            .update
            .as_ref()
            .filter(|update| update.download_bytes > 0)
            .map(|update| format!("{} to download", format::bytes(update.download_bytes)));
        let words = progress_line(job);
        let label = if paused { "Paused" } else { "Getting it ready" };
        let mut new = Lines::new(label, name)
            .date(div().text_color(t.fg_muted).child(words))
            .action(pause.into_iter().chain(cancel));
        if let Some(size) = size {
            new = new.note_plain(&size);
        }
        Folded { old: Piece::lines(old), new: Some(Piece::lines(new)), seam, apart: true, shown, work: label.into() }
    }

    /// Just installed: the version from before stays in reach until the page is
    /// left.
    pub(super) fn done(
        &self,
        data: &ItemDetail,
        before: &udm_api::VersionInfo,
        installed_lines: impl Fn(AnyElement, &App) -> Lines,
        room: &Room,
        mut shown: Vec<BuildId>,
        cx: &mut Context<Self>,
    ) -> Folded {
        let t = tokens(cx);
        let page = cx.weak_entity();
        let (item, build) = (data.item.id, before.build);
        let back = big(neutral_button("go-back", "Go back"))
            .accessibility_label(format!("Go back: {}", before.title()))
            .on_click(cx.listener(move |page, _, window, cx| {
                page.start(UpdateSource::Version { item, build }, window, cx);
            }));
        let new = Lines::new("Before", named(before, room, &page, cx))
            .date(div().text_color(t.fg_muted).child(date_line(before, &data.versions)))
            .action([back.into_any_element()]);
        let old = installed_lines("Installed".into_any_element(), cx);
        shown.push(build);
        Folded {
            old: Piece::lines(old),
            new: Some(Piece::lines(new)),
            seam: SeamState::Done,
            apart: false,
            shown,
            work: "Done".into(),
        }
    }

    /// The new piece after a change that did not happen.
    pub(super) fn failed(
        &self,
        failed: &(BuildId, Failure),
        data: &ItemDetail,
        room: &Room,
        cx: &mut Context<Self>,
    ) -> Piece {
        let t = tokens(cx);
        let page = cx.weak_entity();
        let (build, failure) = (failed.0, &failed.1);
        let item = data.item.id;
        let version = data.versions.iter().find(|version| version.build == build);
        let name = match version {
            Some(version) => named(version, room, &page, cx),
            None => div().child("Unknown version").into_any_element(),
        };
        let again = failure.can_retry.then(|| {
            big(main_button("try-again", "Try again"))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.start(UpdateSource::Version { item, build }, window, cx);
                }))
                .into_any_element()
        });
        let close = big(neutral_button("close-failure", "Close")).on_click(cx.listener(|page, _, _, cx| {
            page.work.failed = None;
            cx.notify();
        }));
        let why = div()
            .flex()
            .flex_col()
            .gap(dp(4.0))
            .child(div().text_color(t.fg).child(failure.title.clone()))
            .child(div().text_color(t.fg_muted).child(failure.advice.clone()));
        let lines = Lines::new(warned("Not installed", cx), name)
            .date(why)
            .action(again.into_iter().chain([close.into_any_element()]));
        Piece::lines(lines)
    }
}
