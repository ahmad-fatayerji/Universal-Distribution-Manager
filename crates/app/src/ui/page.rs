//! The frame of a page: the arrow, the name in the tab of the folder, what one
//! can do at the right of it, the folder itself and the foot below it.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::CollectionId;

use crate::nav;
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::FolderSurface;
use crate::ui::menu::{MenuItem, MenuRow, menu};
use crate::ui::room::{LIMIT, Room};
use crate::ui::{IconButton, icon};

#[allow(dead_code)] // For the pages that are built on the folder next.
/// What stands below the folder: a headline, one muted line, and the buttons,
/// the main one last.
pub struct Foot {
    headline: SharedString,
    line: Option<AnyElement>,
    buttons: Vec<AnyElement>,
}

#[allow(dead_code)] // For the pages that are built on the folder next.
impl Foot {
    pub fn new(headline: impl Into<SharedString>) -> Self {
        Self { headline: headline.into(), line: None, buttons: Vec::new() }
    }

    pub fn line(mut self, line: impl Into<SharedString>, cx: &App) -> Self {
        let line: SharedString = line.into();
        self.line = Some(
            div()
                .id("foot-line")
                .role(Role::Status)
                .aria_label(line.clone())
                .truncate()
                .text_support()
                .text_color(tokens(cx).fg_muted)
                .child(line)
                .test_support()
                .into_any_element(),
        );
        self
    }

    /// The line as something that can be changed, from
    /// [`crate::ui::line_button`].
    pub fn line_button(mut self, line: impl IntoElement) -> Self {
        self.line = Some(div().flex().child(line).into_any_element());
        self
    }

    pub fn button(mut self, button: impl IntoElement) -> Self {
        self.buttons.push(button.into_any_element());
        self
    }

    fn render(self, room: &Room) -> Div {
        let headline = self.headline;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(12.0))
            .h(dp(64.0))
            .pl(dp(room.text))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .mr(dp(room.gap))
                    .child(
                        div()
                            .id("foot-headline")
                            .role(Role::Heading)
                            .aria_level(2)
                            .aria_label(headline.clone())
                            .truncate()
                            .text_headline()
                            .child(headline)
                            .test_support(),
                    )
                    .children(self.line.map(|line| div().mt(dp(2.0)).child(line))),
            )
            .children(self.buttons)
    }
}

/// Which folder the name in the tab stands for, and what choosing another does.
#[derive(Clone, Copy)]
pub struct Switcher {
    pub current: Option<CollectionId>,
}

/// The folders in the order of the list in the tab: last opened first, then as
/// Home lists them.
pub fn folder_order(cx: &App) -> Vec<CollectionId> {
    let store = crate::app::store(cx);
    let store = store.read(cx);
    let library = store.library().ready().cloned().unwrap_or_default();
    let recent = store.recent();
    let place = |id| recent.iter().position(|&opened| opened == id).unwrap_or(usize::MAX);
    let mut items: Vec<&udm_api::LibraryItem> = library.iter().collect();
    items.sort_by_key(|item| (place(item.id), item.name.to_lowercase()));
    items.into_iter().map(|item| item.id).collect()
}

/// The folders, then *Add a folder…*.
fn folders(current: Option<CollectionId>, cx: &mut App) -> Vec<MenuItem> {
    let order = folder_order(cx);
    let store = crate::app::store(cx);
    let store = store.read(cx);
    let mut entries: Vec<MenuItem> = order
        .into_iter()
        .filter_map(|id| store.item(id))
        .map(|item| {
            let id = item.id;
            let version = item.version.as_ref().map(|v| v.title.clone().unwrap_or(udm_api::UNKNOWN_VERSION.into()));
            let row = MenuRow::new(item.name.clone(), move |window, cx| nav::switch_folder(id, window, cx))
                .glyph(IconName::Folder)
                .chosen(current == Some(id));
            match version {
                Some(version) => row.value(version),
                None => row,
            }
            .into()
        })
        .collect();
    entries.push(MenuItem::Line);
    let add = MenuRow::new("Add a folder…", |window, cx| {
        nav::open_dialog(nav::Dialog::AddFolder { path: None }, window, cx)
    });
    entries.push(add.glyph(IconName::Plus).value("Ctrl+D").into());
    entries
}

/// The arrow and the name, as they stand in the tab. `switcher` makes the name a
/// button that opens the list of folders.
pub fn tab_head(
    room: &Room,
    back: bool,
    title: impl Into<SharedString>,
    second: Option<SharedString>,
    switcher: Option<Switcher>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let t = tokens(cx);
    let title: SharedString = title.into();
    let heading = div()
        .id("page-title")
        .role(Role::Heading)
        .aria_level(1)
        .aria_label(title.clone())
        .min_w_0()
        .truncate()
        .text_page_title()
        .child(title.clone())
        .test_support();
    let second = second.map(|line| div().truncate().text_support().text_color(t.fg_muted).child(line));
    let name = match switcher {
        None => div().min_w_0().px(dp(10.0)).child(heading).children(second).into_any_element(),
        Some(Switcher { current }) => {
            let trigger = Button::new("folder-switch")
                .ghost()
                .h_auto()
                .py(dp(5.0))
                .px(dp(10.0))
                .rounded(px(10.0))
                .accessibility_label(format!("{title}, choose a folder"))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .max_w(dp(340.0))
                        .child(div().flex().items_center().max_w_full().gap(dp(10.0)).child(heading).child(icon(
                            IconName::ChevronDown,
                            12.0,
                            t.fg_muted,
                        )))
                        .children(second.map(|line| line.max_w_full())),
                );
            div()
                .min_w_0()
                .child(menu("folders", trigger, move |cx| folders(current, cx), window, cx))
                .into_any_element()
        }
    };
    let arrow = back.then(|| {
        IconButton::new("back", IconName::ArrowLeft, "Back")
            .tooltip("Back (Alt+Left)")
            .on_click(|_, window, cx| nav::back(window, cx))
    });
    let lead = dp(room.pad - 10.0);
    div()
        .flex()
        .items_center()
        .min_w_0()
        .pr(dp(20.0))
        .map(|head| match arrow {
            Some(arrow) => head.pl(lead).gap(dp(if room.narrow() { 12.0 } else { 28.0 })).child(arrow),
            None => head.pl(lead),
        })
        .child(name)
}

#[allow(dead_code)] // For the pages that are built on the folder next.
/// A page: tab, folder, and what is below it.
#[derive(IntoElement)]
pub struct PageFrame {
    id: ElementId,
    title: SharedString,
    second: Option<SharedString>,
    switcher: Option<Switcher>,
    commands: Option<AnyElement>,
    surface: Box<dyn FnOnce(Room) -> FolderSurface>,
    below: Option<AnyElement>,
    foot: Option<Foot>,
    making: bool,
}

#[allow(dead_code)] // For the pages that are built on the folder next.
impl PageFrame {
    /// `surface` is the folder without its tab, which the frame adds.
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        surface: impl FnOnce(Room) -> FolderSurface + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            second: None,
            switcher: None,
            commands: None,
            surface: Box::new(surface),
            below: None,
            foot: None,
            making: false,
        }
    }

    pub fn second(mut self, line: impl Into<SharedString>) -> Self {
        self.second = Some(line.into());
        self
    }

    pub fn switcher(mut self, current: Option<CollectionId>) -> Self {
        self.switcher = Some(Switcher { current });
        self
    }

    pub fn commands(mut self, commands: impl IntoElement) -> Self {
        self.commands = Some(commands.into_any_element());
        self
    }

    /// Below the folder and above the foot, e.g. a list. It takes what the
    /// folder leaves.
    pub fn below(mut self, below: impl IntoElement) -> Self {
        self.below = Some(below.into_any_element());
        self
    }

    pub fn foot(mut self, foot: Foot) -> Self {
        self.foot = Some(foot);
        self
    }

    /// A create, send or apply page, whose folder may be higher.
    pub fn making(mut self) -> Self {
        self.making = true;
        self
    }
}

impl RenderOnce for PageFrame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let room = Room::of(window);
        let head = tab_head(&room, true, self.title, self.second, self.switcher, window, cx);
        let surface = (self.surface)(room).tab(head);
        let surface = match self.commands {
            Some(commands) => surface.commands(commands),
            None => surface,
        };
        let least = if room.tight() { 216.0 } else { 260.0 };
        let most = room.folder_limit(self.making) + room.tab_row();
        div().id(self.id).size_full().flex().justify_center().child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .h_full()
                .max_w(dp(LIMIT + 2.0 * room.edge))
                .px(dp(room.edge))
                .pt(dp(room.top()))
                .pb(dp(room.edge))
                .child(div().flex_1().min_h(dp(least + room.tab_row())).max_h(dp(most)).child(surface))
                .children(self.below.map(|below| div().flex_1().min_h_0().mt(dp(room.gap)).child(below)))
                .children(self.foot.map(|foot| foot.render(&room).mt(dp(room.gap))))
                .when(room.step == crate::ui::room::Step::Small, |page| page.min_h(dp(520.0))),
        )
    }
}
