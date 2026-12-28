//! The top of a folder's tab: its name, one muted line, *Create patch* and
//! everything else in a menu. *Share* is beside it for those who have turned
//! sharing on, and waits in the menu for everybody else.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ItemDetail, ItemStatus, JobState, LibraryItem, PatchBase, PatchTarget, format};

use super::{ItemPage, keep, version_before, words};
use crate::flows::pick::safe_name;
use crate::nav::{self, Dialog, ItemTab, PatchSides};
use crate::pages::actions::record_changes;
use crate::panels::people::sharing_is_on;
use crate::store::{perform, perform_then};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{self, ButtonExt as _, ConfirmSpec, confirm, menu_item, text_input};

impl ItemPage {
    /// The name, one muted line, the actions and the menu.
    pub(super) fn header(&mut self, item: &LibraryItem, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let renaming = self.rename.is_some();
        let name = match &self.rename {
            Some((input, _)) => self.rename_field(input, cx).into_any_element(),
            None => div()
                .id("page-title")
                .role(Role::Heading)
                .aria_level(1)
                .aria_label(item.name.clone())
                .line_clamp(2)
                .text_ellipsis()
                .text_page_title()
                .child(item.name.clone())
                .into_any_element(),
        };
        let line = self.summary(item, cx);
        let location = item.path.display().to_string();
        let summary = div()
            .id("summary")
            .role(Role::Status)
            .aria_label(format!("{line} · {location}"))
            .flex()
            .items_center()
            .gap(dp(6.0))
            .text_support()
            .text_color(t.fg_muted)
            .child(div().flex_none().child(format!("{line} ·")))
            // A long path keeps both of its ends.
            .child(div().min_w_0().truncate().text_ellipsis_middle().child(location));
        let title = div().flex_1().min_w(dp(240.0)).child(name).child(summary);
        let header = div().flex().flex_wrap().items_start().gap(dp(12.0)).child(title);
        if renaming {
            return header;
        }
        header.child(self.actions(item, cx))
    }

    /// "V1.4.1 · 48 GB", and what is being done to the folder right now.
    fn summary(&self, item: &LibraryItem, cx: &App) -> String {
        let empty = self.detail.read(cx).ready().is_some_and(|data| words::is_still_empty(data));
        if empty {
            return "Nothing downloaded yet".into();
        }
        let version = item.version.as_ref().and_then(|v| v.title.clone()).unwrap_or_else(|| "Unknown version".into());
        let mut line = format!("{version} · {}", format::bytes(item.size));
        let store = crate::app::store(cx);
        let store = store.read(cx);
        // The first reading has its own notice.
        let job = item.active_job.filter(|_| item.status != ItemStatus::Preparing).and_then(|job| store.job(job));
        if let Some(job) = job
            && let JobState::Running(live) | JobState::Paused(live) = &job.state
        {
            let done = live.overall.map(|done| format!(" {}", ui::percent(done))).unwrap_or_default();
            line.push_str(&format!(" · {}{done}", ui::step_label(job.kind, live.progress.phase)));
        }
        line
    }

    fn actions(&self, item: &LibraryItem, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let id = item.id;
        let data = self.detail.read(cx).ready();
        let empty = data.is_some_and(|data| words::is_still_empty(data));
        let idle = words::is_idle(&item.status) && !empty;
        let sides = data.map(|data| patch_sides(data)).unwrap_or_default();
        // The bar below has the main button while two versions are ticked, and
        // a notice may have one of its own.
        let unapplied = self.tab == ItemTab::Profiles
            && data.is_some_and(|data| data.profiles.iter().any(|p| p.is_active && p.needs_apply));
        let leads = item.status != ItemStatus::ChangedLocally
            && !unapplied
            && !self
                .versions
                .as_ref()
                .is_some_and(|(versions, _)| self.tab == ItemTab::Versions && versions.read(cx).has_pair());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(8.0))
            .child(
                Button::new("create-patch")
                    .label("Create patch")
                    .sized()
                    .when(leads, |button| button.primary())
                    .off(!idle, &t)
                    .on_click(move |_, window, cx| nav::new_patch(sides.clone(), window, cx)),
            )
            .children(sharing_is_on(cx).then(|| {
                Button::new("share")
                    .label("Share")
                    .accessibility_label("Share this folder")
                    .sized()
                    .off(!idle, &t)
                    .on_click(move |_, window, cx| {
                        nav::open_dialog(Dialog::Share { item: id, with: Vec::new() }, window, cx)
                    })
            }))
            .child(self.more_button(item, cx))
    }

    fn export_information(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .add_filter("Version information", &["udmlist"])
            .set_file_name(format!("{}.udmlist", safe_name(name)));
        self.picking = Some(cx.spawn_in(window, async move |_, cx| {
            if let Some(file) = dialog.save_file().await {
                let output = file.path().to_path_buf();
                let _ = cx.update(|window, cx| {
                    perform(window, cx, None, move |b| b.export_file_list(id, &output));
                });
            }
        }));
    }

    pub(super) fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let Some(name) = store.read(cx).item(self.id).map(|item| item.name.clone()) else { return };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let subscription = cx.subscribe_in(&input, window, |page, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => page.finish_rename(window, cx),
            _ => {}
        });
        // Deferred: a closing menu gives the focus back to its button first.
        let field = input.clone();
        window.defer(cx, move |window, cx| {
            field.focus_handle(cx).focus(window, cx);
            field.update(cx, |field, cx| field.select_all(window, cx));
        });
        self.rename = Some((input, subscription));
        cx.notify();
    }

    fn finish_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = &self.rename else { return };
        let name = input.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let id = self.id;
        self.rename = None;
        perform(window, cx, Some("Renamed"), move |b| b.rename_item(id, &name));
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        self.rename = None;
        cx.notify();
    }

    fn rename_field(&self, input: &Entity<InputState>, cx: &mut Context<Self>) -> Div {
        let empty = input.read(cx).value().trim().is_empty();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(dp(8.0))
            .pb(dp(4.0))
            .on_action(cx.listener(|page, _: &Escape, _, cx| page.cancel_rename(cx)))
            .child(div().flex_1().min_w(dp(200.0)).child(text_input(input, "Folder name", cx)))
            .child(
                Button::new("save-name")
                    .primary()
                    .label("Save name")
                    .off(empty, &tokens(cx))
                    .on_click(cx.listener(|page, _, window, cx| page.finish_rename(window, cx))),
            )
            .child(
                Button::new("cancel-name")
                    .label("Cancel")
                    .on_click(cx.listener(|page, _, _, cx| page.cancel_rename(cx))),
            )
    }

    fn more_button(&self, item: &LibraryItem, cx: &mut Context<Self>) -> impl IntoElement {
        let item = item.clone();
        let kept = self.detail.read(cx).ready().map(|data| keep::Kept::of(data));
        let page = cx.weak_entity();
        Button::new("more")
            .ghost()
            .icon(Icons::Ellipsis)
            .h(dp(32.0))
            .w(dp(32.0))
            .px(dp(0.0))
            .accessibility_label("More actions")
            .tooltip("More actions")
            .dropdown_menu(move |menu, window, cx| overflow_menu(menu, &item, kept, page.clone(), window, cx))
    }
}

/// From the version before the installed one to that.
fn patch_sides(data: &ItemDetail) -> PatchSides {
    let item = data.item.id;
    let installed = data.versions.iter().find(|version| version.is_current);
    PatchSides {
        from: version_before(&data.versions).map(|version| PatchBase::KnownVersion { item, build: version.build }),
        to: installed.map(|version| PatchTarget::KnownVersion { item, build: version.build }),
    }
}

fn overflow_menu(
    menu: PopupMenu,
    item: &LibraryItem,
    kept: Option<keep::Kept>,
    page: WeakEntity<ItemPage>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let id = item.id;
    let idle = words::is_idle(&item.status);
    let name = item.name.clone();
    let rename = page.clone();
    let menu = menu
        .item(menu_item("Rename…").on_click(move |_, window, cx| {
            let _ = rename.update(cx, |page, cx| page.start_rename(window, cx));
        }))
        .item(menu_item("Open in Explorer").disabled(item.status == ItemStatus::Missing).on_click({
            let path = item.path.clone();
            move |_, _, cx| cx.reveal_path(&path)
        }))
        .separator()
        .item(menu_item("Check files").disabled(!idle).on_click(move |_, window, cx| {
            perform(window, cx, None, move |b| b.check_files(id));
        }))
        .item(menu_item("Keep as a new version…").disabled(!idle).on_click({
            let item = item.clone();
            move |_, window, cx| record_changes(&item, window, cx)
        }))
        .when(!sharing_is_on(cx), |menu| {
            menu.item(menu_item("Share…").disabled(!idle).on_click(move |_, window, cx| {
                nav::open_dialog(Dialog::Share { item: id, with: Vec::new() }, window, cx);
            }))
        })
        .item(menu_item("Export version information…").disabled(!idle).on_click({
            let (page, name) = (page.clone(), name.clone());
            move |_, window, cx| {
                let _ = page.update(cx, |page, cx| page.export_information(&name, window, cx));
            }
        }))
        .separator()
        .map(|menu| match kept {
            Some(kept) => {
                menu.submenu("Keep previous versions", window, cx, move |menu, _, _| keep::menu(menu, id, kept))
            }
            None => menu,
        })
        .item(
            menu_item("Free up space…")
                .on_click(move |_, window, cx| nav::open_dialog(Dialog::cleanup(Some(id)), window, cx)),
        )
        .separator();
    let path = item.path.display().to_string();
    menu.item(menu_item("Remove from library…").on_click(move |_, window, cx| {
        let spec = ConfirmSpec {
            title: format!("Remove {name} from your library?").into(),
            message: format!(
                "The files in {path} stay exactly as they are. UDM only forgets this folder, its kept versions and \
                 its version information."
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
                    crate::nav::report("Removed from your library. Your files were not touched.", window, cx);
                    nav::back(window, cx);
                },
            );
        });
    }))
}
