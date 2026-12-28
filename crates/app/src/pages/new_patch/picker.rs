//! The versions of the library whose files are on this PC, to pick one for a
//! side of a patch: folder by folder, with a field to search in.

use gpui_kit::assets::IconName;
use gpui_kit::component::IndexPath;
use gpui_kit::component::button::Button;
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::VersionInfo;

use super::{Folder, NewPatchPage, Source, Which};
use crate::flows::parts::muted;
use crate::pages::item::{date_line, files_here};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, icon};

enum Choice {
    Version(Source),
    /// A version information file, asked for in the system's dialog.
    List,
}

struct Entry {
    words: SharedString,
    value: SharedString,
    choice: Choice,
}

struct Section {
    /// The folder, or nothing for what stands apart from them.
    folder: Option<SharedString>,
    entries: Vec<Entry>,
}

impl Section {
    /// Positions of the entries that have every word of `query` in their own
    /// name or that of their folder.
    fn matching(&self, query: &str) -> Vec<usize> {
        let folder = self.folder.as_ref().map_or_else(String::new, |folder| folder.to_lowercase());
        let matches = |entry: &Entry| {
            let words = entry.words.to_lowercase();
            query.to_lowercase().split_whitespace().all(|word| folder.contains(word) || words.contains(word))
        };
        (0..self.entries.len()).filter(|&at| matches(&self.entries[at])).collect()
    }
}

/// What the search leaves: positions of sections, and of entries in each.
fn search(sections: &[Section], query: &str) -> Vec<(usize, Vec<usize>)> {
    let found = sections.iter().map(|section| section.matching(query)).enumerate();
    found.filter(|(_, entries)| !entries.is_empty()).collect()
}

/// Whether there is a version to pick at all.
pub fn has_versions(folders: &[Folder]) -> bool {
    folders.iter().any(|folder| folder.versions.iter().any(files_here))
}

/// `other` is what the other side has: its folder comes first, as both sides are
/// mostly versions of one, and it is not offered a second time.
fn sections(which: Which, folders: &[Folder], other: Option<&Source>) -> Vec<Section> {
    let near = |folder: &&Folder| matches!(other, Some(Source::Version { item, .. }) if *item == folder.id);
    let (first, rest): (Vec<_>, Vec<_>) = folders.iter().partition(near);
    let mut sections: Vec<_> = first
        .into_iter()
        .chain(rest)
        .map(|folder| {
            let entry = |version: &VersionInfo| {
                let source = Source::Version { item: folder.id, build: version.build };
                (files_here(version) && other != Some(&source)).then(|| Entry {
                    words: version.title().to_string().into(),
                    value: if version.is_current {
                        "Installed".into()
                    } else {
                        date_line(version, &folder.versions).into()
                    },
                    choice: Choice::Version(source),
                })
            };
            let entries = folder.versions.iter().filter_map(entry).collect();
            Section { folder: Some(folder.name.clone().into()), entries }
        })
        .filter(|section: &Section| !section.entries.is_empty())
        .collect();
    if which == Which::From {
        let file =
            Entry { words: "Version information file…".into(), value: SharedString::default(), choice: Choice::List };
        sections.push(Section { folder: None, entries: vec![file] });
    }
    sections
}

pub struct Versions {
    page: WeakEntity<NewPatchPage>,
    which: Which,
    sections: Vec<Section>,
    shown: Vec<(usize, Vec<usize>)>,
    selected: Option<IndexPath>,
}

impl Versions {
    fn section(&self, shown: usize) -> Option<&Section> {
        self.sections.get(self.shown.get(shown)?.0)
    }

    fn entry(&self, at: IndexPath) -> Option<&Entry> {
        let (section, entries) = self.shown.get(at.section)?;
        self.sections.get(*section)?.entries.get(*entries.get(at.row)?)
    }
}

impl ListDelegate for Versions {
    type Item = ListItem;

    fn perform_search(&mut self, query: &str, _: &mut Window, _: &mut Context<ListState<Self>>) -> Task<()> {
        self.shown = search(&self.sections, query);
        Task::ready(())
    }

    fn sections_count(&self, _: &App) -> usize {
        self.shown.len()
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        self.shown.get(section).map_or(0, |(_, entries)| entries.len())
    }

    fn item_accessibility_label(&self, at: IndexPath, _: &App) -> Option<SharedString> {
        let folder = self.section(at.section)?.folder.clone();
        let entry = self.entry(at)?;
        let parts = [folder.unwrap_or_default(), entry.words.clone(), entry.value.clone()];
        Some(parts.iter().filter(|part| !part.is_empty()).map(AsRef::as_ref).collect::<Vec<_>>().join(", ").into())
    }

    fn render_item(&mut self, at: IndexPath, _: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<ListItem> {
        let entry = self.entry(at)?;
        let row = div()
            .flex()
            .items_center()
            .gap(dp(12.0))
            .child(div().flex_1().min_w_0().truncate().text_body().child(entry.words.clone()))
            .child(div().flex_none().text_small().text_color(tokens(cx).fg_muted).child(entry.value.clone()));
        Some(ListItem::new(at).h(dp(32.0)).px(dp(8.0)).rounded(px(6.0)).child(row))
    }

    fn render_section_header(
        &mut self,
        section: usize,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<impl IntoElement> {
        let folder = self.section(section)?.folder.clone();
        let header = div().h(dp(28.0)).px(dp(8.0)).flex().items_center();
        Some(match folder {
            Some(name) => header.child(muted(name, cx).text_small().truncate()),
            // Apart from the folders by a line, unless it is all there is.
            None => header.when(section > 0, |header| header.child(div().h(px(1.0)).w_full().bg(tokens(cx).border))),
        })
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<ListState<Self>>) -> impl IntoElement {
        div().p(dp(12.0)).child(muted("Nothing with that name", cx))
    }

    fn set_selected_index(&mut self, at: Option<IndexPath>, _: &mut Window, _: &mut Context<ListState<Self>>) {
        self.selected = at;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(entry) = self.selected.and_then(|at| self.entry(at)) else { return };
        let (page, which) = (self.page.clone(), self.which);
        match &entry.choice {
            Choice::Version(source) => {
                let source = source.clone();
                let _ = page.update(cx, |page, cx| page.pick_version(which, source, window, cx));
            }
            Choice::List => {
                let _ = page.update(cx, |page, cx| page.browse(which, true, window, cx));
            }
        }
    }
}

/// The list that is open, and for which side.
pub struct Picker {
    which: Which,
    list: Entity<ListState<Versions>>,
}

impl NewPatchPage {
    /// The button beside *Choose folder*, and the versions under it. Without any
    /// version in the library only a file is left to pick, which needs no words.
    pub(super) fn version_button(&self, which: Which, has_versions: bool, cx: &mut Context<Self>) -> Popover {
        let (id, name) = match which {
            Which::From => ("patch-versions-from", "Choose the old version"),
            Which::To => ("patch-versions-to", "Choose the new version"),
        };
        let button = Button::new((id, 1usize)).sized();
        let button = match has_versions {
            true => button.label("Choose version").dropdown_caret(true).accessibility_label(name),
            false => {
                let name = "Use a version information file";
                let glyph = icon(IconName::ChevronDown, 16.0, tokens(cx).fg);
                button.child(glyph).accessibility_label(name).tooltip(name)
            }
        };
        let list = self.picker.as_ref().filter(|picker| picker.which == which).map(|picker| picker.list.clone());
        let page = cx.entity().downgrade();
        Popover::new(id)
            .trigger(button)
            .p_0()
            .w(dp(320.0))
            .open(list.is_some())
            .on_open_change(move |open, window, cx| {
                let _ = page.update(cx, |page, cx| page.show_versions(which, *open, window, cx));
            })
            .when_some(list, |popover, list| {
                popover.track_focus(&list.focus_handle(cx)).child(
                    List::new(&list).search_placeholder("Search your folders").h_auto().max_h(dp(320.0)).p(dp(4.0)),
                )
            })
    }

    fn show_versions(&mut self, which: Which, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = open.then(|| {
            let other = match which {
                Which::From => &self.to,
                Which::To => &self.from,
            };
            let folders = self.library.read(cx).ready().map_or(&[][..], Vec::as_slice);
            let sections = sections(which, folders, other.as_ref().map(|side| &side.source));
            let page = cx.weak_entity();
            let shown = search(&sections, "");
            let list = cx.new(|cx| {
                let versions = Versions { page, which, sections, shown, selected: None };
                let mut list = ListState::new(versions, window, cx).searchable(true);
                list.set_selected_index(Some(IndexPath::default()), window, cx);
                list
            });
            list.focus_handle(cx).focus(window, cx);
            Picker { which, list }
        });
        cx.notify();
    }

    fn pick_version(&mut self, which: Which, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.complete(which, &source, window, cx);
        self.set(which, source, window, cx);
        self.focus(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::super::folders;
    use super::{Choice, has_versions, search, sections};
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;
    use crate::pages::new_patch::{Source, Which};

    #[test]
    fn only_versions_that_are_on_this_pc_are_offered() {
        let folders = folders(&DemoBackend::manual(DemoState::Full)).expect("sample folders");
        assert!(has_versions(&folders));
        let to = sections(Which::To, &folders, None);
        let first: Vec<_> = to[0].entries.iter().map(|e| (e.words.as_ref(), e.value.as_ref())).collect();
        assert_eq!(first[0], ("V1.4.1", "Installed"));
        assert!(first.iter().all(|(words, _)| *words != "December Update"), "its files are elsewhere: {first:?}");
        // A version information file can only be the old side.
        assert!(to.iter().all(|section| section.folder.is_some()));
        let from = sections(Which::From, &folders, None);
        assert!(matches!(from.last().and_then(|last| last.entries.first()).map(|e| &e.choice), Some(Choice::List)));
    }

    #[test]
    fn a_search_finds_versions_by_their_name_and_their_folder() {
        let folders = folders(&DemoBackend::manual(DemoState::Full)).expect("sample folders");
        let to = sections(Which::To, &folders, None);
        assert_eq!(search(&to, "").len(), to.len());
        let found = |query| -> Vec<_> {
            let found = search(&to, query).into_iter();
            found.flat_map(|(at, entries)| entries.into_iter().map(move |entry| (at, entry))).collect()
        };
        assert_eq!(found("Meridian v1.4.0").len(), 1);
        assert!(found("meridian").len() > 1);
        assert!(found("meridian hollow").is_empty());
    }

    #[test]
    fn the_folder_of_the_other_side_comes_first_without_what_is_there_already() {
        let mut folders = folders(&DemoBackend::manual(DemoState::Full)).expect("sample folders");
        folders.reverse();
        let meridian = folders.last().expect("a folder");
        let build = meridian.versions.iter().find(|version| version.is_current).expect("an installed version").build;
        let from = Source::Version { item: meridian.id, build };
        let to = sections(Which::To, &folders, Some(&from));
        assert_eq!(to[0].folder.as_deref(), Some("Project Meridian"));
        assert!(!to[0].entries.is_empty());
        let mut entries = to.iter().flat_map(|section| &section.entries);
        assert!(!entries.any(|entry| matches!(&entry.choice, Choice::Version(source) if *source == from)));
    }

    #[test]
    fn an_empty_library_has_nothing_to_pick() {
        assert!(!has_versions(&[]));
        assert!(sections(Which::To, &[], None).is_empty());
    }
}
