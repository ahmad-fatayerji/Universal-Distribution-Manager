//! Getting a version, going back, switching and restoring, as the folder itself
//! tells it: the comparison, the work on the seam, and what became of it. Whatever
//! needs a decision is decided in the dialog.

use gpui_kit::assets::IconName;
use gpui_kit::*;
use udm_api::{
    BuildId, Failure, ItemDetail, ItemStatus, JobId, JobInfo, JobKind, JobState, PatchTarget, PeerRef, RecoveryAction,
    Relationship, UpdateSource, VersionInfo, peer_names,
};

use super::super::ItemPage;
use super::super::versions::files_here;
use super::installed::size_words;
use super::launcher::{gone_words, patch_from};
use super::next::{get_label, verbs};
use super::{Folded, Scene, muted, named, named_as, plain_name, small_work};
use crate::flows::change::{Asked, Next};
use crate::flows::on_page;
use crate::store::perform;
use crate::theme::{dp, tokens};
use crate::ui::folder::lines::said;
use crate::ui::folder::{Lines, Piece};
use crate::ui::person::{Disc, discs, person_label};
use crate::ui::seam::SeamState;
use crate::ui::{big, failure_dialog, icon, neutral_button, progress_line, quiet_button};

/// What could not be done, and how to try it again.
struct Failed {
    failure: Failure,
    source: Option<UpdateSource>,
    /// The version it was about, as it was called then.
    name: Option<SharedString>,
    /// The task that failed. The next attempt takes its place.
    job: Option<JobId>,
}

/// What the folder page remembers about its own work.
#[derive(Default)]
pub(in super::super) struct Work {
    asked: Option<Asked>,
    /// The version that was installed when the page last knew.
    installed: Option<BuildId>,
    /// What was installed before the change that was just made.
    before: Option<BuildId>,
    /// While the files differ from the installed version: who changed them, as far
    /// as the launcher says.
    changed_by: Option<Option<String>>,
    /// The same, once another version has been recorded in their place.
    replaced: Option<Option<String>>,
    /// The version that a launcher has installed, and which one that is. Recorded
    /// it says so only here.
    brought: Option<(BuildId, String)>,
    /// The offer that is being got, so that its end can be told.
    offer: Option<(BuildId, PeerRef)>,
    failed: Option<Failed>,
    /// How the interrupted update is being ended.
    pub(super) resolving: Option<RecoveryAction>,
    /// The page is the one shown, so it may ask something.
    in_front: bool,
}

impl Work {
    /// The page is left: what was told only until then is gone. What was asked
    /// for goes on.
    pub fn left(&mut self) {
        self.in_front = false;
        (self.before, self.replaced, self.failed) = (None, None, None);
    }

    pub(super) fn is_in_front(&self) -> bool {
        self.in_front
    }

    /// The details were read again.
    pub fn known(&mut self, data: &ItemDetail) {
        let installed = data.versions.iter().find(|version| version.is_current).map(|version| version.build);
        if self.installed != installed {
            self.before = self.installed;
            self.installed = installed;
            // What this app put in the place of the changed files is nobody else's.
            self.replaced = self.changed_by.take().filter(|_| is_recorded(data));
            if let (Some(build), Some(Some(launcher))) = (installed, &self.replaced) {
                self.brought = Some((build, launcher.clone()));
            }
            self.failed = None;
        }
        match &data.changes {
            Some(changes) => self.changed_by = Some(changes.updated_by.clone()),
            // While the folder is read the old changes still hold.
            None if data.item.status != ItemStatus::Busy => self.changed_by = None,
            None => {}
        }
    }

    /// The version whose files another program replaced, just after what came in
    /// their place was recorded.
    pub fn just_replaced(&self) -> Option<BuildId> {
        self.before.filter(|_| self.replaced.is_some())
    }

    /// "Installed by Steam", just after its update was recorded.
    pub(super) fn installed_by(&self) -> Option<String> {
        self.replaced.clone().flatten().map(|launcher| format!("Installed by {launcher}"))
    }
}

/// Whether the installed version was found in the folder, and not installed by this
/// app.
fn is_recorded(data: &ItemDetail) -> bool {
    let installed = data.versions.iter().find(|version| version.is_current);
    installed.is_some_and(|version| version.dates.scanned > version.dates.installed)
}

/// The kinds of work that the seam of the folder page is sewn for.
pub(crate) fn is_change(kind: JobKind) -> bool {
    matches!(
        kind,
        JobKind::Download | JobKind::SwitchVersion | JobKind::InstallPatch | JobKind::SwitchProfile | JobKind::Recovery
    )
}

/// What a change is, in the words of the folder page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Doing {
    Getting,
    /// Everything it needs is here.
    Changing,
    GoingBack,
    Restoring,
    AddOns,
}

impl Doing {
    pub(crate) fn of(job: &JobInfo, coming: Option<&VersionInfo>) -> Self {
        let update = job.update.as_ref();
        match update.map(|update| &update.source) {
            Some(UpdateSource::Restore { .. }) => return Self::Restoring,
            Some(UpdateSource::Profile { .. }) => return Self::AddOns,
            _ if job.kind == JobKind::SwitchProfile => return Self::AddOns,
            _ => {}
        }
        if coming.is_some_and(|version| matches!(version.relationship, Relationship::Older(_))) {
            return Self::GoingBack;
        }
        match update.is_some_and(|update| update.download_bytes > 0) {
            true => Self::Getting,
            false => Self::Changing,
        }
    }
}

impl ItemPage {
    /// *Get*, *Update*, *Go back*, *Switch*: compare, then go ahead, or show the
    /// decision.
    pub(crate) fn start(&mut self, source: UpdateSource, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(Asked::new(source, window, cx, |page: &mut Self, window, cx| page.go_on(window, cx)), window, cx);
    }

    /// *Go back* to what was in the folder before another program changed it. That
    /// it was there before is certain, also where nobody knows which is newer.
    pub(super) fn go_back(&mut self, source: UpdateSource, window: &mut Window, cx: &mut Context<Self>) {
        let asked = Asked::new(source, window, cx, |page: &mut Self, window, cx| page.go_on(window, cx));
        self.ask(asked.going_back(cx), window, cx);
    }

    fn ask(&mut self, asked: Asked, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(failed) = self.work.failed.take()
            && let Some(job) = failed.job
        {
            perform(window, cx, None, move |backend| backend.dismiss_job(job));
        }
        self.work.asked = Some(asked);
        cx.notify();
    }

    /// Goes on with what was asked for on Home.
    pub(crate) fn take_over(&mut self, asked: Asked, window: &mut Window, cx: &mut Context<Self>) {
        self.work.asked = Some(asked.handed_to(window, cx, |page: &mut Self, window, cx| page.go_on(window, cx)));
        self.go_on(window, cx);
    }

    /// The page is shown: what was asked for may need an answer now.
    pub(in super::super) fn in_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.work.in_front = true;
        self.tell_of_update(window, cx);
        self.go_on(window, cx);
    }

    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(asked) = self.work.asked.take() else { return };
        match asked.go_on(self.work.in_front, window, cx) {
            Next::Wait => self.work.asked = Some(asked),
            Next::Over => {}
            Next::Failed(failure) => {
                let source = Some(asked.source.clone());
                self.work.failed = Some(Failed { failure, name: self.name_of(&asked.source, cx), source, job: None });
            }
        }
        cx.notify();
    }

    fn name_of(&self, source: &UpdateSource, cx: &App) -> Option<SharedString> {
        let UpdateSource::Version { build, .. } = source else { return None };
        let data = self.detail.read(cx).ready()?;
        let version = data.versions.iter().find(|version| version.build == *build)?;
        Some(version.title().to_string().into())
    }

    /// A task of this folder began or moved on: whose offer it is may be gone when
    /// it has failed.
    pub(in super::super) fn follow_work(&mut self, cx: &App) {
        let store = crate::app::store(cx).read(cx);
        let job = store.item(self.id).and_then(|item| store.job(item.active_job?)).filter(|job| is_change(job.kind));
        let Some(build) = job.and_then(|job| Some(job.update.as_ref()?.to.build)) else { return };
        if self.work.offer.as_ref().is_some_and(|(known, _)| *known == build) {
            return;
        }
        let people = store.people();
        let offer = people.incoming.iter().find(|offer| offer.item == self.id && offer.version.build == build);
        self.work.offer = offer.map(|offer| (build, offer.from.clone()));
    }

    pub(in super::super) fn work_ended(&mut self, job: &JobInfo, window: &mut Window, cx: &mut Context<Self>) {
        self.tell_of_copy(job, window, cx);
        if job.collection != Some(self.id) || !is_change(job.kind) {
            return;
        }
        self.work.resolving = None;
        self.work.failed = match &job.state {
            JobState::Failed(failure) => Some(Failed {
                failure: failure.clone(),
                source: job.update.as_ref().map(|update| update.source.clone()),
                name: job.update.as_ref().and_then(|update| update.to.title.clone()).map(Into::into),
                job: Some(job.id),
            }),
            _ => None,
        };
    }

    /// The comparison, while it runs.
    pub(super) fn comparing(&self, scene: &Scene, cx: &mut Context<Self>) -> Option<Folded> {
        let source = self.work.asked.as_ref().map(|asked| &asked.source)?;
        let next = match source {
            UpdateSource::Version { build, .. } => scene.version(*build),
            _ => None,
        };
        let cancel = neutral_button("cancel-compare", "Cancel").on_click(cx.listener(|page, _, _, cx| {
            page.work.asked = None;
            cx.notify();
        }));
        let name = match next {
            Some(version) => named(version, &scene.room, &scene.page, cx),
            None => plain_name("Unknown version", &scene.room, cx, true).into_any_element(),
        };
        let new = Lines::new("Comparing", name)
            .date(muted("Your files are only read.", cx))
            .action([big(cancel).into_any_element()]);
        Some(Folded {
            old: Piece::lines(scene.installed_lines("Installed", cx).action([size_words(scene, cx)])),
            new: Some(Piece::lines(new)),
            seam: SeamState::Rest,
            apart: next.is_some_and(|version| !files_here(version)),
            shown: scene.shown(next),
            work: "Comparing".into(),
        })
    }

    /// The change under way: the version it brings, the seam and its controls.
    pub(super) fn working(&self, scene: &Scene, job: &JobInfo, cx: &mut Context<Self>) -> Folded {
        let update = job.update.as_ref();
        let coming = match update.map(|update| &update.source) {
            Some(UpdateSource::Version { build, .. }) => scene.version(*build),
            _ => update.and_then(|update| scene.version(update.to.build)).filter(|version| !version.is_current),
        };
        let doing = Doing::of(job, coming);
        let paused = on_page::is_paused(job);
        let label = |words: &str| -> SharedString { if paused { "Paused".into() } else { words.to_string().into() } };
        let pause = on_page::pause_button(job).map(|button| match paused {
            true => big(button).into_any_element(),
            false => {
                let id = job.id;
                let pause = quiet_button("pause-work", None, "Pause", cx);
                pause
                    .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.pause_job(id)))
                    .into_any_element()
            }
        });
        let cancel = big(on_page::cancel_button(job, cx)).into_any_element();
        let controls = match paused {
            true => pause.into_iter().chain([cancel]).collect::<Vec<_>>(),
            false => [cancel].into_iter().chain(pause).collect(),
        };
        // It changes with every tick: it has a width of its own, so that nothing
        // beside or below it moves. The time left goes below the amount as a whole.
        let words = || {
            let line = progress_line(job);
            let (done, left) = match line.rsplit_once(", ") {
                Some((done, left)) if left.ends_with(" left") => (format!("{done},"), Some(left.to_string())),
                _ => (line, None),
            };
            let words = div().flex_1().min_w(dp(132.0)).flex().flex_wrap().gap_x(dp(4.0));
            words.child(muted(done, cx)).children(left.map(|left| muted(left, cx)))
        };
        let costs = on_page::costs(job);

        if matches!(doing, Doing::Restoring | Doing::AddOns) {
            let what = if doing == Doing::Restoring { "Restoring" } else { "Changing the add-ons" };
            let seam = small_work(job, "restoring-seam", false, cx).into_any_element();
            let lines = scene.installed_lines(label(what), cx).action([seam].into_iter().chain(controls));
            let lines = match costs {
                Some(costs) => lines.note_plain(costs),
                None => lines,
            };
            return scene.one(lines, what);
        }

        let name = match (coming, update.map(|update| &update.to)) {
            (Some(version), _) => named(version, &scene.room, &scene.page, cx),
            (None, to) => {
                let title = to.and_then(|to| to.title.clone());
                let known = title.is_some();
                let title = title.unwrap_or_else(|| "Unknown version".into());
                plain_name(title, &scene.room, cx, !known).into_any_element()
            }
        };
        let what = match doing {
            Doing::Getting => {
                let offer = self.work.offer.as_ref().filter(|(build, _)| update.is_some_and(|u| u.to.build == *build));
                let from = match (offer, coming) {
                    (Some((_, from)), _) => vec![from.clone()],
                    (None, Some(version)) => version.peers.clone(),
                    _ => Vec::new(),
                };
                match from.is_empty() || paused {
                    true => said(label("Getting it")),
                    false => {
                        let words = format!("Getting it from {}", peer_names(&from));
                        let faces = from.iter().map(|who| Disc::of(who, &scene.people)).collect();
                        person_label(discs(faces, tokens(cx).piece), words).into_any_element()
                    }
                }
            }
            Doing::GoingBack => said(label("Going back")),
            _ => said(label("Changing to it")),
        };
        let mut lines = Lines::new(what, name);
        if let Some(version) = coming {
            lines = lines.date(scene.date(version, cx));
        }
        if let Some(costs) = costs {
            lines = lines.note_plain(costs);
        }
        let lines = lines.action(controls.into_iter().chain([words().into_any_element()]));
        let installed = scene.installed_lines("Installed", cx).action([size_words(scene, cx)]);
        let back = doing == Doing::GoingBack;
        // The older one stands in the old piece, whichever way it goes.
        let (old, new) = if back { (lines, installed) } else { (installed, lines) };
        Folded {
            old: Piece::lines(old),
            new: Some(Piece::lines(new)),
            seam: on_page::seam(job),
            apart: doing == Doing::Getting,
            shown: scene.shown(coming),
            work: match doing {
                Doing::GoingBack => "Going back".into(),
                Doing::Getting => "Getting a version".into(),
                _ => "Changing the version".into(),
            },
        }
    }

    /// Just changed: the version from before stays in reach until the page is
    /// left.
    pub(super) fn afterwards(&self, scene: &Scene, cx: &mut Context<Self>) -> Option<Folded> {
        let before = scene.version(self.work.before?).filter(|version| !version.is_current)?;
        let here = files_here(before);
        let replaced = self.work.replaced.as_ref();
        if !here && replaced.is_none() {
            return None;
        }
        let (item, build) = (scene.item.id, before.build);
        let gone_back = matches!(before.relationship, Relationship::Newer(_));
        // One has just gone back from it, so it is not something to go back to.
        let brought = self.work.brought.as_ref().filter(|(brought, _)| *brought == build);
        let undone = gone_back || brought.is_some();
        let title = match brought.filter(|_| before.title.is_none()) {
            Some((_, launcher)) => format!("What {launcher} had installed"),
            None => before.title().to_string(),
        };
        let lines = Lines::new("Before", named_as(before, title.clone(), &scene.room, &scene.page, cx));
        let lines = match (replaced, here) {
            (_, true) => {
                let (label, spoken) = match undone {
                    true => get_label(before, verbs(before.relationship, true)),
                    false => ("Go back".to_string(), format!("Go back to {title}")),
                };
                let button = big(neutral_button("go-back", label)).accessibility_label(spoken).on_click(cx.listener(
                    move |page, _, window, cx| {
                        let source = UpdateSource::Version { item, build };
                        match undone {
                            true => page.start(source, window, cx),
                            false => page.go_back(source, window, cx),
                        }
                    },
                ));
                lines.date(scene.date(before, cx)).action([button.into_any_element()])
            }
            (Some(by), false) => {
                let to = scene.installed.map(|to| PatchTarget::KnownVersion { item, build: to.build })?;
                lines.date(muted(gone_words(by.as_deref()), cx)).action([patch_from(scene, before, to, cx)])
            }
            (None, false) => lines.date(scene.date(before, cx)),
        };
        // With what the change left to settle, e.g. an add-on that was switched off.
        let installed = self.installed(scene, cx);
        let (old, new) = if gone_back { (installed, lines) } else { (lines, installed) };
        Some(Folded {
            old: Piece::lines(old),
            new: Some(Piece::lines(new)),
            seam: SeamState::Done,
            apart: false,
            shown: scene.shown(Some(before)),
            work: "Done".into(),
        })
    }

    /// A change that did not happen: why, and how to go on.
    pub(super) fn not_done(&self, scene: &Scene, cx: &mut Context<Self>) -> Option<Folded> {
        let failed = self.work.failed.as_ref()?;
        let t = tokens(cx);
        let version = match &failed.source {
            Some(UpdateSource::Version { build, .. }) => scene.version(*build),
            _ => None,
        };
        let taken_back = self.work.offer.as_ref().filter(|(build, from)| {
            let offers = &scene.people.incoming;
            let there = |offer: &udm_api::IncomingOffer| {
                offer.item == scene.item.id && offer.version.build == *build && offer.from.id == from.id
            };
            version.is_some_and(|version| version.build == *build && !files_here(version))
                && failed.job.is_some()
                && !offers.iter().any(there)
        });
        let caption = |words: String| {
            div()
                .flex()
                .items_center()
                .gap(dp(10.0))
                .min_w_0()
                .child(icon(IconName::CircleAlert, 16.0, t.danger))
                .child(div().min_w_0().truncate().text_color(t.fg).child(said(words)))
        };
        let name = |cx: &App| match (version, &failed.name) {
            (Some(version), _) => Some(named(version, &scene.room, &scene.page, cx)),
            (None, Some(name)) => Some(plain_name(name.clone(), &scene.room, cx, false).into_any_element()),
            (None, None) => None,
        };
        let details = {
            let failure = failed.failure.clone();
            quiet_button("failure-details", None, "Details", cx)
                .on_click(move |_, window, cx| failure_dialog(failure.clone(), window, cx))
                .into_any_element()
        };
        if let Some((_, from)) = taken_back {
            let title = failed.name.clone().unwrap_or_else(|| "The version".into());
            let who = &from.name;
            let lines = Lines::new(caption(format!("{title} is no longer offered")), name(cx)?)
                .note_plain(&format!("{who} took it back or does not have it any more. Your files were not changed."))
                .action([details]);
            return Some(self.beside_installed(scene, lines, version, cx));
        }
        let again = failed.source.clone().filter(|_| failed.failure.can_retry).map(|source| {
            big(neutral_button("try-again", "Try again"))
                .on_click(cx.listener(move |page, _, window, cx| page.start(source.clone(), window, cx)))
                .into_any_element()
        });
        let buttons = again.into_iter().chain([details]);
        let advice = muted(failed.failure.advice.clone(), cx).max_w(dp(330.0));
        let caption = caption(failed.failure.title.clone());
        Some(match name(cx) {
            Some(name) => {
                self.beside_installed(scene, Lines::new(caption, name).date(advice).action(buttons), version, cx)
            }
            // A restore: it is about what is installed.
            None => {
                scene.one(scene.installed_lines(caption, cx).note_plain(&failed.failure.advice).action(buttons), "")
            }
        })
    }

    fn beside_installed(
        &self,
        scene: &Scene,
        new: Lines,
        version: Option<&VersionInfo>,
        cx: &mut Context<Self>,
    ) -> Folded {
        Folded {
            old: Piece::lines(self.installed(scene, cx)),
            new: Some(Piece::lines(new)),
            seam: SeamState::Rest,
            apart: version.is_none_or(|version| !files_here(version)),
            shown: scene.shown(version),
            work: "".into(),
        }
    }
}
