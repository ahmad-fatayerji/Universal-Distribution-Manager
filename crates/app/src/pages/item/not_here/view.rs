//! How it looks: the place at the left, hollow until the folder exists, and the
//! offered version at the right, both as on the page of a folder that is here.

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;
use udm_api::{BuildId, IncomingState, Presence, VersionInfo, format, peer_names};

use super::NotHere;
use super::model::{Found, Kind, short_path};
use crate::nav;
use crate::pages::item::pieces::{beside_words, get_label, refuse_button, verbs};
use crate::pages::item::versions::date_line;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::lines::version_name;
use crate::ui::folder::{FolderSurface, Lines, Piece};
use crate::ui::menu::{MenuItem, MenuRow, name_menu};
use crate::ui::page::PageFrame;
use crate::ui::person::{Disc, person_label};
use crate::ui::room::{Room, Step};
use crate::ui::seam::SeamState;
use crate::ui::{ButtonExt as _, big, dot, main_button, neutral_button};

/// Paths longer than this lose their middle, ...
const LONG_PATH: usize = 30;
/// ... and in a tight window those longer than this.
const LONG_IN_TIGHT: usize = 20;

impl NotHere {
    pub fn page(&self, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> PageFrame {
        let Some(found) = self.found.clone() else {
            return PageFrame::new("item", "Folder", |room| FolderSurface::new("folder", room).whole(Empty));
        };
        let place = self.place();
        let (hollow, second) = match place.map(|place| &place.kind) {
            Some(Kind::LooksLike(_) | Kind::Existing) => (false, "Check where it goes"),
            _ => (true, "Not on this PC yet"),
        };
        let left = Piece::lines(self.goes_to(room, window, cx)).hollow(hollow);
        let right = Piece::lines(self.offered(&found, room, window, cx));
        PageFrame::new("item", found.name.clone(), move |room| {
            FolderSurface::new("folder", room).pieces(left, right).seam(SeamState::Rest).apart(true)
        })
        .second(second)
        .tall()
    }

    fn goes_to(&self, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> Lines {
        let t = tokens(cx);
        let line = |words: SharedString| div().text_color(t.fg_muted).child(words);
        let Some(place) = self.place() else {
            let nowhere = self.places.is_some();
            let words = if nowhere { "Choose where it goes" } else { "" };
            let choose = nowhere.then(|| {
                let choose = big(neutral_button("choose-place", "Choose a folder…"));
                choose.on_click(cx.listener(|page, _, window, cx| page.pick(window, cx))).into_any_element()
            });
            let name = div().text_page_title().child("\u{a0}");
            return Lines::new("Goes to", name).date(line(words.into())).action(choose);
        };
        let whole = place.path.display().to_string();
        let shown = short_path(&place.path, if room.tight() { LONG_IN_TIGHT } else { LONG_PATH });
        let cut = shown != whole;
        let tip = SharedString::from(whole.clone());
        let name = div().id("place").min_w_0().truncate().text_page_title().child(shown);
        let name = match cut {
            true => name.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
            false => name,
        };
        let page = cx.entity();
        let (places, chosen) = (self.places.clone().unwrap_or_default(), place.path.clone());
        let entries = move |_: &mut App| {
            let mut rows: Vec<MenuItem> = places
                .iter()
                .map(|place| {
                    let (page, path) = (page.clone(), place.path.clone());
                    let glyph = if place.kind == Kind::New { IconName::FolderPlus } else { IconName::Folder };
                    let choose = move |_: &mut Window, cx: &mut App| {
                        page.update(cx, |page, cx| {
                            page.chosen = Some(path.clone());
                            cx.notify();
                        });
                    };
                    let row = MenuRow::new(place.path.display().to_string(), choose);
                    row.glyph(glyph).second(place.words()).chosen(place.path == chosen).into()
                })
                .collect();
            let page = page.clone();
            let another = move |window: &mut Window, cx: &mut App| page.update(cx, |page, cx| page.pick(window, cx));
            rows.extend([MenuItem::Line, MenuRow::new("Another place…", another).glyph(IconName::FolderOpen).into()]);
            rows
        };
        let name = match self.is_busy() {
            true => name.into_any_element(),
            false => name_menu("goes-to", format!("Goes to {whole}"), name, entries, window, cx),
        };
        let words = match self.shortage() {
            // There is no second way on this page, so what is wrong stands where the
            // space was said.
            Some(shortage) => div()
                .flex()
                .items_center()
                .gap(dp(8.0))
                .child(dot(t.warning))
                .child(div().text_color(t.fg).child(shortage)),
            None => line(place.words().into()),
        };
        Lines::new("Goes to", name).date(words)
    }

    fn offered(&self, found: &Found, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> Lines {
        let t = tokens(cx);
        let muted = |words: String| div().text_color(t.fg_muted).child(words);
        let build = self.build();
        let version = build.and_then(|build| found.version(build));
        let title: SharedString = match version {
            Some(version) => version.title().to_string().into(),
            None => "Choose a version".into(),
        };
        let named = version.is_some_and(|version| version.title.is_some());
        let ink = if named { t.fg } else { t.fg_muted };
        let name = version_name(title.clone(), room).min_w_0().truncate().text_color(ink);
        let can_change = found.versions.len() > 1 && self.offered && !self.is_busy();
        let name = match can_change {
            true => {
                let entries = self.version_choices(found, cx);
                name_menu("version-to-get", format!("Version: {title}"), name, entries, window, cx)
            }
            false => name.into_any_element(),
        };
        let holders = build.map(|build| found.holders(build)).unwrap_or_default();
        let offer = found.offer.as_ref().filter(|offer| Some(offer.version.build) == build);
        let open = offer.filter(|offer| offer.state != IncomingState::NotNow);
        let people = crate::app::store(cx).read(cx).people();
        let label = match (&open, holders.first()) {
            _ if !self.offered => "No longer offered".into_any_element(),
            (Some(offer), _) => {
                person_label(Disc::of(&offer.from, &people), format!("{} offers", offer.from.name)).into_any_element()
            }
            (None, Some(who)) => {
                let words = format!("Available from {}", peer_names(&holders));
                person_label(Disc::of(who, &people), words).into_any_element()
            }
            (None, None) => "Available".into_any_element(),
        };
        let date = match version {
            Some(version) => date_line(version, &found.versions),
            None => format!("{} can be had", format::plural(found.versions.len() as u64, "version", "versions")),
        };
        let mut lines = Lines::new(label, name).date(muted(date));
        if !self.offered {
            let who = found.offer.as_ref().map_or_else(|| "Nobody".to_string(), |offer| offer.from.name.clone());
            let words = if who == "Nobody" {
                "Nobody offers it at the moment.".into()
            } else {
                format!("{who} does not offer it any more.")
            };
            let back = big(neutral_button("leave-folder", "Back")).on_click(|_, window, cx| nav::back(window, cx));
            return lines.note_plain(&words).action([back.into_any_element()]);
        }
        let offline = !holders.is_empty() && holders.iter().all(|who| who.presence == Presence::Offline);
        if offline {
            let is = if holders.len() > 1 { "are" } else { "is" };
            let who = peer_names(&holders);
            lines = lines.note_plain(&format!("{who} {is} offline. You can get it once both PCs have UDM open."));
        } else if let Some(text) = offer.and_then(|offer| offer.text.as_deref()) {
            lines = lines.note(text);
        }
        let get = version.filter(|_| !offline).map(|version| self.get_button(version, cx).into_any_element());
        let refuse = open.filter(|_| !self.is_busy()).map(|_| {
            let refuse = refuse_button(offline || room.step == Step::Small, cx);
            refuse.on_click(cx.listener(|page, _, window, cx| page.not_now(window, cx))).into_any_element()
        });
        let size = version.filter(|_| !offline).map(|version| beside_words(self.size(version), cx));
        lines.action(get.into_iter().chain(refuse).chain(size))
    }

    fn get_button(&self, version: &VersionInfo, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (text, spoken) = get_label(version, verbs(version.relationship, false));
        let nowhere = self.place().is_none() || self.shortage().is_some();
        big(main_button("get-next", text))
            .accessibility_label(spoken)
            .loading(self.is_busy())
            .main_off(nowhere, &tokens(cx))
            .on_click(cx.listener(|page, _, window, cx| page.get(window, cx)))
    }

    /// All of it for a new folder. What a folder with files in it lacks is only
    /// known once it was compared.
    fn size(&self, version: &VersionInfo) -> String {
        match (self.place().map(|place| &place.kind), version.full_size) {
            (_, 0) => "Size not known yet".into(),
            (Some(Kind::LooksLike(_) | Kind::Existing), full) => format!("At most {}", format::bytes(full)),
            (_, full) => format::bytes(full),
        }
    }

    fn version_choices(&self, found: &Found, cx: &mut Context<Self>) -> impl Fn(&mut App) -> Vec<MenuItem> + use<> {
        let (page, now) = (cx.entity(), self.build());
        let rows: Vec<(BuildId, String, String)> = found
            .versions
            .iter()
            .map(|version| {
                let from = peer_names(&found.holders(version.build));
                let about = format!("{}, {}", date_line(version, &found.versions), format::bytes(version.full_size));
                let about = if from.is_empty() { about } else { format!("{about} from {from}") };
                (version.build, version.title().to_string(), about)
            })
            .collect();
        move |_| {
            let row = |(build, title, about): &(BuildId, String, String)| {
                let (page, build) = (page.clone(), *build);
                let choose = move |_: &mut Window, cx: &mut App| {
                    page.update(cx, |page, cx| {
                        page.version = Some(build);
                        cx.notify();
                    });
                };
                MenuRow::new(title.clone(), choose).second(about.clone()).chosen(Some(build) == now).into()
            };
            rows.iter().map(row).collect()
        }
    }
}
