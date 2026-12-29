//! The menus of the two pieces: the versions of the folder first, then the ways
//! to something else.

use gpui_kit::assets::IconName;
use gpui_kit::*;

use super::{Folder, NewPatchPage, Source, Which};
use crate::pages::item::date_line;
use crate::ui::menu::{MenuItem, MenuRow};

/// A menu of a piece that is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Open {
    pub which: Which,
    pub step: Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Everything that can stand there.
    Choice,
    /// The versions of all other folders in UDM.
    Folders,
}

/// The versions of `folder` that can stand there, but for the one on the `other`
/// side.
/// `named` says the folder with each, where several stand in one list.
fn versions(
    page: &Entity<NewPatchPage>,
    which: Which,
    folder: &Folder,
    now: Option<&Source>,
    other: Option<&Source>,
    named: bool,
) -> Vec<MenuItem> {
    let rows = folder.versions.iter().filter(|version| which.takes(version)).filter_map(|version| {
        let source = Source::Version { item: folder.id, build: version.build };
        if other == Some(&source) {
            return None;
        }
        let (chosen, page, picked) = (now == Some(&source), page.clone(), source);
        let choose = move |window: &mut Window, cx: &mut App| {
            page.update(cx, |page, cx| {
                page.set(which, picked.clone(), window, cx);
                page.focus(window, cx);
            });
        };
        let when = if version.is_current { "Installed".to_string() } else { date_line(version, &folder.versions) };
        let row = match named {
            true => MenuRow::new(folder.name.clone(), choose).second(version.title().to_string()),
            false => MenuRow::new(version.title().to_string(), choose),
        };
        Some(row.value(when).chosen(chosen).into())
    });
    rows.collect()
}

impl NewPatchPage {
    /// What the menu of a piece offers.
    pub(super) fn choices(page: &Entity<Self>, open: Open, cx: &App) -> Vec<MenuItem> {
        let this = page.read(cx);
        let which = open.which;
        let now = this.side(which).map(|side| &side.source);
        let other = this.side(which.other()).map(|side| &side.source);
        let folders = this.library.read(cx).ready().map(Vec::as_slice).unwrap_or_default();
        let own = this.item().and_then(|item| folders.iter().find(|folder| folder.id == item));
        let elsewhere = folders.iter().filter(|folder| own.is_none_or(|own| own.id != folder.id));
        if open.step == Step::Folders {
            return elsewhere.flat_map(|folder| versions(page, which, folder, now, other, true)).collect();
        }
        let mut items = own.map(|folder| versions(page, which, folder, now, other, false)).unwrap_or_default();
        if !items.is_empty() {
            items.push(MenuItem::Line);
        }
        let act = |act: fn(&mut Self, Which, &mut Window, &mut Context<Self>)| {
            let page = page.clone();
            move |window: &mut Window, cx: &mut App| page.update(cx, |page, cx| act(page, which, window, cx))
        };
        if elsewhere.clone().any(|folder| folder.versions.iter().any(|version| which.takes(version))) {
            let name = if own.is_some() { "From another folder in UDM…" } else { "From a folder in UDM…" };
            let further = act(|page, which, _, cx| {
                page.open = Some(Open { which, step: Step::Folders });
                cx.notify();
            });
            items.push(MenuRow::new(name, further).glyph(IconName::Archive).into());
        }
        let browse = act(|page, which, window, cx| page.browse(which, false, window, cx));
        items.push(MenuRow::new("Another folder on this PC…", browse).glyph(IconName::Folder).into());
        if which == Which::Old {
            let list = act(|page, which, window, cx| page.browse(which, true, window, cx));
            items.push(MenuRow::new("A version file from somebody…", list).glyph(IconName::FileText).into());
        }
        if this.can_swap(cx) {
            items.push(MenuItem::Line);
            let swap = act(|page, _, window, cx| page.swap(window, cx));
            items.push(MenuRow::new("Swap old and new", swap).glyph(IconName::ArrowLeftRight).into());
        }
        items
    }
}
