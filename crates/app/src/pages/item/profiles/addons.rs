//! The add-ons of the chosen profile, in their order, and the stored ones it
//! does not use.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{PackageFit, PackageId, PackageInfo, ProfileId, ProfileInfo};

use super::ProfilesTab;
use super::model::{self, Entries};
use super::reveal::Reveal;
use crate::store::perform;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ConfirmSpec, confirm, menu_item};

/// An add-on on its way to another place in the list.
#[derive(Clone)]
struct Dragged {
    profile: ProfileId,
    package: PackageId,
    name: SharedString,
}

/// What follows the pointer.
struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .px(dp(12.0))
            .py(dp(8.0))
            .rounded(dp(8.0))
            .bg(t.raised)
            .border_1()
            .border_color(t.link)
            .text_color(t.foreground)
            .text_item_name()
            .child(self.0.clone())
    }
}

/// "212 files replaced · 70 added · 6.0 GB", which may wrap between the facts only.
fn facts(parts: Vec<String>) -> Div {
    let last = parts.len().saturating_sub(1);
    let parts = parts.into_iter().enumerate();
    div().flex().flex_wrap().gap_x(dp(4.0)).children(
        parts.map(|(at, part)| div().whitespace_nowrap().child(if at < last { format!("{part} ·") } else { part })),
    )
}

/// The name, what it changes, and whatever else should be known about it.
fn description(package: &PackageInfo, notes: Vec<(String, Hsla)>, cx: &App) -> Div {
    let t = tokens(cx);
    let name = match &package.version {
        Some(version) => format!("{} {version}", package.name),
        None => package.name.clone(),
    };
    div()
        .flex_1()
        .min_w_0()
        .child(div().text_item_name().line_clamp(2).child(name))
        .child(facts(model::changes(package)).text_support().text_color(t.secondary))
        .children(notes.into_iter().map(|(note, ink)| div().text_support().text_color(ink).child(note)))
}

impl ProfilesTab {
    /// Moves an add-on, and keeps the focus on its row: the arrow that was
    /// pressed may not be possible any more.
    fn move_addon(
        &mut self,
        profile: ProfileId,
        list: &Entries,
        package: PackageId,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some([up, down]) = self.arrows.get(&package) {
            if to == 0 && up.is_focused(window) {
                down.focus(window, cx);
            } else if to + 1 == list.len() && down.is_focused(window) {
                up.focus(window, cx);
            }
        }
        self.reveal = Some(Reveal::Addon(package));
        self.set_entries(profile, model::placed(list.clone(), package, to), window, cx);
    }

    pub(super) fn entry_row(
        &mut self,
        profile: &ProfileInfo,
        list: &Entries,
        at: usize,
        packages: &[PackageInfo],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let &(id, enabled) = list.get(at)?;
        let package = packages.iter().find(|p| p.id == id)?;
        let t = tokens(cx);
        let key = id.0.as_u128() as u64;
        let name: SharedString = package.name.clone().into();
        let profile_id = profile.id;
        let fits = package.fit == PackageFit::Fits;
        let protected = matches!(package.fit, PackageFit::Protected { .. });

        let by_update = !enabled && profile.packages.iter().any(|e| e.package == id && e.switched_off_by_update);
        let mut notes = Vec::new();
        match model::cannot_enable(&package.fit, by_update) {
            Some(reason) => notes.push((reason, t.warning)),
            None if by_update => {
                notes.push(("Switched off by an update. It fits again: switch it on to use it.".to_string(), t.warning))
            }
            None => {}
        }
        if enabled {
            notes.extend(model::overlap_notes(profile, packages, id).into_iter().map(|note| (note, t.foreground)));
        }

        let lead = div().w(dp(36.0)).flex_none().flex().justify_center();
        let lead = if protected {
            lead.child(Icon::new(Icons::ShieldAlert).size(dp(20.0)).text_color(t.warning))
        } else {
            let list = list.clone();
            let set = move |tab: &mut Self, on: bool, window: &mut Window, cx: &mut Context<Self>| {
                let mut list = list.clone();
                if let Some(entry) = list.get_mut(at) {
                    entry.1 = on;
                }
                tab.set_entries(profile_id, list, window, cx);
            };
            let switch = Switch::new(("use", key))
                .checked(enabled && fits)
                .disabled(!fits)
                .accessibility_label(format!("Use {name}"))
                .on_change({
                    let set = set.clone();
                    cx.listener(move |tab, on: &bool, window, cx| set(tab, *on, window, cx))
                });
            // The switch is only 20 pixels high: a click right above or below it counts too.
            let area = div().id(("use-area", key)).h(dp(36.0)).flex().items_center().when(fits, |area| {
                area.on_click(cx.listener(move |tab, _, window, cx| set(tab, !enabled, window, cx)))
            });
            lead.child(area.child(switch))
        };

        let row = div().id(("addon", key)).role(Role::Group).aria_label(name.clone()).flex().items_center();
        let without: Entries = list.iter().copied().filter(|(package, _)| *package != id).collect();
        if protected {
            let remove =
                Button::new(("remove", key)).label("Remove").accessibility_label(format!("Remove: {name}")).on_click(
                    cx.listener(move |tab, _, window, cx| tab.set_entries(profile_id, without.clone(), window, cx)),
                );
            let row = row.gap(dp(12.0)).pl(dp(28.0)).child(lead).child(description(package, notes, cx)).child(remove);
            return Some(row.into_any_element());
        }

        let arrows = self.arrows.entry(id).or_insert_with(|| [cx.focus_handle(), cx.focus_handle()]).clone();
        let [up, down] = arrows;
        let step = |id_part: &'static str, handle: &FocusHandle, to: Option<usize>, cx: &mut Context<Self>| {
            let list = list.clone();
            let to = to.filter(|to| *to < list.len());
            let (icon, label, keys) = match id_part {
                "up" => (Icons::ArrowUp, "Move up", "Alt+Up"),
                _ => (Icons::ArrowDown, "Move down", "Alt+Down"),
            };
            Button::new((id_part, key))
                .ghost()
                .w(dp(32.0))
                .track_focus(handle)
                .icon(icon)
                .accessibility_label(format!("{label}: {name}"))
                .tooltip(format!("{label} ({keys})"))
                .disabled(to.is_none())
                .on_click(cx.listener(move |tab, _, window, cx| {
                    if let Some(to) = to {
                        tab.move_addon(profile_id, &list, id, to, window, cx);
                    }
                }))
        };
        let up = step("up", &up, at.checked_sub(1), cx);
        let down = step("down", &down, Some(at + 1), cx);

        let (tab, menu_name) = (cx.weak_entity(), name.clone());
        let in_use = profile.is_active && enabled;
        let more = Button::new(("addon-more", key))
            .ghost()
            .w(dp(32.0))
            .icon(Icons::Ellipsis)
            .accessibility_label(format!("More actions: {name}"))
            .tooltip("More actions")
            .dropdown_menu(move |menu, _, _| {
                let (tab, list) = (tab.clone(), without.clone());
                let menu = menu.item(menu_item("Remove from this profile").on_click(move |_, window, cx| {
                    let _ = tab.update(cx, |tab, cx| tab.set_entries(profile_id, list.clone(), window, cx));
                }));
                stored_menu(menu, id, &menu_name, in_use)
            });

        let dragged = Dragged { profile: profile_id, package: id, name: name.clone() };
        let grip = div()
            .id("grip")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(dp(16.0))
            .h(dp(32.0))
            .cursor_grab()
            .child(Icon::new(Icons::GripVertical).size(dp(16.0)).text_color(t.secondary))
            .on_drag(dragged, |dragged, _, _, cx| {
                let name = dragged.name.clone();
                cx.new(|_| DragPreview(name))
            });

        let (dropped, keyed) = (list.clone(), list.clone());
        let row = row
            .gap(dp(12.0))
            .rounded(dp(6.0))
            .relative()
            .children(self.reveal_here(Reveal::Addon(id), cx))
            .child(grip)
            .child(lead)
            .child(description(package, notes, cx))
            .child(div().flex().flex_none().child(up).child(down).child(more))
            .drag_over::<Dragged>(move |style, dragged, _, _| {
                if dragged.profile == profile_id && dragged.package != id { style.bg(t.muted) } else { style }
            })
            .on_drop(cx.listener(move |tab, dragged: &Dragged, window, cx| {
                if dragged.profile == profile_id && dragged.package != id {
                    tab.move_addon(profile_id, &dropped, dragged.package, at, window, cx);
                }
            }))
            .on_key_down(cx.listener(move |tab, event: &KeyDownEvent, window, cx| {
                let to = match event.keystroke.key.as_str() {
                    "up" => at.checked_sub(1),
                    "down" => Some(at + 1).filter(|to| *to < keyed.len()),
                    _ => return,
                };
                if let Some(to) = to.filter(|_| event.keystroke.modifiers.alt) {
                    cx.stop_propagation();
                    tab.move_addon(profile_id, &keyed, id, to, window, cx);
                }
            }));
        Some(row.into_any_element())
    }

    /// A stored add-on that the chosen profile does not use. `add_to` is that
    /// profile, or nothing when the original files are chosen.
    pub(super) fn stored_row(
        &self,
        package: &PackageInfo,
        add_to: Option<(&ProfileInfo, &Entries)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = tokens(cx);
        let id = package.id;
        let key = id.0.as_u128() as u64;
        let name = package.name.clone();
        let notes = model::cannot_enable(&package.fit, false).map(|reason| (reason, t.warning)).into_iter().collect();
        let usable = !matches!(package.fit, PackageFit::Protected { .. });
        let add = add_to.filter(|_| usable).map(|(profile, list)| {
            let (profile_id, list, fits) = (profile.id, list.clone(), package.fit == PackageFit::Fits);
            Button::new(("add-to-profile", key))
                .flex_none()
                .label("Add to profile")
                .accessibility_label(format!("Add to profile: {name}"))
                .on_click(cx.listener(move |tab, _, window, cx| {
                    let mut list = list.clone();
                    list.push((id, fits));
                    tab.set_entries(profile_id, list, window, cx);
                }))
        });
        let in_use = self.data(cx).is_some_and(|data| {
            let used = |profile: &ProfileInfo| profile.packages.iter().any(|e| e.package == id && e.enabled);
            data.profiles.iter().any(|profile| profile.is_active && used(profile))
        });
        let menu_name = name.clone();
        let more = Button::new(("stored-more", key))
            .ghost()
            .flex_none()
            .w(dp(32.0))
            .icon(Icons::Ellipsis)
            .accessibility_label(format!("More actions: {name}"))
            .tooltip("More actions")
            .dropdown_menu(move |menu, _, _| stored_menu(menu, id, &menu_name, in_use));
        div()
            .id(("stored", key))
            .role(Role::Group)
            .aria_label(name)
            .flex()
            .items_center()
            .gap(dp(12.0))
            .child(description(package, notes, cx))
            .children(add)
            .child(more)
            .into_any_element()
    }
}

/// Export and delete, which concern the add-on itself rather than a profile.
fn stored_menu(menu: PopupMenu, id: PackageId, name: &str, in_use: bool) -> PopupMenu {
    let (export, delete) = (name.to_string(), name.to_string());
    menu.item(menu_item("Export add-on…").on_click(move |_, window, cx| export_addon(id, export.clone(), window, cx)))
        .item(
            menu_item(if in_use { "Delete add-on (in use)" } else { "Delete add-on…" })
                .disabled(in_use)
                .on_click(move |_, window, cx| delete_addon(id, &delete, window, cx)),
        )
}

fn export_addon(id: PackageId, name: String, window: &mut Window, cx: &mut App) {
    let dialog = rfd::AsyncFileDialog::new()
        .set_parent(window)
        .add_filter("Add-on", &["udmaddon"])
        .set_file_name(format!("{name}.udmaddon"));
    window
        .spawn(cx, async move |cx| {
            if let Some(file) = dialog.save_file().await {
                let output = file.path().to_path_buf();
                let _ = cx.update(|window, cx| {
                    perform(window, cx, None, move |b| b.export_package(id, &output));
                });
            }
        })
        .detach();
}

fn delete_addon(id: PackageId, name: &str, window: &mut Window, cx: &mut App) {
    let spec = ConfirmSpec {
        title: format!("Delete the add-on {name}?").into(),
        message: "It is removed from every profile and its stored files are deleted. Export it first if you may want \
                  it again. The files in your folder do not change."
            .into(),
        action: "Delete add-on".into(),
        destructive: true,
    };
    confirm(spec, window, cx, move |window, cx| {
        perform(window, cx, Some("Add-on deleted"), move |b| b.delete_package(id));
    });
}
