//! Opening a patch file: what is in it and who made it, then which folder to
//! change. The preview follows; nothing is changed here.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{Disableable as _, Icon, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Backend, Failure, PatchInfo, UpdateSource, format};

use super::parts::{Typing, nothing_there, say};
use crate::dialogs::{DialogView, close_button};
use crate::nav::{self, Dialog};
use crate::store::run_in;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ErrorNotice, FormField, KeyValueList, Notice, PathChanged, PathField, PathKind, SkeletonRows, card, dialog_body,
    dialog_part, explained_footer, hint,
};

/// A folder of the library that the patch fits.
struct Target {
    name: SharedString,
    path: PathBuf,
}

/// A patch, who signed it in the words of this PC, and the folders it fits.
struct Signer {
    words: SharedString,
    /// A friend or a member of a group, not just any device.
    known: bool,
}

struct Opened {
    info: PatchInfo,
    signer: Option<Signer>,
    targets: Vec<Target>,
}

impl Opened {
    /// Reads everything in one go, so that it does not depend on what the rest
    /// of the app has loaded: a patch can be the first thing that is opened.
    fn read(backend: &dyn Backend, file: &Path) -> udm_api::Result<Self> {
        let info = backend.inspect_patch(file)?;
        let signer = info.publisher.as_ref().map(|publisher| {
            let known = !publisher.name.is_empty();
            let words = match known {
                true => format!("Signed by {}", publisher.name),
                false => "Signed by a device that is not one of your friends".to_string(),
            };
            Signer { words: words.into(), known }
        });
        let library = if info.matches.is_empty() { Vec::new() } else { backend.library()? };
        let targets = info
            .matches
            .iter()
            .filter_map(|id| library.iter().find(|item| item.id == *id))
            .map(|item| Target { name: item.name.clone().into(), path: item.path.clone() })
            .collect();
        Ok(Self { info, signer, targets })
    }
}

enum Loaded {
    Nothing,
    Reading,
    Opened(Box<Opened>),
    Failed(Failure),
}

pub struct PatchOpenDialog {
    file: Entity<PathField>,
    folder: Entity<PathField>,
    patch: Loaded,
    typing: Typing,
    /// An index into the folders that fit, or one past them for another folder.
    chosen: usize,
    _reading: Option<Task<()>>,
    review: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl PatchOpenDialog {
    pub fn new(file: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| PathField::new(PathKind::OpenFile("Patch", &["udmpatch"]), "Patch file", window, cx));
        let folder = cx.new(|cx| PathField::new(PathKind::Folder, "Folder to change", window, cx));
        let _subscriptions = [
            cx.subscribe_in(&field, window, |dialog, _, _: &PathChanged, window, cx| dialog.file_changed(window, cx)),
            cx.subscribe(&folder, |_, _, _: &PathChanged, cx| cx.notify()),
        ];
        if let Some(file) = file {
            field.update(cx, |field, cx| field.set_path(&file, window, cx));
        }
        Self {
            file: field,
            folder,
            patch: Loaded::Nothing,
            typing: Typing::default(),
            chosen: 0,
            _reading: None,
            review: cx.focus_handle(),
            _subscriptions,
        }
    }

    fn file_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.file.read(cx).path(cx);
        let Some(pause) = self.typing.pause(path.as_deref()) else { return };
        self.chosen = 0;
        self.patch = Loaded::Nothing;
        self._reading = None;
        match path {
            Some(path) if pause.is_zero() => self.read_patch(path, false, window, cx),
            Some(path) => {
                self._reading = Some(cx.spawn_in(window, async move |dialog, cx| {
                    cx.background_executor().timer(pause).await;
                    let _ = dialog.update_in(cx, |dialog, window, cx| dialog.read_patch(path, true, window, cx));
                }));
            }
            None => {}
        }
        cx.notify();
    }

    fn read_patch(&mut self, path: PathBuf, typed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.patch = Loaded::Reading;
        self._reading = Some(run_in(
            window,
            cx,
            move |backend| Opened::read(backend, &path),
            move |dialog, opened, window, cx| {
                dialog.patch = match opened {
                    Ok(opened) => Loaded::Opened(Box::new(opened)),
                    Err(failure) => Loaded::Failed(failure),
                };
                // Somebody who types may not be finished: the field keeps the focus.
                if dialog.source(cx).is_some() && !typed {
                    dialog.review.focus(window, cx);
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn opened(&self) -> Option<&Opened> {
        match &self.patch {
            Loaded::Opened(opened) => Some(opened),
            _ => None,
        }
    }

    /// The folder chosen: one that the patch fits, or the one typed.
    fn chosen_folder(&self, cx: &App) -> Option<PathBuf> {
        match self.opened()?.targets.get(self.chosen) {
            Some(target) => Some(target.path.clone()),
            None => self.folder.read(cx).path(cx),
        }
    }

    fn source(&self, cx: &App) -> Option<UpdateSource> {
        let file = self.opened()?.info.path.clone();
        Some(UpdateSource::Patch { file, folder: self.chosen_folder(cx)? })
    }

    fn review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(source) = self.source(cx) {
            window.close_dialog(cx);
            nav::open_dialog(Dialog::Preview(source), window, cx);
        }
    }

    fn details(&self, opened: &Opened, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let info = &opened.info;
        let changes =
            [(info.added, "added"), (info.modified, "changed"), (info.removed, "removed"), (info.moved, "moved")]
                .into_iter()
                .filter(|(count, _)| *count > 0)
                .map(|(count, verb)| format!("{} {verb}", format::count(count)))
                .collect::<Vec<_>>()
                .join(", ");
        let title = info.label.clone().unwrap_or_else(|| udm_api::UNKNOWN_VERSION.into());
        let facts = KeyValueList::new()
            .row("Patch file size", format::bytes(info.patch_bytes))
            .row("Folder afterwards", format::bytes(info.full_size))
            .row("Files", if changes.is_empty() { "No changes".into() } else { changes });
        let mut column = div().flex().flex_col().gap(dp(12.0)).child(
            card(cx)
                .p(dp(16.0))
                .gap(dp(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(12.0))
                        .child(Icon::new(Icons::PackageOpen).flex_none().size(dp(24.0)).text_color(t.link))
                        .child(div().min_w_0().text_item_name().child(title)),
                )
                .when(!info.notes.is_empty(), |card| card.child(say("patch-notes", info.notes.clone())))
                .child(facts),
        );
        column = match &opened.signer {
            // A signature of a stranger is no reason to feel safe.
            Some(signer) if !signer.known => column.child(
                Notice::info("patch-stranger", signer.words.clone())
                    .text("Open patches only from people you trust. Nothing in it is ever run."),
            ),
            Some(signer) => column.child(
                div()
                    .id("patch-signer")
                    .role(Role::Label)
                    .aria_label(signer.words.clone())
                    .flex()
                    .items_center()
                    .gap(dp(8.0))
                    .text_body()
                    .child(Icon::new(Icons::ShieldCheck).flex_none().size(dp(16.0)).text_color(t.success))
                    .child(signer.words.clone()),
            ),
            None => column.child(
                Notice::info("patch-unsigned", "Nobody has signed this patch")
                    .text("Open patches only from people you trust. Nothing in it is ever run."),
            ),
        };
        column
    }

    fn folders(&self, opened: &Opened, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = tokens(cx);
        let other = opened.targets.len();
        let block = dialog_part("patch-folder", "Which folder should it change?");
        let block = match other {
            0 => block.child(hint("No folder in your library matches. Choose the folder to change.", cx)),
            _ => {
                let mut group =
                    RadioGroup::vertical("patch-folders").gap(dp(4.0)).selected_index(Some(self.chosen.min(other)));
                for (at, target) in opened.targets.iter().enumerate() {
                    let path = target.path.display().to_string();
                    let path =
                        div().text_support().text_color(t.secondary).truncate().text_ellipsis_middle().child(path);
                    group =
                        group.child(Radio::new(("patch-match", at)).label(target.name.clone()).child(path).py(dp(6.0)));
                }
                group = group.child(Radio::new("patch-other").label("Another folder").py(dp(6.0)));
                block.child(group.on_click(cx.listener(|dialog, at: &usize, _, cx| {
                    dialog.chosen = *at;
                    cx.notify();
                })))
            }
        };
        block.when(self.chosen >= other, |block| {
            block.child(FormField::new("Folder to change").child(self.folder.clone()))
        })
    }
}

impl DialogView for PatchOpenDialog {
    fn title(&self, _cx: &App) -> SharedString {
        "Open patch".into()
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let reason = match &self.patch {
            Loaded::Nothing => Some("Choose a patch file"),
            Loaded::Opened(_) if self.source(cx).is_none() => Some("Choose a folder"),
            _ => None,
        };
        let review = Button::new("patch-review")
            .primary()
            .label("Review changes")
            .track_focus(&self.review)
            .disabled(self.source(cx).is_none())
            .on_click(cx.listener(|dialog, _, window, cx| dialog.review(window, cx)));
        explained_footer(reason, [close_button("Cancel"), review], cx)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review(window, cx);
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.file.read(cx).focus_handle(cx))
    }

    fn width(&self) -> f32 {
        560.0
    }
}

impl Render for PatchOpenDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let failure = match &self.patch {
            Loaded::Failed(failure) => Some(failure),
            _ => None,
        };
        let not_there = failure.and_then(nothing_there);
        let error = failure.filter(|_| not_there.is_none()).cloned();
        let opened = match &self.patch {
            Loaded::Opened(opened) => Some((self.details(opened, cx), self.folders(opened, cx))),
            _ => None,
        };
        dialog_body()
            .child(
                FormField::new("Patch file")
                    .help("Drop the file here, type its location, or browse.")
                    .error(not_there)
                    .child(self.file.clone()),
            )
            .when(matches!(self.patch, Loaded::Reading), |body| body.child(SkeletonRows::new(2)))
            .children(error.map(|failure| ErrorNotice::new("patch-open-error", failure)))
            .map(|body| match opened {
                Some((details, folders)) => body.child(details).child(folders),
                None => body,
            })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use udm_api::Backend as _;

    use super::Opened;
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    #[test]
    fn a_patch_brings_the_folders_it_fits() {
        let backend = DemoBackend::manual(DemoState::Full);
        let opened = Opened::read(&backend, Path::new("D:/in/update.udmpatch")).expect("a sample patch");
        let first = &backend.library().expect("sample library")[0];
        assert_eq!(opened.targets.len(), 1);
        assert_eq!((opened.targets[0].name.as_ref(), &opened.targets[0].path), (first.name.as_str(), &first.path));
        assert!(opened.signer.is_some_and(|signer| signer.known && signer.words.starts_with("Signed by ")));
        let stranger = Opened::read(&backend, Path::new("D:/in/stranger.udmpatch")).expect("a sample patch");
        assert!(
            stranger.signer.is_some_and(|signer| !signer.known && signer.words.contains("not one of your friends"))
        );
        let unsigned = Opened::read(&backend, Path::new("D:/in/unsigned.udmpatch")).expect("a sample patch");
        assert!(unsigned.signer.is_none());
        assert!(Opened::read(&backend, Path::new("D:/in/notes.txt")).is_err());
    }
}
