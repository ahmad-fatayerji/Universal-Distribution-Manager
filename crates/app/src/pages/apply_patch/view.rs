//! The *Apply a patch* page as it looks.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::*;
use udm_api::{UNKNOWN_VERSION, format};

use super::{ApplyPatchPage, Patch, Signer};
use crate::flows::parts::say;
use crate::pages::sides::{Layout, SideCard, file_title, page_title, sides};
use crate::theme::{dp, tokens};
use crate::ui::{ButtonExt as _, DropZone, ErrorNotice, SkeletonRows, icon, menu_item};

impl ApplyPatchPage {
    fn patch_side(&self, layout: Layout, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.entity();
        if let Some(file) = &self.file {
            let (name, line) = match &self.patch {
                Patch::Opened(opened) => {
                    let title = opened.info.label.clone().unwrap_or_else(|| UNKNOWN_VERSION.into());
                    // The notice below says who is not known, unless there is
                    // none, or something more urgent in it.
                    let said = self.change.as_ref().is_some_and(|change| !change.read(cx).hides_caution());
                    let signed = match &opened.signer {
                        Signer::Known(name) => format!(" · signed by {name}"),
                        _ if said => String::new(),
                        Signer::Stranger => " · signed by someone you don't know".into(),
                        Signer::Nobody => " · not signed".into(),
                    };
                    (title, format!("{}{signed}", format::bytes(opened.info.patch_bytes)))
                }
                _ => (file_title(file), "Reading…".into()),
            };
            let card = SideCard::new("apply-file", IconName::Package, name, line, layout);
            return match self.busy(cx) {
                false => card
                    .on_remove(move |window, cx| page.update(cx, |page, cx| page.remove_patch(window, cx)))
                    .into_any_element(),
                true => card.into_any_element(),
            };
        }
        DropZone::new("apply-file", "Drop a patch here", move |paths, window, cx| {
            page.update(cx, |page, cx| {
                page.take(true, &paths, window, cx);
            });
        })
        .height(layout.height())
        .action(
            Button::new("apply-choose-patch")
                .label("Choose patch")
                .sized()
                .track_focus(&self.choose_patch)
                .on_click(cx.listener(|page, _, window, cx| page.browse_patch(window, cx))),
        )
        .into_any_element()
    }

    fn folder_side(&self, layout: Layout, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.entity();
        let library = match &self.patch {
            Patch::Opened(opened) => opened.library.clone(),
            _ => Vec::new(),
        };
        if let Some(path) = &self.folder {
            let known = library.iter().find(|folder| folder.path == *path);
            let name = known.map_or_else(|| file_title(path).into(), |folder| folder.name.clone());
            let card = SideCard::new("apply-folder", IconName::Folder, name, path.display().to_string(), layout);
            return match self.busy(cx) {
                false => card
                    .on_remove(move |window, cx| {
                        page.update(cx, |page, cx| {
                            page.choose_folder_path(None, window, cx);
                            page.focus(window, cx);
                        })
                    })
                    .into_any_element(),
                true => card.into_any_element(),
            };
        }
        let dropped = page.clone();
        let zone = DropZone::new("apply-folder", "Drop a folder here", move |paths, window, cx| {
            dropped.update(cx, |page, cx| {
                page.take(true, &paths, window, cx);
            });
        })
        .height(layout.height())
        .action(
            Button::new("apply-choose-folder")
                .label("Choose folder")
                .sized()
                .track_focus(&self.choose_folder)
                .on_click(cx.listener(|page, _, window, cx| page.browse_folder(window, cx))),
        );
        if library.is_empty() {
            return zone.into_any_element();
        }
        // The folders that fit come first.
        let mut choices = library;
        choices.sort_by_key(|folder| !folder.fits);
        zone.action(Button::new("apply-library").label("Your folders").dropdown_caret(true).sized().dropdown_menu(
            move |menu, _, _| {
                let mut menu = menu.scrollable(true);
                for folder in &choices {
                    let (page, path) = (page.clone(), folder.path.clone());
                    let fits = if folder.fits { " (fits)" } else { "" };
                    let entry = menu_item(format!("{}{fits}", folder.name));
                    menu = menu.item(entry.on_click(move |_, window, cx| {
                        page.update(cx, |page, cx| {
                            page.choose_folder_path(Some(path.clone()), window, cx);
                            page.focus(window, cx);
                        })
                    }));
                }
                menu
            },
        ))
        .into_any_element()
    }

    /// Below the two sides: what would happen, or why nothing can.
    fn lower(&self) -> Option<AnyElement> {
        match &self.patch {
            Patch::Reading => return Some(SkeletonRows::new(2).into_any_element()),
            Patch::Failed(failure) => {
                return Some(ErrorNotice::new("apply-error", failure.clone()).into_any_element());
            }
            Patch::Opened(opened) if self.folder.is_none() => {
                let text = match opened.fitting().count() {
                    0 => "It fits none of your folders. Choose the folder it was made for.",
                    1 => return None,
                    _ => "It fits more than one folder. Choose one.",
                };
                return Some(say("apply-which", text).into_any_element());
            }
            _ => {}
        }
        Some(self.change.clone()?.into_any_element())
    }
}

impl Render for ApplyPatchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = Layout::of(self.width, self.file.is_some() && self.folder.is_some(), window);
        let help = self.file.is_none().then_some("A patch turns a folder into another version.");
        let patch = self.patch_side(layout, cx);
        let folder = self.folder_side(layout, cx);
        let arrow = icon(IconName::ArrowRight, 16.0, tokens(cx).fg_muted).into_any_element();
        let lower = self.lower();
        let page = cx.entity();
        let content = div()
            .flex()
            .flex_col()
            .gap(dp(layout.gap()))
            .child(page_title("Apply a patch", help, self.began_empty, cx))
            .child(
                div()
                    // Measured, as the side panel takes from the window.
                    .on_children_prepainted(move |bounds, _, cx| {
                        let Some(width) = bounds.first().map(|bounds| bounds.size.width) else { return };
                        let page = page.clone();
                        if page.read(cx).width != Some(width) {
                            cx.defer(move |cx| {
                                page.update(cx, |page, cx| {
                                    page.width = Some(width);
                                    cx.notify();
                                })
                            });
                        }
                    })
                    .child(sides(("Patch", patch), arrow, ("Folder", folder), layout, cx)),
            )
            .children(lower);
        div()
            .id("apply-patch-page")
            .size_full()
            .track_focus(&self.resting)
            .on_drop(cx.listener(|page, paths: &ExternalPaths, window, cx| {
                if page.take(false, paths.paths(), window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(crate::ui::page_body("apply-patch", &self.scroll, content))
    }
}
