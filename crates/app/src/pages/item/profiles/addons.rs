//! The add-ons with their switches: those of the chosen profile in their order,
//! then the stored ones it does not list.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{PackageFit, PackageId, PackageInfo, ProfileId, ProfileInfo};

use super::ProfilesTab;
use super::choices::opens;
use super::model::{self, Entries};
use super::reveal::Reveal;
use crate::flows::pick::safe_name;
use crate::nav::ProfileForm;
use crate::store::perform;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::menu::{MenuItem, MenuRow, menu};
use crate::ui::room::Room;
use crate::ui::{ConfirmSpec, Tile, Toggle, Tone, confirm, dot, icon};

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
            .rounded(px(8.0))
            .bg(t.surface_raised)
            .border_1()
            .border_color(t.accent)
            .text_color(t.fg)
            .text_item_name()
            .child(self.0.clone())
    }
}

/// What the muted line below a name says.
struct Note {
    text: String,
    /// Somebody should decide what happens with it: a dot stands in front.
    decide: bool,
    /// Shown under the pointer: which files are meant.
    files: Option<SharedString>,
}

/// The name and one muted line: why it cannot be used or what else should be
/// known, and otherwise what it changes.
fn description(package: &PackageInfo, note: Option<Note>, fits: bool, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    let name = match &package.version {
        Some(version) => format!("{} {version}", package.name),
        None => package.name.clone(),
    };
    let note = note.unwrap_or_else(|| Note { text: model::changes(package).join(", "), decide: false, files: None });
    div()
        .id("about")
        .flex_1()
        .min_w_0()
        // What cannot be used stands back.
        .child(div().truncate().text_item_name().when(!fits, |name| name.text_color(t.fg_faint)).child(name))
        .child(
            div()
                .flex()
                .items_center()
                .gap(dp(8.0))
                .mt(dp(3.0))
                .text_support()
                .text_color(t.fg_muted)
                .children(note.decide.then(|| dot(Tone::Warning.color(&t))))
                .child(div().min_w_0().line_clamp(2).child(note.text)),
        )
        .when_some(note.files, |text, files| {
            text.tooltip(move |window, cx| Tooltip::new(files.clone()).build(window, cx))
        })
}

/// The handle to the left of a row, in the room its padding leaves.
const GRIP: f32 = 18.0;
/// How much higher than a row of a list an add-on is.
const HIGHER: f32 = 16.0;

impl ProfilesTab {
    fn move_addon(
        &mut self,
        profile: ProfileId,
        list: &Entries,
        package: PackageId,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal = Some(Reveal::Addon(package));
        self.set_entries(profile, model::placed(list.clone(), package, to), window, cx);
    }

    /// One add-on: its switch in `chosen`, what it is, and its menu. Those that the
    /// profile does not list are simply off; switching one on adds it. Without any
    /// profile the switch makes the first one.
    pub(super) fn addon_row(
        &mut self,
        package: &PackageInfo,
        chosen: Option<(&ProfileInfo, &Entries)>,
        packages: &[PackageInfo],
        room: &Room,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = package.id;
        let key = id.0.as_u128() as u64;
        let t = tokens(cx);
        let name: SharedString = package.name.clone().into();
        let fits = package.fit == PackageFit::Fits;
        let place = chosen.and_then(|(profile, list)| {
            let at = list.iter().position(|(listed, _)| *listed == id)?;
            Some((profile.id, list.clone(), at))
        });
        let enabled = place.as_ref().is_some_and(|(_, list, at)| list[*at].1);
        let by_update = chosen
            .filter(|_| !enabled)
            .is_some_and(|(p, _)| p.packages.iter().any(|e| e.package == id && e.switched_off_by_update));
        let note = match model::cannot_enable(&package.fit, by_update) {
            Some(text) => Some(Note {
                text: text.into(),
                decide: true,
                files: model::changed_files(&package.fit).map(Into::into),
            }),
            None if by_update => {
                Some(Note { text: "Switched off by an update, fits again".into(), decide: true, files: None })
            }
            None => chosen
                .filter(|_| enabled)
                .and_then(|(profile, _)| model::overlap_note(profile, packages, id))
                .map(|text| Note { text, decide: false, files: None }),
        };

        let switch = chosen.map(|(profile, list)| {
            let (profile, list, at) = (profile.id, list.clone(), place.as_ref().map(|(_, _, at)| *at));
            let set = move |tab: &mut Self, on: bool, window: &mut Window, cx: &mut Context<Self>| {
                let mut list = list.clone();
                match at.and_then(|at| list.get_mut(at)) {
                    Some(entry) => entry.1 = on,
                    None => list.push((id, on)),
                }
                tab.set_entries(profile, list, window, cx);
            };
            let tab = cx.weak_entity();
            Toggle::new(format!("Use {name}"), enabled && fits, move |on, window, cx| {
                let _ = tab.update(cx, |tab, cx| set(tab, on, window, cx));
            })
        });
        let switch = switch.unwrap_or_else(|| {
            let tab = cx.weak_entity();
            Toggle::new(format!("Use {name}"), false, move |_, window, cx| {
                let _ = tab.update(cx, |tab, cx| tab.use_first(id, window, cx));
            })
        });
        let switch = switch.off(!fits);

        let in_use = self.data(cx).is_some_and(|data| {
            let used = |profile: &ProfileInfo| profile.packages.iter().any(|e| e.package == id && e.enabled);
            data.profiles.iter().any(|profile| profile.is_active && used(profile))
        });
        let first = chosen.is_none() && packages.first().is_some_and(|first| first.id == id);
        let more = self.addon_menu((id, &name), place.clone(), in_use, first, window, cx);
        let group = SharedString::from(format!("addon-{key}"));
        let line = div()
            .id(("addon", key))
            .role(Role::Group)
            .aria_label(name.clone())
            .group(group.clone())
            .relative()
            .flex()
            .items_center()
            .h(dp(room.row + HIGHER))
            .pl(dp(room.tile_left))
            .pr(dp(room.pad))
            .children(self.reveal_here(Reveal::Addon(id), cx))
            .child(Tile::new(Icons::Puzzle, room))
            .child(description(package, note, fits, cx).ml(dp(room.tile_gap())))
            .child(div().flex_none().ml(dp(room.gap)).child(switch))
            .child(div().flex_none().ml(dp(12.0)).child(more));
        let Some((profile, list, at)) = place else { return line.test_support().into_any_element() };

        // Shown under the pointer only: the menu and Alt with the arrows move
        // it too.
        let dragged = Dragged { profile, package: id, name };
        let grip = div()
            .id("grip")
            .absolute()
            .left(dp(room.tile_left - GRIP - 2.0))
            .top_0()
            .bottom_0()
            .w(dp(GRIP))
            .flex()
            .items_center()
            .justify_center()
            .cursor_grab()
            .opacity(0.)
            .group_hover(group, |grip| grip.opacity(1.))
            .child(icon(Icons::GripVertical, 14.0, t.fg_muted))
            .on_drag(dragged, |dragged, _, _, cx| {
                let name = dragged.name.clone();
                cx.new(|_| DragPreview(name))
            });
        let (dropped, keyed) = (list.clone(), list);
        line.child(grip)
            .drag_over::<Dragged>(move |style, dragged, _, _| {
                if dragged.profile == profile && dragged.package != id { style.bg(t.piece_hover) } else { style }
            })
            .on_drop(cx.listener(move |tab, dragged: &Dragged, window, cx| {
                if dragged.profile == profile && dragged.package != id {
                    tab.move_addon(profile, &dropped, dragged.package, at, window, cx);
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
                    tab.move_addon(profile, &keyed, id, to, window, cx);
                }
            }))
            .test_support()
            .into_any_element()
    }

    /// Its place in the profile that lists it, then what concerns the add-on itself.
    fn addon_menu(
        &self,
        (id, name): (PackageId, &SharedString),
        place: Option<(ProfileId, Entries, usize)>,
        in_use: bool,
        leads_to_profiles: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (tab, menu_name, item) = (cx.weak_entity(), name.clone(), self.item);
        let trigger = Button::new(("addon-more", id.0.as_u128() as u64))
            .ghost()
            .flex_none()
            .size(dp(36.0))
            .px(dp(0.0))
            .rounded(px(10.0))
            .icon(Icons::Ellipsis)
            .accessibility_label(format!("More actions: {name}"))
            .tooltip("More actions");
        let rows = move |_: &mut App| {
            let mut rows: Vec<MenuItem> = Vec::new();
            if let Some((profile, list, at)) = place.clone().filter(|(_, list, _)| list.len() > 1) {
                let ways = [("Move up", "Alt+Up", at.checked_sub(1)), ("Move down", "Alt+Down", Some(at + 1))];
                for (label, key, to) in ways {
                    let (tab, list) = (tab.clone(), list.clone());
                    let to = to.filter(|to| *to < list.len());
                    let go = move |window: &mut Window, cx: &mut App| {
                        if let Some(to) = to {
                            let _ = tab.update(cx, |tab, cx| tab.move_addon(profile, &list, id, to, window, cx));
                        }
                    };
                    rows.push(MenuRow::new(label, go).value(key).off(to.is_none()).into());
                }
                rows.push(MenuItem::Line);
            }
            let (export, delete) = (menu_name.to_string(), menu_name.to_string());
            rows.push(
                MenuRow::new("Export add-on…", move |window, cx| export_addon(id, export.clone(), window, cx)).into(),
            );
            let delete = MenuRow::new("Delete add-on…", move |window, cx| delete_addon(id, &delete, window, cx));
            rows.push(if in_use { delete.off(true).value("In use") } else { delete }.into());
            if leads_to_profiles {
                rows.push(MenuItem::Line);
                rows.push(opens("New profile…", item, ProfileForm::New).into());
            }
            rows
        };
        menu(("addon-menu", id.0.as_u128() as u64), trigger, rows, window, cx)
    }
}

fn export_addon(id: PackageId, name: String, window: &mut Window, cx: &mut App) {
    let dialog = rfd::AsyncFileDialog::new()
        .set_parent(window)
        .add_filter("Add-on", &["udmaddon"])
        .set_file_name(format!("{}.udmaddon", safe_name(&name)));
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
