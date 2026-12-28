//! The top of the item page: name, path, state, the one thing to do next where
//! the open tab does not offer it itself, and everything else in a menu.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Audience, ItemStatus, LibraryItem, format};

use super::{ItemPage, words};
use crate::nav::{self, Dialog, ItemTab, Page};
use crate::pages::actions::{NextStep, record_changes};
use crate::pages::friends::audience_name;
use crate::store::{perform, perform_then};
use crate::theme::{TextRole as _, dp, tokens, window_size};
use crate::ui::{ConfirmSpec, IconTile, StatusBadge, confirm, menu_item, text_input};

/// What the menu needs to know, taken when it is drawn.
#[derive(Clone)]
struct MenuFacts {
    item: LibraryItem,
    audiences: Vec<Audience>,
}

impl ItemPage {
    pub(super) fn header(&mut self, item: &LibraryItem, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let name = match &self.rename {
            Some((input, _)) => self.rename_field(input, cx).into_any_element(),
            None => div()
                .flex()
                .items_center()
                .gap(dp(4.0))
                .min_w_0()
                .child(
                    div()
                        .id("page-title")
                        .role(Role::Heading)
                        .aria_level(1)
                        .aria_label(item.name.clone())
                        .min_w_0()
                        .line_clamp(2)
                        .text_ellipsis()
                        .text_page_title()
                        .child(item.name.clone()),
                )
                .child(
                    Button::new("rename")
                        .ghost()
                        .flex_none()
                        .icon(Icons::Pencil)
                        .accessibility_label("Rename")
                        .tooltip("Rename")
                        .on_click(cx.listener(|page, _, window, cx| page.start_rename(window, cx))),
                )
                .into_any_element(),
        };
        let path = item.path.clone();
        let location = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(dp(18.0))
            .min_w_0()
            .text_support()
            .text_color(t.secondary)
            // A long path pushes the button below and then keeps both of its ends.
            .child(div().min_w_0().max_w_full().truncate().text_ellipsis_middle().child(format!(
                "{} · {}",
                format::bytes(item.size),
                item.path.display()
            )))
            .child(
                Button::new("open-explorer")
                    .ghost()
                    .flex_none()
                    // Its icon lines up with the text when it is on a line of its own.
                    .ml(dp(-10.0))
                    .icon(Icons::FolderOpen)
                    .label("Open in Explorer")
                    .when(item.status != ItemStatus::Missing, |button| button.text_color(t.link))
                    .disabled(item.status == ItemStatus::Missing)
                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
            );

        // With little room, or large text, the main button gets a line of its own
        // instead of squeezing the name away. The menu stays in its corner.
        let narrow = window_size(window).0 < 760.0;
        let renaming = self.rename.is_some();
        let next = if renaming { None } else { self.next_button(item, cx) };
        let (beside, below) = if narrow { (None, next) } else { (next, None) };
        let menu = (!renaming).then(|| self.more_button(item, cx));
        div()
            .flex()
            .flex_col()
            .gap(dp(8.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(dp(12.0))
                    .child(div().pt(dp(4.0)).child(IconTile::item(item)))
                    .child(div().flex_1().min_w_0().child(name).child(location))
                    .child(div().flex().flex_none().gap(dp(8.0)).children(beside).children(menu)),
            )
            .child(
                div()
                    .id("status")
                    .role(Role::Status)
                    .aria_label(words::status_sentence(&item.status))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(dp(8.0))
                    .child(StatusBadge::item(&item.status))
                    .child(div().text_body().text_color(t.secondary).child(words::status_sentence(&item.status))),
            )
            .children(below.map(|button| div().flex().child(button)))
    }

    /// The one thing the folder most likely needs, chosen by its state, unless the
    /// open tab offers it already.
    fn next_button(&self, item: &LibraryItem, cx: &mut Context<Self>) -> Option<Button> {
        let step = NextStep::of(&item.status);
        let overview = self.tab == ItemTab::Overview;
        let elsewhere = match step {
            // The tab beside this one; the overview compares the two versions.
            NextStep::SeeVersions => true,
            // The overview has the running task, and the notice about the changes.
            NextStep::ViewProgress => overview || item.active_job.is_none(),
            NextStep::Record => overview,
            NextStep::Recover | NextStep::Locate | NextStep::Share => false,
        };
        if elsewhere {
            return None;
        }
        // Other tabs have a main action of their own, unless nothing works yet.
        let leads = overview || matches!(step, NextStep::Recover | NextStep::Locate);
        Some(Button::new("next-step").label(step.label()).h(dp(36.0)).when(leads, |button| button.primary()).on_click(
            cx.listener(move |page, _, window, cx| {
                if let Some(item) = crate::app::store(cx).read(cx).item(page.id).cloned() {
                    step.take(&item, window, cx);
                }
            }),
        ))
    }

    fn export_information(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .add_filter("Version information", &["udmlist"])
            .set_file_name(format!("{name}.udmlist"));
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
                    .disabled(empty)
                    .on_click(cx.listener(|page, _, window, cx| page.finish_rename(window, cx))),
            )
            .child(
                Button::new("cancel-name")
                    .label("Cancel")
                    .on_click(cx.listener(|page, _, _, cx| page.cancel_rename(cx))),
            )
    }

    fn more_button(&self, item: &LibraryItem, cx: &mut Context<Self>) -> impl IntoElement {
        let facts = MenuFacts {
            item: item.clone(),
            audiences: self.detail.read(cx).ready().map(|d| d.shared_with.clone()).unwrap_or_default(),
        };
        let page = cx.weak_entity();
        Button::new("more")
            .icon(Icons::Ellipsis)
            .h(dp(36.0))
            .w(dp(36.0))
            .accessibility_label("More actions")
            .tooltip("More actions")
            .dropdown_menu(move |menu, _, _| overflow_menu(menu, &facts, page.clone()))
    }
}

fn overflow_menu(mut menu: PopupMenu, facts: &MenuFacts, page: WeakEntity<ItemPage>) -> PopupMenu {
    let id = facts.item.id;
    let idle = words::is_idle(&facts.item.status);
    let name = facts.item.name.clone();
    let rename = page.clone();
    menu = menu
        .item(menu_item("Rename…").on_click(move |_, window, cx| {
            let _ = rename.update(cx, |page, cx| page.start_rename(window, cx));
        }))
        .item(menu_item("Check files").disabled(!idle).on_click(move |_, window, cx| {
            perform(window, cx, None, move |b| b.check_files(id));
        }))
        .item(menu_item("Record changes…").disabled(!idle).on_click({
            let item = facts.item.clone();
            move |_, window, cx| record_changes(&item, window, cx)
        }))
        .item(menu_item("Create patch…").disabled(!idle).on_click(move |_, window, cx| {
            nav::open_dialog(Dialog::PatchCreate { item: Some(id), file_list: None }, window, cx)
        }))
        .item(menu_item("Export version information…").disabled(!idle).on_click({
            let (page, name) = (page.clone(), name.clone());
            move |_, window, cx| {
                let _ = page.update(cx, |page, cx| page.export_information(&name, window, cx));
            }
        }))
        .separator();
    for audience in &facts.audiences {
        let who = audience_name(audience).to_string();
        let audience = audience.clone();
        menu = menu.item(menu_item(format!("Stop sharing with {who}…")).on_click(move |_, window, cx| {
            let spec = ConfirmSpec {
                title: format!("Stop sharing with {who}?").into(),
                message: format!(
                    "{who} can no longer receive this folder from you. What they already have stays with them, and \
                     your files do not change."
                )
                .into(),
                action: "Stop sharing".into(),
                destructive: true,
            };
            let audience = audience.clone();
            confirm(spec, window, cx, move |window, cx| {
                let audience = audience.clone();
                perform(window, cx, Some("Stopped sharing"), move |b| b.stop_sharing(id, audience));
            });
        }));
    }
    let path = facts.item.path.display().to_string();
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
                    crate::ui::toast(window, cx, "Removed from your library. Your files were not touched.");
                    nav::go(Page::Library, window, cx);
                },
            );
        });
    }))
}
