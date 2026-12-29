//! The apply page as it looks.

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ErrorKind, Failure, JobInfo, UpdatePreview, UpdateSource, format};

use super::{ApplyPatchPage, Known, Patch, Signer, Stage};
use crate::flows::change::model::{self, Choices, can_choose_history, issue, issue_line, nothing_to_do};
use crate::flows::on_page;
use crate::flows::parts::join_names;
use crate::nav::{self, Dialog};
use crate::theme::{dp, tokens};
use crate::ui::folder::lines::version_name;
use crate::ui::folder::{FolderSurface, Lines, Piece};
use crate::ui::menu::{MenuItem, MenuRow, menu, menu_below};
use crate::ui::page::{Foot, PageFrame};
use crate::ui::room::{Room, Step};
use crate::ui::seam::SeamState;
use crate::ui::{dot, icon, line_button, neutral_button, path_line, quiet_button};

/// Goes with every patch that nobody known has signed.
const TRUST: &str = "Apply only patches you trust. Nothing in it is ever run.";

fn stem(path: &std::path::Path) -> SharedString {
    path.file_stem()
        .or_else(|| path.file_name())
        .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
        .into()
}

/// The line above says what, where all of it would not fit.
fn drop_words(all: &'static str, room: &Room) -> SharedString {
    if room.step == Step::Small { "Drop it here".into() } else { all.into() }
}

impl ApplyPatchPage {
    /// What the chosen folder is called.
    fn folder_name(&self) -> Option<SharedString> {
        let path = self.folder.as_ref()?;
        Some(self.known().map_or_else(
            || {
                path.file_name().map_or_else(
                    || path.display().to_string().into(),
                    |name| name.to_string_lossy().into_owned().into(),
                )
            },
            |folder| folder.name.clone(),
        ))
    }

    fn folder_piece(&self, free: bool, room: &Room, window: &mut Window, cx: &mut Context<Self>) -> Piece {
        let t = tokens(cx);
        let page = cx.entity();
        let name = self.folder_name();
        let shown =
            version_name(name.clone().unwrap_or_else(|| drop_words("Drop a folder here", room)), room).truncate();
        let shown = shown.when(name.is_none(), |shown| shown.text_color(t.fg_muted));
        let title = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(dp(14.0))
            .child(shown.min_w_0())
            .children(free.then(|| icon(IconName::ChevronDown, 12.0, t.fg_muted).flex_none()));
        let title = match free {
            true => {
                let (closing, choices) = (page.clone(), page.clone());
                let changed = move |open: bool, _: &mut Window, cx: &mut App| {
                    closing.update(cx, |page, cx| {
                        page.open = open;
                        cx.notify();
                    });
                };
                let entries = move |cx: &mut App| Self::folders(&choices, cx);
                menu_below("apply-folders", title, self.open, changed, entries, window, cx).into_any_element()
            }
            false => title.into_any_element(),
        };
        let path = self.folder.as_ref().map(|path| path.display().to_string());
        let line = path.clone().unwrap_or_else(|| "or choose one".into());
        let lines = Lines::new("Folder", title).date(path_line("apply-place", line.clone()));
        let piece = Piece::lines(lines).hollow(self.folder.is_none());
        if !free {
            return piece;
        }
        let (dropped, opened) = (page.clone(), page);
        let said = match &name {
            Some(name) => format!("Folder: {name}, {line}"),
            None => "Choose folder".into(),
        };
        piece
            .button(said, move |_, cx| {
                opened.update(cx, |page, cx| {
                    page.open = true;
                    cx.notify();
                });
            })
            .open(self.open)
            .on_drop(move |paths, window, cx| {
                let paths = paths.paths().to_vec();
                dropped.update(cx, |page, cx| page.take(true, &paths, window, cx));
            })
    }

    /// The folders in UDM, those that the patch fits first.
    fn folders(page: &Entity<Self>, cx: &App) -> Vec<MenuItem> {
        let this = page.read(cx);
        let known: Vec<Known> = match this.opened() {
            Some(opened) => opened.library.clone(),
            None => {
                let store = crate::app::store(cx);
                let items = store.read(cx).library().ready().cloned().unwrap_or_default();
                let known = |item: &udm_api::LibraryItem| Known {
                    name: item.name.clone().into(),
                    path: item.path.clone(),
                    version: item.version.as_ref().and_then(|version| version.title.clone()).map(Into::into),
                    fits: false,
                };
                items.iter().map(known).collect()
            }
        };
        let mut items: Vec<MenuItem> = Vec::new();
        for folder in known {
            let (page, path) = (page.clone(), folder.path.clone());
            let row = MenuRow::new(folder.name, move |window, cx| {
                page.update(cx, |page, cx| page.choose_folder(path.clone(), window, cx));
            });
            let row = row.second(folder.version.unwrap_or_else(|| "Unknown version".into()));
            let row = if folder.fits { row.value("Fits") } else { row };
            items.push(row.chosen(this.folder.as_ref() == Some(&folder.path)).into());
        }
        if !items.is_empty() {
            items.push(MenuItem::Line);
        }
        let page = page.clone();
        let other = MenuRow::new("Another folder…", move |window, cx| {
            page.update(cx, |page, cx| page.browse_folder(window, cx));
        });
        items.push(other.glyph(IconName::Folder).into());
        items
    }

    fn patch_piece(&self, free: bool, room: &Room, cx: &mut Context<Self>) -> Piece {
        let t = tokens(cx);
        let page = cx.entity();
        let (name, place) = match (&self.patch, &self.file) {
            (Patch::Opened(opened), Some(file)) => {
                let title = opened.info.label.clone().map(SharedString::from);
                let name = match (&opened.from, title) {
                    (Some(from), Some(to)) => format!("{from} to {to}").into(),
                    (None, Some(to)) => to,
                    // The name of the file says more than "Unknown version".
                    (_, None) => stem(file),
                };
                let size = format::bytes(opened.info.patch_bytes);
                let folder = file.parent().filter(|folder| !folder.as_os_str().is_empty());
                let place = folder.map_or(size.clone(), |folder| format!("{size}, in {}", folder.display()));
                (Some(name), place)
            }
            (Patch::Reading, Some(file)) => (Some(stem(file)), "Reading".into()),
            (_, Some(file)) => (Some(stem(file)), file.display().to_string()),
            _ => (None, "or choose one".into()),
        };
        let signed = self.opened().map(|opened| match &opened.signer {
            Signer::Known(name) => (format!("Signed by {name}"), false),
            Signer::Stranger => ("Signed by someone you don't know.".into(), true),
            Signer::Nobody => ("Nobody has signed this patch.".into(), true),
        });
        let said = match (&name, &signed) {
            (None, _) => "Choose patch".to_string(),
            (Some(name), None) => format!("Patch: {name}, {place}"),
            (Some(name), Some((signed, false))) => format!("Patch: {name}, {place}, {signed}"),
            (Some(name), Some((signed, true))) => format!("Patch: {name}, {place}, {signed} {TRUST}"),
        };
        let shown =
            version_name(name.clone().unwrap_or_else(|| drop_words("Drop a patch here", room)), room).truncate();
        let shown = shown.when(name.is_none(), |shown| shown.text_color(t.fg_muted));
        let signed = signed.map(|(words, doubtful)| {
            let line = div().flex().gap(dp(10.0));
            match doubtful {
                false => line.child(words),
                true => line
                    .child(div().h(dp(22.0)).flex().flex_none().items_center().child(dot(t.warning)))
                    .child(div().min_w_0().child(div().text_color(t.fg).child(words)).child(TRUST)),
            }
        });
        // What whoever made it says is new, before it is applied.
        let news = self.opened().and_then(|opened| news_line(&opened.info.notes));
        let said = news.iter().fold(said, |said, news| format!("{said}, {news}"));
        let news = news.map(|news| div().line_clamp(3).child(news));
        let below = div().flex().flex_col().gap(dp(10.0)).child(path_line("patch-place", place)).children(signed);
        let below = below.children(news);
        let piece = Piece::lines(Lines::new("Patch", shown).date(below)).hollow(name.is_none());
        if !free {
            return piece;
        }
        let dropped = page.clone();
        piece.button(said, move |window, cx| page.update(cx, |page, cx| page.browse_patch(window, cx))).on_drop(
            move |paths, window, cx| {
                let paths = paths.paths().to_vec();
                dropped.update(cx, |page, cx| page.take(true, &paths, window, cx));
            },
        )
    }

    /// Whether the version from before stays, as something that can be changed.
    fn keep_line(
        &self,
        preview: &UpdatePreview,
        choices: Choices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let from = preview.from.as_ref().and_then(|from| from.title.as_deref()).unwrap_or("The version there now");
        let (strong, rest) = match choices.keep_previous {
            true => (format!("{from} stays on this PC,"), "so you can go back"),
            false => (format!("{from} will be gone"), "from this PC"),
        };
        let trigger = line_button("apply-keep", &strong, rest, cx);
        let page = cx.entity();
        let kept = preview.disk.kept_history;
        let (keeps, from) = (choices.keep_previous, from.to_string());
        let entries = move |_: &mut App| {
            let row = |name: String, keep: bool| {
                let page = page.clone();
                MenuRow::new(name, move |_, cx| page.update(cx, |page, cx| page.keep(keep, cx))).chosen(keeps == keep)
            };
            let keep = row(format!("Keep {from}"), true);
            let keep = if kept > 0 { keep.value(format::bytes(kept)) } else { keep };
            vec![keep.into(), row(format!("Do not keep {from}"), false).into()]
        };
        menu("apply-keep-menu", trigger, entries, window, cx).into_any_element()
    }

    fn ready_foot(
        &self,
        preview: &UpdatePreview,
        choices: Choices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Foot {
        let page = cx.entity();
        let act = move |act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let page = page.clone();
            move |window: &mut Window, cx: &mut App| page.update(cx, |page, cx| act(page, window, cx))
        };
        let apply = act(|page, window, cx| page.install(window, cx));
        if nothing_to_do(preview) {
            let to = preview.to.title.as_deref().unwrap_or("this version");
            let foot = Foot::new(format!("{} has {to} already", preview.item_name)).line("There is nothing to do.", cx);
            return foot.main("Apply patch", true, apply, cx);
        }
        let details = act(|page, window, cx| page.decide(true, window, cx));
        let details =
            quiet_button("apply-details", None, "Details", cx).on_click(move |_, window, cx| details(window, cx));
        let foot = Foot::new(model::becomes_line(preview)).aside(details);
        if let Some(issue) = issue(preview, choices) {
            let decide = act(|page, window, cx| page.decide(false, window, cx));
            return foot.warning(issue_line(preview, issue, choices), cx).main("Apply patch…", false, decide, cx);
        }
        let starting = self.change.as_ref().is_some_and(|change| change.read(cx).is_starting());
        let foot = match self.ended {
            Some(ended) => foot.line(ended, cx),
            None if can_choose_history(preview) => foot.line_button(self.keep_line(preview, choices, window, cx)),
            None => foot,
        };
        foot.main("Apply patch", starting, apply, cx)
    }

    /// Why there is nothing to compare yet.
    fn choosing_foot(&self, cx: &mut Context<Self>) -> Foot {
        let page = cx.entity();
        let nothing = |_: &mut Window, _: &mut App| {};
        match (&self.patch, &self.folder) {
            (Patch::None, _) => Foot::new("Choose a patch").main("Apply patch", true, nothing, cx),
            (Patch::Reading, _) => {
                Foot::new("Reading the patch").line("Nothing is changed.", cx).main("Apply patch", true, nothing, cx)
            }
            (Patch::Failed(failure), _) => {
                let other = move |window: &mut Window, cx: &mut App| {
                    page.update(cx, |page, cx| page.browse_patch(window, cx));
                };
                Foot::failure(failure, cx).main("Open another file…", false, other, cx)
            }
            (Patch::Opened(opened), _) => {
                let foot = match opened.fitting().count() {
                    0 => Foot::new("It fits none of your folders").line("Choose the folder it was made for.", cx),
                    _ => Foot::new("It fits more than one folder").line("Choose one of them.", cx),
                };
                let choose = move |_: &mut Window, cx: &mut App| {
                    page.update(cx, |page, cx| {
                        page.open = true;
                        cx.notify();
                    });
                };
                foot.main("Choose folder…", false, choose, cx)
            }
        }
    }

    fn failed_foot(&self, failure: &Failure, cx: &mut Context<Self>) -> Foot {
        let page = cx.entity();
        let again = move |window: &mut Window, cx: &mut App| {
            page.update(cx, |page, cx| page.compare_again(window, cx));
        };
        if failure.kind == ErrorKind::IncompatibleBase {
            let wanted = self.opened().and_then(|opened| opened.from.clone());
            let made = match wanted {
                Some(from) => format!("It is made for {from}."),
                None => "It is made for another version.".into(),
            };
            let has = self.known().and_then(|folder| Some((folder.name.clone(), folder.version.clone()?)));
            let line = has.map_or(made.clone(), |(name, version)| format!("{made} {name} has {version}."));
            return Foot::new("This patch does not fit").line(line, cx).main("Apply patch", true, again, cx);
        }
        // Without a way on the button would only fail again.
        Foot::failure(failure, cx).main("Try again", !failure.can_retry, again, cx)
    }

    fn done_foot(&self, job: &JobInfo, cx: &mut Context<Self>) -> Foot {
        let Some(work) = &self.work else { return Foot::new("Done").main("Done", false, nav::back, cx) };
        let preview = &work.preview;
        let before = preview.from.as_ref();
        let title = before.and_then(|from| from.title.as_deref()).unwrap_or("The version from before");
        let kept = work.kept.then(|| format!("{title} stays on this PC."));
        let switched_off = (!preview.dropped_packages.is_empty()).then(|| {
            let is = if preview.dropped_packages.len() == 1 { "is" } else { "are" };
            format!("{} {is} switched off, but still stored.", join_names(&preview.dropped_packages))
        });
        let line = kept.into_iter().chain(switched_off).collect::<Vec<_>>().join(" ");
        let foot = Foot::new(model::done_title(preview));
        let foot = if line.is_empty() { foot } else { foot.line(line, cx) };
        let foot = match (job.collection, before) {
            (Some(item), Some(from)) if work.kept => {
                let source = UpdateSource::Version { item, build: from.build };
                foot.button(neutral_button("apply-back", format!("Go back to {title}")).on_click(
                    move |_, window, cx| {
                        // The work is shown by the page of the folder.
                        nav::open_folder(item, window, cx);
                        nav::open_dialog(Dialog::Preview(source.clone()), window, cx);
                    },
                ))
            }
            _ => foot,
        };
        let item = job.collection;
        let done = move |window: &mut Window, cx: &mut App| match item {
            Some(item) => nav::open_folder(item, window, cx),
            // It is not in UDM, so there is no page about it.
            None => nav::back(window, cx),
        };
        foot.main("Done", false, done, cx)
    }
}

impl Render for ApplyPatchPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = Room::of(window);
        let stage = self.stage(cx);
        let free = !matches!(stage, Stage::Working(_) | Stage::Done(_));
        let folder = self.folder_piece(free, &room, window, cx);
        let patch = self.patch_piece(free, &room, cx);
        let seam = match &stage {
            Stage::Working(job) => on_page::seam(job),
            Stage::Done(_) => SeamState::Done,
            _ => SeamState::Rest,
        };
        let nothing = |_: &mut Window, _: &mut App| {};
        let foot = match &stage {
            Stage::Choosing => self.choosing_foot(cx),
            Stage::Comparing => {
                Foot::new("Comparing").line("Your files are only read.", cx).main("Apply patch", true, nothing, cx)
            }
            Stage::Failed(failure) => self.failed_foot(failure, cx),
            Stage::Ready(preview, choices) => self.ready_foot(preview, *choices, window, cx),
            Stage::Working(job) => on_page::foot("Applying the patch", job, cx),
            Stage::Done(job) => self.done_foot(job, cx),
        };
        let page = cx.entity();
        let other = free.then(|| {
            quiet_button("apply-other", Some(IconName::FolderSearch), "Open another file…", cx)
                .on_click(move |_, window, cx| page.update(cx, |page, cx| page.browse_patch(window, cx)))
        });
        let frame = PageFrame::new("apply-patch-page", "Apply a patch", move |room| {
            FolderSurface::new("folder", room).seam(seam).work("Applying the patch").part("apply").pieces(folder, patch)
        })
        .tall()
        .focus(&self.resting)
        .foot(foot);
        let frame = match other.filter(|_| self.file.is_some()) {
            Some(other) => frame.commands(other),
            None => frame,
        };
        div().id("apply-patch-drops").size_full().child(frame).on_drop(cx.listener(
            |page, paths: &ExternalPaths, window, cx| {
                if page.take(false, paths.paths(), window, cx) {
                    cx.stop_propagation();
                }
            },
        ))
    }
}

/// As much of the notes as three lines hold. Details has all of them.
const NEWS: usize = 240;

/// "What's new: Snow on every map.", in one paragraph.
fn news_line(notes: &str) -> Option<String> {
    let words = notes.split_whitespace().take(NEWS).collect::<Vec<_>>().join(" ");
    let end = words.char_indices().nth(NEWS).map(|(end, _)| end);
    let shown = end.map_or_else(|| words.clone(), |end| format!("{}\u{2026}", words[..end].trim_end()));
    (!shown.is_empty()).then(|| format!("What\u{2019}s new: {shown}"))
}

#[cfg(test)]
mod tests {
    use super::{NEWS, news_line};

    #[test]
    fn long_notes_are_one_short_paragraph() {
        assert_eq!(news_line(" \n "), None);
        assert_eq!(news_line("Snow.\r\n\r\n- Fixes").as_deref(), Some("What’s new: Snow. - Fixes"));
        let long = news_line(&"é".repeat(20_000)).expect("said");
        assert_eq!(long.chars().count(), "What’s new: ".chars().count() + NEWS + 1);
        assert!(news_line(&"a \n".repeat(20_000)).expect("said").chars().count() < 2 * NEWS + 20);
    }
}
