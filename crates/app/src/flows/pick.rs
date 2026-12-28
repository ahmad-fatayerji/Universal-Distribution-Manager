//! The system's file dialogs, asked without blocking the window.

use std::path::{Path, PathBuf};

use gpui_kit::{Context, Task, Window};

pub enum Pick {
    Folder,
    /// Filter name and extensions, e.g. `("Patch", &["udmpatch"])`.
    File(&'static str, &'static [&'static str]),
    AnyFile,
    /// The same, to save to, with the name offered.
    Save(&'static str, &'static [&'static str], String),
}

/// Calls `then` with what was picked, unless the dialog was cancelled. Keep the
/// task in the view. `start` is where the dialog opens; the system ignores a
/// folder that is gone.
pub fn pick<V: 'static>(
    what: Pick,
    start: Option<&Path>,
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, PathBuf, &mut Window, &mut Context<V>) + 'static,
) -> Task<()> {
    let mut dialog = rfd::AsyncFileDialog::new().set_parent(window);
    if let Some(start) = start {
        dialog = dialog.set_directory(start);
    }
    cx.spawn_in(window, async move |view, cx| {
        let picked = match what {
            Pick::Folder => dialog.pick_folder().await,
            Pick::File(name, extensions) => dialog.add_filter(name, extensions).pick_file().await,
            Pick::AnyFile => dialog.pick_file().await,
            Pick::Save(name, extensions, suggested) => {
                dialog.add_filter(name, extensions).set_file_name(suggested).save_file().await
            }
        };
        if let Some(picked) = picked {
            let _ = view.update_in(cx, |view, window, cx| then(view, picked.path().to_path_buf(), window, cx));
        }
    })
}
