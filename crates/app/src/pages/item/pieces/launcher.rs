//! A folder that a launcher has updated: the version from before in the old
//! piece, what the launcher brought in the new one, and what can still be done.
//! Nothing is recorded by itself.

use gpui_kit::{AnyElement, App, Context, IntoElement, SharedString, Window};
use udm_api::{CopyState, ItemStatus, JobInfo, JobKind, JobState, PatchBase, PatchTarget, UpdateSource, VersionInfo};

use super::super::keep::{self, WayBack};
use super::super::{ItemPage, words};
use super::{Folded, Scene, muted, named, plain_name};
use crate::nav::{self, ItemTab, PatchSides};
use crate::store::perform;
use crate::theme::tokens;
use crate::ui::folder::{Lines, Piece};
use crate::ui::seam::SeamState;
use crate::ui::{ButtonExt as _, big, main_button, neutral_button, toast_info, toast_offer, toast_told};

/// Why a version cannot be gone back to whose files were changed from outside.
pub(super) fn gone_words(by: Option<&str>) -> String {
    match by {
        Some(launcher) => format!("{launcher} replaced its files. You can\u{2019}t go back to it."),
        None => "Its files were changed. You can\u{2019}t go back to it.".into(),
    }
}

/// *Create patch* in the piece of a version that is only described here, which is
/// enough for a patch from it.
pub(super) fn patch_from(scene: &Scene, before: &VersionInfo, to: PatchTarget, cx: &App) -> AnyElement {
    let from = PatchBase::KnownVersion { item: scene.item.id, build: before.build };
    let sides = PatchSides { from: Some(from), to: Some(to) };
    big(neutral_button("patch-from-before", "Create patch"))
        .accessibility_label(format!("Create patch from {}", before.title()))
        .off(!words::is_idle(&scene.item.status), &tokens(cx))
        .on_click(move |_, window, cx| nav::new_patch(sides.clone(), window, cx))
        .into_any_element()
}

impl ItemPage {
    /// The launcher says it has updated the folder, and that is not recorded yet.
    pub(super) fn launcher_updated(&self, scene: &Scene, cx: &mut Context<Self>) -> Option<Folded> {
        let launcher = scene.data.changes.as_ref()?.updated_by.clone()?;
        let before = scene.installed?;
        let id = scene.item.id;
        let lines = Lines::new("Before", named(before, &scene.room, &scene.page, cx));
        let lines = match WayBack::of(scene.data).is_open() {
            Some(true) => {
                let back = big(neutral_button("go-back", "Go back"))
                    .accessibility_label(format!("Go back to {}", before.title()))
                    .off(!words::is_idle(&scene.item.status), &tokens(cx))
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.go_back(UpdateSource::Restore { item: id }, window, cx);
                    }));
                lines.date(scene.date(before, cx)).action([back.into_any_element()])
            }
            Some(false) => {
                let to = PatchTarget::Folder(scene.item.path.clone());
                lines.date(muted(gone_words(Some(&launcher)), cx)).action([patch_from(scene, before, to, cx)])
            }
            None => lines.date(scene.date(before, cx)),
        };

        let name = plain_name("Unknown version", &scene.room, cx, true);
        let keep = big(main_button("record", "Keep as a new version"))
            .main_off(!words::is_idle(&scene.item.status), &tokens(cx))
            .on_click(move |_, window, cx| perform(window, cx, None, move |b| b.scan(id)));
        // How large it is by now is not known: the library knows the version before.
        let state = match scene.data.copy {
            CopyState::Off => "Not kept as a version yet",
            _ => "Not kept as a version or copied yet",
        };
        let new = Lines::new(SharedString::from(format!("Installed by {launcher}")), name)
            .date(muted(state, cx))
            .action([keep.into_any_element()]);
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
        let Some(data) = self.detail.read(cx).ready().cloned() else { return };
        let Some(launcher) = data.changes.as_ref().and_then(|changes| changes.updated_by.as_deref()) else {
            // It is over, so that the next update is told again.
            self.told_update &= data.item.status == ItemStatus::Busy;
            return;
        };
        let way_back = WayBack::of(&data);
        if self.told_update
            || way_back == WayBack::NotKnown
            || !self.work.is_in_front()
            || self.tab != ItemTab::Versions
        {
            return;
        }
        self.told_update = true;
        let told: SharedString = format!("{launcher} has updated {}", data.item.name).into();
        let installed = data.versions.iter().find(|version| version.is_current);
        let id = self.id;
        match installed.filter(|_| way_back == WayBack::Here) {
            Some(before) => toast_told(window, cx, told, format!("{} is still on this PC", before.title()).into()),
            None if data.copy == CopyState::Off => {
                toast_offer(window, cx, told, "Keep a copy next time…", move |window, cx| {
                    keep::ask_to_keep(id, window, cx);
                })
            }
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
