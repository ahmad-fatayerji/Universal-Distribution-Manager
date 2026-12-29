//! The installed piece: what has to be settled about it, or else who could have it
//! from here.

use gpui_kit::*;
use udm_api::{ItemDetail, ItemStatus, UpdateSource};

use super::super::keep;
use super::super::own_files;
use super::super::words::{self, Damage};
use super::super::{ItemPage, Packages};
use super::next::beside_words;
use super::{Scene, warned};
use crate::flows::parts::join_names;
use crate::nav::{self, Dialog, ItemTab, Place};
use crate::pages::actions::record_changes;
use crate::pages::friend_lines::{Whom, beside_offer};
use crate::theme::tokens;
use crate::ui::folder::Lines;
use crate::ui::person::{Disc, discs, person_line};
use crate::ui::{ButtonExt as _, big, main_button, neutral_button};

/// What the installed piece says and offers to do.
pub(super) struct Installed {
    pub lines: Lines,
    /// It has the main button.
    pub leads: bool,
}

/// "48 GB on this PC", and what became of the safety copy.
pub(super) fn size_words(scene: &Scene, cx: &App) -> AnyElement {
    let size = match scene.installed {
        Some(installed) => {
            keep::size_line(scene.item.size, &scene.data.copy, installed.build, scene.item.origin.as_deref())
        }
        None => String::new(),
    };
    beside_words(size, cx)
}

impl ItemPage {
    pub(super) fn installed(&self, scene: &Scene, cx: &mut Context<Self>) -> Installed {
        let item = scene.item;
        let id = item.id;
        let damage = {
            let store = crate::app::store(cx).read(cx);
            let jobs = store.jobs().ready().into_iter().flatten().filter(|job| job.collection == Some(id));
            Damage::of(jobs).as_ref().map(Damage::sentence)
        };
        let restore = || {
            big(neutral_button("restore", "Restore…"))
                .accessibility_label("Restore files")
                .on_click(move |_, window, cx| {
                    nav::open_dialog(Dialog::Preview(UpdateSource::Restore { item: id }), window, cx)
                })
                .into_any_element()
        };
        let problem = || {
            let installed = scene.installed?.build;
            keep::copy_problem(&scene.data.copy, installed, item.origin.as_deref())
        };
        let settled = |lines: Lines, note: Option<String>, buttons: Vec<AnyElement>| {
            let lines = match note {
                Some(note) => lines.note_plain(&note),
                None => lines,
            };
            lines.action(buttons)
        };
        // A folder that a program only wrote its own files into is as usual; the
        // line below it says that. Keeping them is never something to be done.
        let own_writing = own_files::is_own_writing(scene.data) && damage.is_none();
        let told_apart = scene.data.changes.as_ref().is_some_and(|changes| changes.updated_by.is_none());
        if item.status == ItemStatus::ChangedLocally && !own_writing {
            let label = match &item.origin {
                Some(launcher) if !told_apart => format!("Probably updated by {launcher}"),
                _ => "Installed, files changed".into(),
            };
            let record = item.clone();
            let keep = match told_apart {
                true => neutral_button("record", "Keep as a new version"),
                false => main_button("record", "Keep as a new version"),
            };
            let keep = big(keep).on_click(move |_, window, cx| record_changes(&record, window, cx));
            let buttons = [keep.into_any_element()].into_iter().chain(keep::can_restore(scene.data).then(restore));
            let lines = scene.installed_lines(SharedString::from(label), cx);
            let note = damage.or_else(problem);
            return Installed { lines: settled(lines, note, buttons.collect()), leads: !told_apart };
        }
        if damage.is_some() {
            let lines = scene.installed_lines(warned("Some files are different", cx), cx);
            return Installed { lines: settled(lines, damage, vec![restore()]), leads: false };
        }
        let label = self.work.installed_by();
        let lines = scene.installed_lines(label.map_or_else(|| "Installed".into(), SharedString::from), cx);
        if let Some(off) = switched_off(scene.data, &self.packages, cx) {
            let review = big(neutral_button("review-addons", "Review"))
                .accessibility_label("Review add-ons")
                .on_click(move |_, window, cx| nav::go(Place::Folder { id, tab: ItemTab::Profiles }, window, cx));
            return Installed { lines: settled(lines, Some(off), vec![review.into_any_element()]), leads: false };
        }
        let (mut controls, friends) = self.who_gets_it(scene, cx);
        controls.extend(keep::copy_again(item, &scene.data.copy, cx).map(IntoElement::into_any_element));
        // Where a line about friends stands in the size's place, a copy that is
        // behind still says so.
        Installed { lines: settled(lines, problem().filter(|_| friends), controls), leads: false }
    }

    /// *Offer…* and one line about friends while there is somebody, else how much
    /// the folder takes. Says whether the line about friends is what stands there.
    fn who_gets_it(&self, scene: &Scene, cx: &App) -> (Vec<AnyElement>, bool) {
        let Some(installed) = scene.installed else { return (Vec::new(), false) };
        if !scene.social {
            return (vec![size_words(scene, cx)], false);
        }
        let item = scene.item.id;
        let offer = big(neutral_button("offer", "Offer…"))
            .accessibility_label(format!("Offer {} to a friend", installed.title()))
            .off(!words::is_idle(&scene.item.status), &tokens(cx))
            .on_click(move |_, window, cx| nav::go(Place::Offer { item, build: None, to: None }, window, cx));
        let have = self.friends.read(cx).ready().map_or(&[][..], Vec::as_slice);
        let line = beside_offer(item, installed, &scene.data.versions, &scene.people.offers, have);
        let friends = line.is_some();
        let line = match line {
            Some(line) => {
                let disc = match line.whom {
                    Whom::Group => Disc::group().into_any_element(),
                    Whom::New => Disc::new_person().into_any_element(),
                    Whom::People(people) => {
                        let faces = people.iter().map(|who| Disc::of(who, &scene.people)).collect();
                        discs(faces, tokens(cx).piece_old).into_any_element()
                    }
                };
                person_line("friend-line", disc, line.words, cx)
                    .on_click(move |_, window, cx| {
                        nav::go(Place::Offer { item, build: None, to: Some(line.to) }, window, cx);
                    })
                    .into_any_element()
            }
            None => size_words(scene, cx),
        };
        (vec![offer.into_any_element(), line], friends)
    }
}

/// "Better Lighting was switched off by an update"
fn switched_off(data: &ItemDetail, packages: &Packages, cx: &App) -> Option<String> {
    let packages = packages.read(cx).ready()?;
    let off: Vec<String> = data
        .profiles
        .iter()
        .filter(|profile| profile.is_active)
        .flat_map(|profile| &profile.packages)
        .filter(|entry| entry.switched_off_by_update)
        .filter_map(|entry| packages.iter().find(|package| package.id == entry.package))
        .map(|package| package.name.clone())
        .collect();
    match off.len() {
        0 => None,
        1 => Some(format!("{} was switched off by an update", off[0])),
        2 => Some(format!("{} were switched off by an update", join_names(&off))),
        count => Some(format!("{count} add-ons were switched off by an update")),
    }
}
