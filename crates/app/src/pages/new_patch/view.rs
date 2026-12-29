//! The create page as it looks: the old version upper left, the new one lower
//! right, and the foot that says what the patch does and where it goes.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::*;
use udm_api::{PatchSummary, format};

use super::picker::{Open, Step};
use super::{NewPatchPage, Source, Stage, Which, options};
use crate::flows::on_page;
use crate::flows::parts::file_counts;
use crate::nav::{self, Place};
use crate::pages::item::{date_line, files_here};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::lines::version_name;
use crate::ui::folder::{FolderSurface, Piece, Pose};
use crate::ui::menu::{MenuItem, MenuRow, menu, menu_below};
use crate::ui::page::{Foot, PageFrame};
use crate::ui::room::Room;
use crate::ui::seam::SeamState;
use crate::ui::{ButtonExt as _, dot, icon, line_button, neutral_button, path_line, quiet_button};

/// What stands in a piece.
struct Words {
    glyph: IconName,
    name: SharedString,
    /// "This PC", or what was typed as the name of the new version.
    place: SharedString,
    /// Its date or its path.
    line: SharedString,
    /// Why it cannot be used, in the stead of that.
    problem: Option<SharedString>,
}

fn unknown() -> SharedString {
    "Unknown version".into()
}

impl NewPatchPage {
    /// What a side is called in a sentence, if there is a word for it. The new one
    /// is called what was typed for it, as whoever gets the patch will see it.
    pub(super) fn called(&self, which: Which, cx: &App) -> Option<SharedString> {
        if let (Which::New, Some(typed)) = (which, self.typed_name(cx)) {
            return Some(typed.into());
        }
        match &self.side(which)?.source {
            Source::Version { .. } => self.version_of(which, cx)?.1.title.clone().map(Into::into),
            Source::Folder(path) if self.is_library_folder(path, cx) => Some("what is installed now".into()),
            Source::Folder(path) => Some(super::file_title(path).into()),
            Source::List(path) => Some(stem(path).into()),
        }
    }

    /// The folder of a program as it is, of which no version was kept yet.
    fn is_library_folder(&self, path: &Path, cx: &App) -> bool {
        self.library.read(cx).ready().is_some_and(|folders| folders.iter().any(|folder| folder.path == path))
    }

    fn words(&self, which: Which, cx: &App) -> Words {
        let Some(side) = self.side(which) else {
            let place = match which {
                Which::Old => "A version or a folder on this PC, or a version file",
                Which::New => "A version or a folder on this PC",
            };
            let glyph = IconName::CircleQuestionMark;
            return Words { glyph, name: "Choose".into(), place: place.into(), line: "".into(), problem: None };
        };
        let problem = side.problem.clone();
        let words = match &side.source {
            Source::Folder(path) => Words {
                glyph: IconName::Folder,
                name: super::file_title(path).into(),
                place: match self.is_library_folder(path, cx) {
                    true => "What is installed now".into(),
                    false => "Another folder on this PC".into(),
                },
                line: path.display().to_string().into(),
                problem,
            },
            Source::List(path) => Words {
                glyph: IconName::FileText,
                name: stem(path).into(),
                place: "From a version file".into(),
                line: path.display().to_string().into(),
                problem,
            },
            Source::Version { .. } => {
                let version = self.version_of(which, cx);
                let name = version.and_then(|(_, version)| version.title.clone()).map_or_else(unknown, Into::into);
                let line = version.map(|(folder, version)| date_line(version, &folder.versions)).unwrap_or_default();
                let place = match version.is_none_or(|(_, version)| files_here(version)) {
                    true => "This PC",
                    false => "Not on this PC, and not needed",
                };
                Words { glyph: IconName::Computer, name, place: place.into(), line: line.into(), problem }
            }
        };
        match self.typed_name(cx).filter(|_| which == Which::New) {
            // The rest stays, as it says what was chosen.
            Some(typed) => Words { place: format!("Called “{typed}” in the patch").into(), ..words },
            None => words,
        }
    }

    fn piece(&self, which: Which, free: bool, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> Piece {
        let t = tokens(cx);
        let Words { glyph, name, place, line, problem } = self.words(which, cx);
        let (label, key) = match which {
            Which::Old => ("Old", "choose-old"),
            Which::New => ("New", "choose-new"),
        };
        let chosen = self.side(which).is_some();
        let ink = if which == Which::Old || !chosen { t.fg_muted } else { t.fg };
        let title = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(dp(14.0))
            .child(version_name(name.clone(), room).min_w_0().truncate().text_color(ink))
            .children(free.then(|| icon(IconName::ChevronDown, 12.0, t.fg_muted).flex_none()));
        let open = self.open.filter(|open| open.which == which);
        let page = cx.entity();
        let title = match free {
            true => {
                let now = open.unwrap_or(Open { which, step: Step::Choice });
                let (closing, choices) = (page.clone(), page.clone());
                let changed = move |open: bool, _: &mut Window, cx: &mut App| {
                    closing.update(cx, |page, cx| {
                        // The menu may have led to the next one already.
                        if open {
                            page.open = Some(now);
                        } else if page.open == Some(now) {
                            page.open = None;
                        }
                        cx.notify();
                    });
                };
                let id = SharedString::from(format!("{key}-{:?}", now.step));
                let entries = move |cx: &mut App| Self::choices(&choices, now, cx);
                menu_below(id, title, open.is_some(), changed, entries, window, cx).into_any_element()
            }
            false => title.into_any_element(),
        };
        let said: SharedString = match (&problem, line.is_empty()) {
            (Some(problem), _) => format!("{label}: {name}, {place}, {problem}").into(),
            (None, true) => format!("{label}: {name}, {place}").into(),
            (None, false) => format!("{label}: {name}, {place}, {line}").into(),
        };
        let place = div().child(place);
        // A name can be longer than the piece has room for.
        let place = if chosen { place.truncate() } else { place };
        let last = match problem {
            Some(problem) => div()
                .flex()
                .gap(dp(10.0))
                .child(div().h(dp(18.0)).flex().flex_none().items_center().child(dot(t.warning)))
                .child(div().min_w_0().child(problem)),
            None => div().child(path_line(("line", which as usize), line)),
        };
        let content = div()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .text_body()
            .child(div().text_color(t.fg_muted).child(label))
            .child(div().max_w_full().mt(dp(4.0)).child(title))
            .child(place.max_w_full().mt(dp(4.0)))
            .child(div().max_w_full().mt(dp(2.0)).text_support().text_color(t.fg_muted).child(last));
        let piece = Piece::new(content).tile(glyph);
        if !free {
            return piece;
        }
        let dropped = page.clone();
        piece
            .button(said, move |_, cx| {
                page.update(cx, |page, cx| {
                    page.open = Some(Open { which, step: Step::Choice });
                    cx.notify();
                });
            })
            .open(open.is_some())
            .on_drop(move |paths, window, cx| {
                let paths = paths.paths().to_vec();
                dropped.update(cx, |page, cx| page.take(Some(which), &paths, window, cx));
            })
    }

    /// The patch that was made, where its two sides stood.
    fn result(&self, patch: &PatchSummary, room: &Room, cx: &App) -> (Piece, Piece) {
        let t = tokens(cx);
        let block = |label: &'static str, name: SharedString, line: SharedString, last: Option<SharedString>| {
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .items_start()
                .text_body()
                .child(div().text_color(t.fg_muted).child(label))
                .child(div().max_w_full().mt(dp(4.0)).child(version_name(name, room).truncate()))
                .child(path_line(label, line).max_w_full().mt(dp(4.0)))
                .children(last.map(|last| {
                    let last = div().truncate().child(last);
                    div().max_w_full().mt(dp(2.0)).text_support().text_color(t.fg_muted).child(last)
                }))
        };
        let title = match (self.called(Which::Old, cx), self.called(Which::New, cx)) {
            (Some(old), Some(new)) => format!("{old} to {new}"),
            (None, Some(new)) => format!("To {new}"),
            _ => stem(&patch.path),
        };
        let folder = patch.path.parent().map(|folder| folder.display().to_string()).unwrap_or_default();
        let file = patch.path.file_name().map(|name| name.to_string_lossy().into_owned().into());
        let size = format::bytes(patch.patch_bytes).into();
        let full = format!("Instead of {}", format::bytes(patch.full_size)).into();
        (
            Piece::new(block("Patch file", title.into(), folder.into(), file)).tile(IconName::File),
            Piece::new(block("Size", size, full, None)).tile(IconName::Archive),
        )
    }

    /// What the patch does, or what is still missing for one.
    fn headline(&self, cx: &App) -> Foot {
        let usable = |which| self.side(which).is_some_and(|side| side.problem.is_none());
        if !usable(Which::Old) {
            return Foot::new("Choose the old version");
        }
        if !usable(Which::New) {
            return Foot::new("Choose the new version");
        }
        let old = self.called(Which::Old, cx).unwrap_or_else(|| "the old version".into());
        let new = self.called(Which::New, cx).unwrap_or_else(|| "the new version".into());
        if self.goes_back(cx) {
            return Foot::new(format!("Goes back from {old} to {new}"));
        }
        match &self.estimate {
            Some(estimate) if estimate.asking => Foot::new(""),
            Some(super::Estimate { found: Some(found), .. }) => Foot::about(
                "About ",
                format::bytes(found.estimated_bytes),
                format!(" instead of {}", format::bytes(found.full_size)),
            ),
            _ => Foot::new(format!("Turns {old} into {new}")),
        }
    }

    /// Where the patch goes, as a button that changes it.
    fn place_line(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let is_list = matches!(self.side(Which::Old), Some(side) if matches!(side.source, Source::List(_)));
        let numbered = self.saved_as.as_ref().is_some_and(|saved| saved.numbered);
        let to = match &self.saved_as {
            Some(saved) => saved.file.clone(),
            None => self.output_folder(cx),
        };
        let place = format!("in {}", to.display());
        let (strong, rest) = match (numbered, is_list) {
            (true, _) => ("That name is taken,", "so this one gets a number.".to_string()),
            (false, true) => ("A file to send back,", place),
            (false, false) => ("Stays on this PC,", place),
        };
        let trigger = line_button("patch-place", strong, &rest, cx);
        let page = cx.entity();
        let entries = move |cx: &mut App| Self::places(&page, cx);
        menu("patch-places", trigger, entries, window, cx).into_any_element()
    }

    /// The folders that a patch can go to.
    fn places(page: &Entity<Self>, cx: &App) -> Vec<MenuItem> {
        let this = page.read(cx);
        let now = this.saved_as.is_none().then(|| this.output_folder(cx));
        let mut rows: Vec<MenuItem> = Vec::new();
        let mut offered: Vec<PathBuf> = Vec::new();
        let last = this.last_folder(cx);
        let known = [
            (last.as_ref().map(|folder| folder.display().to_string()), last.clone()),
            (Some("Next to the folder".to_string()), this.beside_folder(cx)),
            (Some("Documents".to_string()), crate::app::documents(cx)),
        ];
        for (name, folder) in known {
            let (Some(name), Some(folder)) = (name, folder) else { continue };
            if offered.contains(&folder) {
                continue;
            }
            offered.push(folder.clone());
            let is_last = last.as_ref() == Some(&folder);
            let (page, into) = (page.clone(), folder.clone());
            let row = MenuRow::new(name, move |_, cx| page.update(cx, |page, cx| page.save_into(into.clone(), cx)));
            let row = if is_last { row.value("Last used") } else { row.second(folder.display().to_string()) };
            rows.push(row.glyph(IconName::Folder).chosen(now.as_ref() == Some(&folder)).into());
        }
        let page = page.clone();
        let choose = MenuRow::new("Choose place and name…", move |window, cx| {
            page.update(cx, |page, cx| page.change_output(window, cx));
        });
        rows.push(MenuItem::Line);
        rows.push(choose.glyph(IconName::FolderSearch).into());
        rows
    }

    fn form_foot(&self, window: &mut Window, cx: &mut Context<Self>) -> Foot {
        let page = cx.entity();
        let create = move |window: &mut Window, cx: &mut App| page.update(cx, |page, cx| page.create(window, cx));
        if let Some(failure) = &self.refused {
            return Foot::failure(failure, cx).main("Try again", !self.ready(), create, cx);
        }
        if let Some(failure) = self.library.read(cx).value().failure().filter(|_| self.is_empty()) {
            let library = self.library.clone();
            let again = move |_: &mut Window, cx: &mut App| library.update(cx, |library, cx| library.reload(cx));
            return Foot::failure(failure, cx).main("Try again", false, again, cx);
        }
        if self.identical() || self.was_identical {
            let foot = Foot::new("These are identical.").line("There is nothing to patch.", cx);
            return foot.main("Create patch", true, create, cx);
        }
        let ready = self.ready();
        let foot = self.headline(cx);
        let foot = match (self.cancelled, ready) {
            (true, _) => foot.line("Cancelled. Nothing was changed.", cx),
            (false, true) => foot.line_button(self.place_line(window, cx)),
            (false, false) => foot,
        };
        let foot = match self.offered(cx) {
            Some(_) => {
                let page = cx.entity();
                let offer = neutral_button("patch-offer", "Offer to a friend…")
                    .on_click(move |_, window, cx| page.update(cx, |page, cx| page.offer(window, cx)));
                foot.button(offer.off(!ready, &tokens(cx)))
            }
            None => foot,
        };
        foot.main("Create patch", !ready, create, cx)
    }

    fn done_foot(&self, patch: &PatchSummary, cx: &mut Context<Self>) -> Foot {
        let old = self.side(Which::Old).map(|side| &side.source);
        let line = match (old, self.estimate.as_ref().and_then(|estimate| estimate.found)) {
            (Some(Source::List(_)), _) => "Send it back. It opens in UDM.".to_string(),
            (_, Some(found)) => {
                let (changed, added, removed) = (found.changed_files, found.added_files, found.removed_files);
                file_counts(&[(changed, "changed"), (added, "added"), (removed, "removed")]).join(", ")
            }
            // Added, changed and removed ones together.
            (_, None) => format!("{} differ", format::plural(patch.changed_files, "file", "files")),
        };
        let mut foot = Foot::new("Patch created").line(line, cx);
        if let Some(Source::Folder(folder)) = old {
            let place = Place::ApplyPatch { file: Some(patch.path.clone()), folder: Some(folder.clone()) };
            foot = foot.button(
                neutral_button("patch-apply", "Apply it there…")
                    .on_click(move |_, window, cx| nav::go(place.clone(), window, cx)),
            );
        }
        let path = patch.path.clone();
        foot =
            foot.button(neutral_button("patch-show", "Show in folder").on_click(move |_, _, cx| cx.reveal_path(&path)));
        if let Some(friend) = self.likely_friend(cx) {
            let (page, who) = (cx.entity(), friend.who.clone());
            let label = format!("Offer to {}", friend.who.name);
            foot = foot.button(
                neutral_button("patch-offer-friend", label)
                    .on_click(move |_, window, cx| page.update(cx, |page, cx| page.offer_to(&who, window, cx))),
            );
        }
        foot.main("Done", false, nav::back, cx)
    }
}

/// The name of a file without its ending.
fn stem(path: &Path) -> String {
    path.file_stem().map_or_else(|| super::file_title(path), |name| name.to_string_lossy().into_owned())
}

impl Render for NewPatchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = Room::of(window).for_making();
        let stage = self.stage(cx);
        let free = matches!(stage, Stage::Form);
        let item = self.item();
        let title = item.and_then(|item| self.folder(item, cx)).map(|folder| folder.name.clone());
        let is_list = matches!(self.side(Which::Old), Some(side) if matches!(side.source, Source::List(_)));
        let (old, new) = match &stage {
            Stage::Done(patch) => self.result(patch, &room, cx),
            _ => (self.piece(Which::Old, free, &room, window, cx), self.piece(Which::New, free, &room, window, cx)),
        };
        let seam = match &stage {
            Stage::Form => SeamState::Rest,
            Stage::Starting => SeamState::Sewing(0.0),
            Stage::Working(job) => on_page::seam(job),
            Stage::Done(_) => SeamState::Done,
        };
        let foot = match &stage {
            Stage::Form => self.form_foot(window, cx),
            Stage::Starting => Foot::new("Creating the patch").line("Getting it ready", cx),
            Stage::Working(job) => on_page::foot("Creating the patch", job, cx),
            Stage::Done(patch) => self.done_foot(patch, cx),
        };
        let part = if matches!(stage, Stage::Done(_)) { "result" } else { "sides" };
        let apart = is_list && !matches!(stage, Stage::Done(_));
        let page = cx.entity();
        let options = free.then(|| {
            quiet_button("patch-options", Some(IconName::SlidersHorizontal), "Options…", cx)
                .on_click(move |_, window, cx| options::open(page.clone(), window, cx))
        });
        let frame = PageFrame::new("new-patch-page", title.clone().unwrap_or_else(|| "Create patch".into()), {
            move |room| {
                FolderSurface::new("folder", room)
                    .pose(Pose::Flat)
                    .seam(seam)
                    .apart(apart)
                    .work("Creating the patch")
                    .part(part)
                    .pieces(old, new)
            }
        })
        .making()
        .focus(&self.resting)
        .foot(foot);
        let frame = if title.is_some() { frame.second("Create patch") } else { frame };
        let frame = if free { frame.switcher(item) } else { frame };
        let frame = match options {
            Some(options) => frame.commands(options),
            None => frame,
        };
        div().id("new-patch-drops").size_full().child(frame).on_drop(cx.listener(
            |page, paths: &ExternalPaths, window, cx| {
                if page.take(None, paths.paths(), window, cx) {
                    cx.stop_propagation();
                }
            },
        ))
    }
}
