//! A folder that a launcher has updated: the version from before in the old
//! piece, what the launcher brought in the new one, and what can still be done.
//! Nothing is recorded by itself.

use gpui_kit::{Context, IntoElement, SharedString, Window};
use udm_api::{JobInfo, JobKind, JobState, UpdateSource, VersionInfo, format};

use super::super::{ItemPage, keep, words};
use super::next::beside_words;
use super::{Folded, Scene, muted, named, plain_name};
use crate::nav::{self, ItemTab};
use crate::store::perform;
use crate::theme::tokens;
use crate::ui::folder::{Lines, Piece};
use crate::ui::seam::SeamState;
use crate::ui::{ButtonExt as _, ConfirmSpec, big, main_button, neutral_button, toast_info, toast_offer, toast_told};

/// Why a version cannot be gone back to whose files were replaced from outside.
pub(super) fn gone_words(by: Option<&str>) -> String {
    match by {
        Some(launcher) => format!("{launcher} replaced its files. You can\u{2019}t go back to it."),
        None => "Another program changed its files. You can\u{2019}t go back to it.".into(),
    }
}

impl ItemPage {
    /// What is asked before going back in a folder that a launcher updates.
    pub(super) fn go_back_question(&self, scene: &Scene, before: &VersionInfo) -> Option<ConfirmSpec> {
        let launcher = scene.item.origin.as_deref()?;
        let title = before.title();
        let (name, now) = (&scene.item.name, scene.installed.map(VersionInfo::title));
        let copied = scene.installed.is_some_and(|version| keep::is_copied(&scene.data.copy, version.build));
        let stays = now.filter(|_| copied);
        let is = now.map(|now| format!("{name} is {now} now. ")).unwrap_or_default();
        let stays = stays.map(|now| format!("{now} stays on this PC, so you can return. ")).unwrap_or_default();
        Some(ConfirmSpec {
            title: format!("Go back to {title}?").into(),
            message: format!("{is}{stays}{launcher} may update it again the next time it runs.").into(),
            action: "Go back".into(),
            destructive: false,
        })
    }

    /// The launcher says it has updated the folder, and that is not recorded yet.
    pub(super) fn launcher_updated(&self, scene: &Scene, cx: &mut Context<Self>) -> Option<Folded> {
        let launcher = scene.data.changes.as_ref()?.updated_by.clone()?;
        let before = scene.installed?;
        let id = scene.item.id;
        let lines = Lines::new("Before", named(before, &scene.room, &scene.page, cx));
        let lines = if keep::can_go_back_to(scene.data, before.build) {
            let back = big(neutral_button("go-back", "Go back"))
                .accessibility_label(format!("Go back to {}", before.title()))
                .off(!words::is_idle(&scene.item.status), &tokens(cx))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.start(UpdateSource::Restore { item: id }, window, cx);
                }));
            lines.date(scene.date(before, cx)).action([back.into_any_element()])
        } else {
            lines.date(muted(gone_words(Some(&launcher)), cx))
        };

        let name = plain_name("Unknown version", &scene.room, cx, true);
        let keep = big(main_button("record", "Keep as a new version"))
            .main_off(!words::is_idle(&scene.item.status), &tokens(cx))
            .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.scan(id)));
        let size = beside_words(format!("{} on this PC", format::bytes(scene.item.size)), cx);
        let new = Lines::new(SharedString::from(format!("Installed by {launcher}")), name)
            .date(muted("Not kept as a version yet", cx))
            .action([keep.into_any_element(), size]);
        Some(Folded {
            old: Piece::lines(lines),
            new: Some(Piece::lines(new)),
            seam: SeamState::Done,
            apart: false,
            shown: scene.shown(None),
            work: format!("{launcher} has updated it").into(),
        })
    }

    /// Says once that a launcher has updated the folder, and where there is no
    /// copy offers one for the next time.
    pub(in super::super) fn tell_of_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.told_update || !self.work.is_in_front() || self.tab != ItemTab::Versions {
            return;
        }
        let Some(data) = self.detail.read(cx).ready() else { return };
        let Some(launcher) = data.changes.as_ref().and_then(|changes| changes.updated_by.as_deref()) else { return };
        let told: SharedString = format!("{launcher} has updated {}", data.item.name).into();
        let installed = data.versions.iter().find(|version| version.is_current);
        let kept = installed.filter(|version| keep::can_go_back_to(data, version.build));
        let still = kept.map(|version| SharedString::from(format!("{} is still on this PC", version.title())));
        let without = data.copy == udm_api::CopyState::Off;
        let id = self.id;
        self.told_update = true;
        match still {
            Some(still) => toast_told(window, cx, told, still),
            None if without => toast_offer(window, cx, told, "Keep a copy next time…", move |window, cx| {
                keep::ask_to_keep(id, window, cx);
            }),
            None => toast_info(window, cx, told),
        }
    }

    /// A copy that was made while one looked on.
    pub(super) fn tell_of_copy(&mut self, job: &JobInfo, window: &mut Window, cx: &mut Context<Self>) {
        let done = job.kind == JobKind::KeepCopy && matches!(job.state, JobState::Completed(_));
        if !done || job.collection != Some(self.id) || !self.work.is_in_front() || self.tab != ItemTab::Versions {
            return;
        }
        let store = crate::app::store(cx);
        let Some(item) = store.read(cx).item(self.id) else { return };
        let version = item.version.as_ref().and_then(|version| version.title.as_deref()).unwrap_or("this version");
        let program = item.origin.as_deref().unwrap_or("another program");
        let after = format!("You can go back to {version} after {program} updates {}", item.name);
        nav::report_with("The copy is complete".into(), after, window, cx);
    }
}
