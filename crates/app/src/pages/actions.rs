//! What can be done with a folder of the library, the same from its row and from
//! its own page.

use gpui_kit::{App, Window};
use udm_api::{CollectionId, LibraryItem};

use crate::store::perform;
use crate::ui::{ConfirmSpec, confirm};

/// A file that was added by itself, rather than a folder.
pub fn is_single_file(item: &LibraryItem) -> bool {
    item.file_count == 1 && item.path.extension().is_some()
}

/// Reads the folder as it is now and remembers that as a version.
pub fn record_changes(item: &LibraryItem, window: &mut Window, cx: &mut App) {
    let id: CollectionId = item.id;
    let spec = ConfirmSpec {
        title: "Keep the changes as a version?".into(),
        message: format!(
            "The files of {} are read once and remembered as a version of their own. Nothing in the folder changes.",
            item.name
        )
        .into(),
        action: "Keep as a version".into(),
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
