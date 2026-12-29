//! What can be done with a folder of the library, the same from its row and from
//! its own page.

use gpui_kit::{App, Window};
use udm_api::{Backend, CollectionId, CopyState, JobId, JobKind, LibraryItem};

use crate::nav;
use crate::store::{perform, perform_then};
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

/// Forgets a folder. Its files stay, which is said before.
pub fn remove_from_library(item: &LibraryItem, window: &mut Window, cx: &mut App) {
    let id = item.id;
    let path = item.path.display();
    let spec = ConfirmSpec {
        title: format!("Remove {} from your library?", item.name).into(),
        message: format!(
            "The files in {path} stay exactly as they are. UDM only forgets this folder, its kept versions and its \
             version information."
        )
        .into(),
        action: "Remove from library".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        perform_then(
            window,
            cx,
            move |b| b.remove_item(id),
            |(), window, cx| {
                nav::report("Removed from your library. Your files were not touched.", window, cx);
                nav::back(window, cx);
            },
        );
    });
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

/// Cancels a task. A safety copy that was never complete is switched off with it:
/// it would otherwise stay on with nothing behind it.
pub fn cancel_job(backend: &dyn Backend, job: JobId) -> udm_core::Result<()> {
    let info = backend.jobs()?.into_iter().find(|info| info.id == job);
    backend.cancel_job(job)?;
    let Some(folder) = info.filter(|info| info.kind == JobKind::KeepCopy).and_then(|info| info.collection) else {
        return Ok(());
    };
    // Looked at afterwards: it may have been finished at that very moment.
    match backend.item(folder)?.copy {
        CopyState::Making { complete: None, .. } | CopyState::Behind { complete: None, .. } => {
            backend.set_keep_copy(folder, false)
        }
        _ => Ok(()),
    }
}
