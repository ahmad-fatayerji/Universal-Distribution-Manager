//! What stands beside the tab of a folder's page: the three parts, *Create patch*
//! and everything else in a menu. The name in the tab turns into a field while the
//! folder is renamed.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::*;
use udm_api::{FollowMode, Following, ItemDetail, ItemStatus, LibraryItem, PatchBase, PatchTarget, UpdateSource};

use super::{ItemPage, keep, own_files, version_before, words};
use crate::flows::people;
use crate::flows::pick::safe_name;
use crate::nav::{self, Dialog, ItemTab, PatchSides, Place, SettingsSection};
use crate::pages::actions::{record_changes, remove_from_library};
use crate::store::perform;
use crate::theme::{dp, tokens};
use crate::ui::menu::{MenuItem, MenuRow, commands, menu};
use crate::ui::room::{Room, Step};
use crate::ui::{self, ButtonExt as _, IconButton, Segmented, text_input};

impl ItemPage {
    /// The sides of a patch of this folder, as far as they are certain.
    pub fn sides(&self, cx: &App) -> PatchSides {
        let idle = crate::app::store(cx).read(cx).item(self.id).is_some_and(|item| words::is_idle(&item.status));
        self.detail.read(cx).ready().filter(|_| idle).map(|data| self.sides_of(data)).unwrap_or_default()
    }

    /// From the version before the installed one to that. After a launcher's update
    /// that is not recorded yet, from what was recorded to what is there now.
    fn sides_of(&self, data: &ItemDetail) -> PatchSides {
        let item = data.item.id;
        let version = |build| PatchBase::KnownVersion { item, build };
        let Some(installed) = data.versions.iter().find(|version| version.is_current).map(|version| version.build)
        else {
            return PatchSides::default();
        };
        if data.changes.as_ref().is_some_and(|changes| changes.updated_by.is_some()) {
            let now = PatchTarget::Folder(data.item.path.clone());
            return PatchSides { from: Some(version(installed)), to: Some(now) };
        }
        let before = self.work.just_replaced().or_else(|| version_before(&data.versions).map(|version| version.build));
        PatchSides { from: before.map(version), to: Some(PatchTarget::KnownVersion { item, build: installed }) }
    }

    /// The parts, then *Create patch* and the menu.
    pub(super) fn commands(
        &mut self,
        item: &LibraryItem,
        room: &Room,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = tokens(cx);
        let data = self.detail.read(cx).ready();
        let empty = data.is_some_and(|data| words::is_still_empty(data));
        let idle = words::is_idle(&item.status) && !empty;
        let sides = data.map(|data| self.sides_of(data)).unwrap_or_default();
        let parts = if room.narrow() {
            self.parts_menu(window, cx).into_any_element()
        } else {
            self.parts().into_any_element()
        };
        // With very little room it is in the menu.
        let small = room.step == Step::Small;
        let patch = (idle && small).then(|| sides.clone());
        let create = (!small).then(|| {
            let create = Button::new("create-patch").caption("Create patch").off(!idle, &t);
            create.on_click(move |_, window, cx| nav::new_patch(sides.clone(), window, cx))
        });
        let more = self.more_button(item, patch, window, cx);
        let both = div().flex().items_center().gap(dp(8.0)).children(create).child(more);
        div().flex().flex_none().items_center().gap(dp(24.0)).child(parts).child(both)
    }

    fn parts(&self) -> Segmented {
        let (id, parts) = (self.id, self.parts.clone());
        Segmented::new("folder-parts", ItemTab::ALL.map(ItemTab::label), self.tab as usize, move |at, window, cx| {
            if let Some(tab) = ItemTab::ALL.get(at) {
                nav::go(Place::Folder { id, tab: *tab }, window, cx);
                // Opening a place puts the focus on the page, and this is only
                // another part of it. Deferred, as opening is.
                let parts = parts.clone();
                window.defer(cx, move |window, cx| parts.focus(window, cx));
            }
        })
        .track_focus(&self.parts)
    }

    /// In a narrow window the parts are one button.
    fn parts_menu(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, current) = (self.id, self.tab);
        let trigger = ui::dropdown("folder-part", current.label(), format!("Part: {}", current.label()), cx);
        let entries = move |_: &mut App| {
            ItemTab::ALL
                .into_iter()
                .map(|tab| {
                    let go = move |window: &mut Window, cx: &mut App| {
                        nav::go(Place::Folder { id, tab }, window, cx);
                    };
                    MenuRow::new(tab.label(), go).chosen(tab == current).into()
                })
                .collect()
        };
        div().w(dp(140.0)).child(menu("part-menu", trigger, entries, window, cx))
    }

    fn export_information(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .add_filter("Version file", &["udmlist"])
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
        self.resting.focus(window, cx);
        perform(window, cx, Some("Renamed"), move |b| b.rename_item(id, &name));
        cx.notify();
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rename = None;
        self.resting.focus(window, cx);
        cx.notify();
    }

    pub(super) fn rename_field(&self, cx: &mut Context<Self>) -> Div {
        let Some((input, _)) = &self.rename else { return div() };
        let empty = input.read(cx).value().trim().is_empty();
        div()
            .flex()
            .flex_1()
            .items_center()
            .gap(dp(4.0))
            .on_action(cx.listener(|page, _: &Escape, window, cx| page.cancel_rename(window, cx)))
            .child(div().flex_1().min_w(dp(120.0)).child(text_input(input, "Folder name")))
            // A folder without a name cannot be saved.
            .children((!empty).then(|| {
                IconButton::new("save-name", Icons::Check, "Save name")
                    .tooltip("Save name (Enter)")
                    .on_click(cx.listener(|page, _, window, cx| page.finish_rename(window, cx)))
            }))
            .child(
                IconButton::new("cancel-name", Icons::X, "Cancel")
                    .tooltip("Cancel (Escape)")
                    .on_click(cx.listener(|page, _, window, cx| page.cancel_rename(window, cx))),
            )
    }

    /// `patch` are the sides of a patch where the menu has *Create patch* too.
    fn more_button(
        &self,
        item: &LibraryItem,
        patch: Option<PatchSides>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let item = item.clone();
        let copy = self.detail.read(cx).ready().map(|data| data.copy.clone());
        let kept = self.detail.read(cx).ready().map(|data| keep::Kept::of(data));
        let following = self.detail.read(cx).ready().and_then(|data| data.following);
        // Where only the program's own files differ, its piece does not offer it.
        let detail = self.detail.read(cx).ready();
        let restorable = detail.is_some_and(|data| own_files::is_own_writing(data) && keep::can_restore(data));
        let publishers = publishers(self.detail.read(cx).ready().map(|data| data.as_ref()), item.id, cx);
        let page = cx.weak_entity();
        let trigger = Button::new("more")
            .ghost()
            .icon(Icons::Ellipsis)
            .size(dp(36.0))
            .px(dp(0.0))
            .rounded(px(10.0))
            .accessibility_label("More actions")
            .tooltip("More actions");
        let entries = move |_: &mut App| {
            let create = patch.clone().map(|sides| {
                let create = move |window: &mut Window, cx: &mut App| nav::new_patch(sides.clone(), window, cx);
                row(Icons::FilePlusCorner, "Create patch", create).into()
            });
            create
                .into_iter()
                .chain(entries(&item, copy.as_ref(), kept, restorable, &publishers, following, &page))
                .collect()
        };
        commands("folder-menu", trigger, entries, window, cx).anchor(Anchor::TopRight)
    }
}

/// Somebody else who offers versions of a folder.
type Publisher = (udm_api::DeviceId, String);

/// Those who offer a version of this folder to this PC, or have one.
fn publishers(data: Option<&ItemDetail>, item: udm_api::CollectionId, cx: &App) -> Vec<Publisher> {
    if !crate::app::store(cx).read(cx).is_social() {
        return Vec::new();
    }
    let people = crate::app::store(cx).read(cx).people();
    let offered = people.incoming.iter().filter(|offer| offer.item == item).map(|offer| &offer.from);
    let held = data.into_iter().flat_map(|data| data.versions.iter().flat_map(|version| &version.peers));
    let mut all: Vec<Publisher> = Vec::new();
    for peer in offered.chain(held) {
        if !all.iter().any(|(id, _)| *id == peer.id) {
            all.push((peer.id, peer.name.clone()));
        }
    }
    all
}

fn entries(
    item: &LibraryItem,
    copy: Option<&udm_api::CopyState>,
    kept: Option<keep::Kept>,
    restorable: bool,
    publishers: &[Publisher],
    following: Option<Following>,
    page: &WeakEntity<ItemPage>,
) -> Vec<MenuItem> {
    let id = item.id;
    let idle = words::is_idle(&item.status);
    // A folder to receive into, before anything has come.
    let empty = item.version.is_none() && item.file_count == 0;
    let mut all: Vec<MenuItem> = Vec::new();
    let path = item.path.clone();
    let explorer = row(Icons::FolderOpen, "Open in Explorer", move |_, cx| cx.reveal_path(&path));
    all.push(explorer.off(item.status == ItemStatus::Missing).into());
    let renamed = page.clone();
    let rename = row(Icons::Pencil, "Rename…", move |window, cx| {
        let _ = renamed.update(cx, |page, cx| page.start_rename(window, cx));
    });
    all.extend([rename.into(), MenuItem::Line]);
    let check = row(Icons::Check, "Check files", move |window, cx| {
        perform(window, cx, None, move |b| b.check_files(id));
    });
    all.push(check.off(!idle).into());
    let recorded = item.clone();
    let record = match item.status == ItemStatus::ChangedLocally {
        true => row(Icons::Save, "Keep as a new version…", move |window, cx| record_changes(&recorded, window, cx)),
        // Nothing is known to have changed: it looks, and says so if that is true.
        false => row(Icons::Save, "Keep as a new version", move |window, cx| {
            perform(window, cx, None, move |b| b.scan(id));
        }),
    };
    all.push(record.off(!idle).into());
    if restorable && item.status == ItemStatus::ChangedLocally {
        let restore = row(Icons::RotateCcw, "Restore files…", move |window, cx| {
            nav::open_dialog(Dialog::Preview(UpdateSource::Restore { item: id }), window, cx)
        });
        all.push(restore.off(!idle).into());
    }
    let (saved, name) = (page.clone(), item.name.clone());
    let save = row(Icons::FileText, "Save a version file…", move |window, cx| {
        let _ = saved.update(cx, |page, cx| page.export_information(&name, window, cx));
    });
    all.extend([save.off(!idle).into(), MenuItem::Line]);
    if let Some(row) = copy.and_then(|copy| keep::copy_row(item, copy)) {
        all.extend([row.glyph(Icons::Copy).into(), MenuItem::Line]);
    }
    // Also for somebody alone: it is the way to the first friend.
    let offer = row(Icons::Share2, "Offer to a friend…", move |window, cx| {
        nav::go(Place::Offer { item: id, build: None, to: None }, window, cx);
    });
    all.push(offer.off(!idle || empty).into());
    let folder = item.name.clone();
    let follow = |publisher: &Publisher, name: String| {
        let (publisher, folder) = (publisher.clone(), folder.clone());
        let choices = move |_: &mut App| follow_choices(id, &folder, &publisher, following);
        MenuItem::from(MenuRow::leading(name, choices).glyph(Icons::Bell))
    };
    if let [who] = publishers {
        all.push(follow(who, format!("New versions from {}", who.1)));
    } else if !publishers.is_empty() {
        let each: Vec<MenuItem> = publishers.iter().map(|who| follow(who, who.1.clone())).collect();
        let friends = move |_: &mut App| each.clone();
        all.push(MenuRow::leading("New versions from friends", friends).glyph(Icons::Bell).into());
    }
    if let Some(kept) = kept {
        let choices = move |_: &mut App| keep::choices(id, kept);
        all.push(MenuRow::leading("Keep previous versions", choices).glyph(Icons::RotateCcwClock).into());
    }
    let free = row(Icons::HardDrive, "Free up space…", move |window, cx| {
        nav::open_dialog(Dialog::cleanup(Some(id)), window, cx);
    });
    let apply = row(Icons::PackageOpen, "Apply a patch…", |window, cx| nav::apply_patch(None, window, cx));
    let settings =
        row(Icons::Settings, "Settings", |window, cx| nav::open_settings(SettingsSection::default(), window, cx));
    let removed = item.clone();
    let remove = row(Icons::X, "Remove from library…", move |window, cx| remove_from_library(&removed, window, cx));
    all.extend([free.into(), MenuItem::Line, apply.value("Ctrl+O").into(), settings.value("Ctrl+,").into()]);
    all.extend([MenuItem::Line, remove.into()]);
    all
}

fn row(glyph: Icons, name: &'static str, act: impl Fn(&mut Window, &mut App) + 'static) -> MenuRow {
    MenuRow::new(name, act).glyph(glyph)
}

/// A folder follows one person at a time.
fn follow_choices(
    id: udm_api::CollectionId,
    folder: &str,
    (publisher, who): &Publisher,
    following: Option<Following>,
) -> Vec<MenuItem> {
    let now = following.filter(|f| f.publisher == *publisher).map_or(FollowMode::Off, |f| f.mode);
    let choices = [
        (FollowMode::Off, "Only show them"),
        (FollowMode::Notify, "Tell me"),
        (FollowMode::Install, "Install them automatically…"),
    ];
    let choice = |(mode, label): (FollowMode, &'static str)| {
        let (publisher, who, folder) = (*publisher, who.clone(), folder.to_string());
        let choose = move |window: &mut Window, cx: &mut App| match mode {
            FollowMode::Install => people::ask_to_install(id, publisher, &who, &folder, window, cx),
            _ => people::follow(id, Following { publisher, mode }, window, cx),
        };
        MenuItem::from(MenuRow::new(label, choose).chosen(now == mode))
    };
    choices.into_iter().map(choice).collect()
}
