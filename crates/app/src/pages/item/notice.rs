//! The one notice above *Add-ons* and *Files*: whatever is most urgent, and nothing
//! else. On *Versions* the pieces of the folder say it.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{ItemDetail, ItemStatus, JobInfo, UpdateSource};

use super::words::Damage;
use crate::flows::recovery::way_in;
use crate::nav::{self, Dialog};
use crate::pages::actions::{locate, record_changes};
use crate::ui::{ButtonExt as _, Notice};

/// What the folder needs, most urgent first.
pub(super) fn notice(data: &ItemDetail, cx: &App) -> Option<Notice> {
    let item = &data.item;
    let id = item.id;
    let step = |label: &'static str| Button::new("next-step").caption(label);
    match &item.status {
        ItemStatus::NeedsRecovery => {
            let notice = Notice::warning("recover", "Updating was interrupted").text("Nothing is lost.");
            let interrupted = crate::app::store(cx).read(cx).interrupted();
            return Some(match interrupted.iter().find(|update| update.item == Some(id)) {
                Some(update) => {
                    let (transaction, label) = (update.id, way_in(update));
                    notice.action(
                        step(label)
                            .on_click(move |_, window, cx| nav::open_dialog(Dialog::Recovery(transaction), window, cx)),
                    )
                }
                None => notice,
            });
        }
        ItemStatus::Missing => {
            let item = item.clone();
            return Some(
                Notice::warning("missing", "Folder not found")
                    .text("Was it moved, or is its drive disconnected?")
                    .action(step("Find folder…").on_click(move |_, window, cx| locate(&item, window, cx))),
            );
        }
        ItemStatus::Preparing => {
            let preparing = Notice::info("preparing", "Reading the files for the first time");
            return Some(match item.active_job {
                Some(job) => preparing.action(
                    step("Show progress")
                        .on_click(move |_, window, cx| nav::open_dialog(Dialog::Progress(job), window, cx)),
                ),
                None => preparing,
            });
        }
        ItemStatus::Busy => return None,
        _ => {}
    }

    let damage = Damage::of(jobs_of(data, cx));
    let restore = || {
        Button::new("restore").caption("Restore").accessibility_label("Restore files").on_click(move |_, window, cx| {
            nav::open_dialog(Dialog::Preview(UpdateSource::Restore { item: id }), window, cx)
        })
    };
    if item.status == ItemStatus::ChangedLocally {
        let item = item.clone();
        let notice = Notice::warning("changed", "Files in this folder have changed");
        let notice = match &damage {
            Some(damage) => notice.text(damage.sentence()),
            None => notice,
        };
        // What a launcher has replaced can only come back from what is kept here.
        let can_restore = item.origin.is_none() || data.versions.iter().any(|v| v.is_current && v.kept_bytes > 0);
        let notice = notice.action(
            Button::new("record")
                .caption("Keep as a new version")
                .primary()
                .on_click(move |_, window, cx| record_changes(&item, window, cx)),
        );
        return Some(if can_restore { notice.action(restore()) } else { notice });
    }
    if let Some(damage) = damage {
        return Some(Notice::warning("damaged", "Some files are different").text(damage.sentence()).action(restore()));
    }
    None
}

fn jobs_of<'a>(data: &ItemDetail, cx: &'a App) -> impl Iterator<Item = &'a JobInfo> {
    let id = data.item.id;
    let jobs = crate::app::store(cx).read(cx).jobs().ready().map_or(&[][..], Vec::as_slice);
    jobs.iter().filter(move |job| job.collection == Some(id))
}
