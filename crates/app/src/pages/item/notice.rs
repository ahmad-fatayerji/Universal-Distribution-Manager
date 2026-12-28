//! The one notice of a folder's tab: whatever is most urgent, and nothing else.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use udm_api::{
    BuildId, ItemDetail, ItemStatus, JobInfo, PackageInfo, PeerRef, Relationship, UpdateSource, VersionLabel, format,
    peer_names,
};

use super::words::{self, Damage};
use crate::flows::recovery::way_in;
use crate::nav::{self, Dialog, ItemTab, Place};
use crate::pages::actions::{locate, record_changes};
use crate::ui::{ButtonExt as _, Notice};

/// What the folder needs, most urgent first. What can wait is said beside the
/// versions only: the add-ons say themselves which of them are off.
pub(super) fn notice(data: &ItemDetail, packages: &[PackageInfo], tab: ItemTab, cx: &App) -> Option<Notice> {
    let item = &data.item;
    let id = item.id;
    let step = |label: &'static str| Button::new("next-step").label(label).slim();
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
        Button::new("restore").label("Restore").accessibility_label("Restore files").slim().on_click(
            move |_, window, cx| nav::open_dialog(Dialog::Preview(UpdateSource::Restore { item: id }), window, cx),
        )
    };
    if item.status == ItemStatus::ChangedLocally {
        let item = item.clone();
        let notice = Notice::warning("changed", "Files in this folder have changed");
        let notice = match &damage {
            Some(damage) => notice.text(damage.sentence()),
            None => notice,
        };
        return Some(
            notice
                .action(
                    Button::new("record")
                        .label("Keep as a new version")
                        .slim()
                        .primary()
                        .on_click(move |_, window, cx| record_changes(&item, window, cx)),
                )
                .action(restore()),
        );
    }
    if let Some(damage) = damage {
        return Some(Notice::warning("damaged", "Some files are different").text(damage.sentence()).action(restore()));
    }
    if tab != ItemTab::Versions {
        return None;
    }
    offered(data).or_else(|| switched_off(data, packages))
}

fn jobs_of<'a>(data: &ItemDetail, cx: &'a App) -> impl Iterator<Item = &'a JobInfo> {
    let id = data.item.id;
    let jobs = crate::app::store(cx).read(cx).jobs().ready().map_or(&[][..], Vec::as_slice);
    jobs.iter().filter(move |job| job.collection == Some(id))
}

fn switched_off(data: &ItemDetail, packages: &[PackageInfo]) -> Option<Notice> {
    let id = data.item.id;
    let off: Vec<&str> = data
        .profiles
        .iter()
        .filter(|profile| profile.is_active)
        .flat_map(|profile| &profile.packages)
        .filter(|entry| entry.switched_off_by_update)
        .filter_map(|entry| packages.iter().find(|p| p.id == entry.package))
        .map(|package| package.name.as_str())
        .collect();
    let title = match off.as_slice() {
        [] => return None,
        [one] => format!("{one} was switched off by an update"),
        all => format!("{} add-ons were switched off by an update", all.len()),
    };
    Some(
        Notice::info("switched-off", title).action(
            Button::new("review-addons")
                .label("Review")
                .accessibility_label("Review add-ons")
                .slim()
                .on_click(move |_, window, cx| nav::go(Place::Folder { id, tab: ItemTab::Profiles }, window, cx)),
        ),
    )
}

/// Somebody has a different version. Nobody's is called newer without evidence.
fn offered(data: &ItemDetail) -> Option<Notice> {
    let ItemStatus::OtherVersionAvailable { version, relationship, download_bytes } = &data.item.status else {
        return None;
    };
    let id = data.item.id;
    let build: BuildId = version.build;
    let get = match relationship {
        Relationship::Older(_) => "Go back",
        _ => "Get it",
    };
    let label = format!("{get}: {}", name(version));
    let peers = data.versions.iter().find(|v| v.build == version.build).map_or(&[][..], |v| v.peers.as_slice());
    let text = offer_text(relationship, *download_bytes, peers);
    Some(Notice::info("offered", format!("{} is available", name(version))).text(text).action(
        Button::new("receive").label(get).accessibility_label(label).slim().on_click(move |_, window, cx| {
            nav::open_dialog(Dialog::Preview(UpdateSource::Version { item: id, build }), window, cx)
        }),
    ))
}

fn name(version: &VersionLabel) -> &str {
    version.title.as_deref().unwrap_or("Another version")
}

/// The price, who has it, and what is not known about the order.
fn offer_text(relationship: &Relationship, download_bytes: Option<u64>, peers: &[PeerRef]) -> String {
    let from = match peers {
        [] => String::new(),
        peers => format!(" from {}", peer_names(peers)),
    };
    let cost = match download_bytes {
        Some(0) => "Nothing to download".to_string(),
        Some(bytes) => format!("{} to download{from}", format::bytes(bytes)),
        None => format!("Download size unknown{from}"),
    };
    let order = words::order_words(relationship);
    match order {
        Some(order) => format!("{cost} · {order}"),
        None => cost,
    }
}

#[cfg(test)]
mod tests {
    use udm_api::Relationship;
    use udm_core::version::RelationBasis;

    use super::offer_text;

    #[test]
    fn an_order_that_is_not_known_is_never_implied() {
        assert_eq!(
            offer_text(&Relationship::Unknown, Some(0), &[]),
            "Nothing to download · Which one is newer is not known"
        );
        for neither in [Relationship::Divergent, Relationship::Alternative] {
            assert_eq!(offer_text(&neither, Some(0), &[]), "Nothing to download · Neither one is newer");
        }
        let newer = Relationship::Newer(RelationBasis::Person);
        assert_eq!(offer_text(&newer, Some(0), &[]), "Nothing to download");
    }
}
