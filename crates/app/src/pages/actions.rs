//! What can be done with a folder of the library, the same from its row and from
//! its own page.

use gpui_kit::{App, Window};
use udm_api::{CollectionId, ItemStatus, LibraryItem};

use crate::nav::{self, Dialog, ItemTab, Page};
use crate::store::perform;
use crate::ui::{ConfirmSpec, confirm};

/// The one thing that a folder most likely needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextStep {
    Recover,
    Locate,
    SeeVersions,
    Record,
    Share,
    ViewProgress,
}

impl NextStep {
    pub fn of(status: &ItemStatus) -> Self {
        match status {
            ItemStatus::NeedsRecovery => Self::Recover,
            ItemStatus::Missing => Self::Locate,
            ItemStatus::OtherVersionAvailable { .. } => Self::SeeVersions,
            ItemStatus::ChangedLocally => Self::Record,
            ItemStatus::Ready => Self::Share,
            ItemStatus::Preparing | ItemStatus::Busy => Self::ViewProgress,
        }
    }

    /// Whether something waits for the user, rather than merely being possible.
    pub fn is_pressing(self) -> bool {
        !matches!(self, Self::Share | Self::ViewProgress)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Recover => "Resume or restore…",
            Self::Locate => "Locate…",
            Self::SeeVersions => "See versions",
            Self::Record => "Record changes…",
            Self::Share => "Share…",
            Self::ViewProgress => "View progress",
        }
    }

    /// Where the step cannot be taken any more, the folder's page says why.
    pub fn take(self, item: &LibraryItem, window: &mut Window, cx: &mut App) {
        let id = item.id;
        let page = |tab| Page::Item { id, tab };
        match self {
            Self::Recover => {
                let interrupted = crate::app::store(cx).read(cx).interrupted();
                match interrupted.iter().find(|update| update.item == Some(id)) {
                    Some(update) => nav::open_dialog(Dialog::Recovery(update.id), window, cx),
                    None => nav::go(page(ItemTab::Overview), window, cx),
                }
            }
            Self::Locate => locate(item, window, cx),
            Self::SeeVersions => nav::go(page(ItemTab::Versions), window, cx),
            Self::Record => record_changes(item, window, cx),
            Self::Share => nav::open_dialog(Dialog::Share { item: id }, window, cx),
            Self::ViewProgress => match item.active_job {
                Some(job) => nav::open_dialog(Dialog::Progress(job), window, cx),
                None => nav::go(page(ItemTab::Overview), window, cx),
            },
        }
    }
}

/// A file that was added by itself, rather than a folder.
pub fn is_single_file(item: &LibraryItem) -> bool {
    item.file_count == 1 && item.path.extension().is_some()
}

/// Reads the folder as it is now and remembers that as a version.
pub fn record_changes(item: &LibraryItem, window: &mut Window, cx: &mut App) {
    let id: CollectionId = item.id;
    let spec = ConfirmSpec {
        title: "Record the changes as a version?".into(),
        message: format!(
            "Something changed the files of {} since its version was recorded, for example a launcher or an editor. \
             Your files stay as they are. They are read once and remembered as a version of their own.",
            item.name
        )
        .into(),
        action: "Record changes".into(),
        destructive: false,
    };
    confirm(spec, window, cx, move |window, cx| perform(window, cx, None, move |b| b.scan(id)));
}

/// Asks where a folder went that is not where it was.
pub fn locate(item: &LibraryItem, window: &mut Window, cx: &mut App) {
    let (id, is_file) = (item.id, is_single_file(item));
    let title = if is_file { "Where is this file now?" } else { "Where is this folder now?" };
    let dialog = rfd::AsyncFileDialog::new().set_parent(window).set_title(title);
    window
        .spawn(cx, async move |cx| {
            let picked = if is_file { dialog.pick_file().await } else { dialog.pick_folder().await };
            if let Some(picked) = picked {
                let path = picked.path().to_path_buf();
                let _ = cx.update(|window, cx| {
                    perform(window, cx, Some("Checking the new location"), move |b| b.relocate_item(id, &path));
                });
            }
        })
        .detach();
}
