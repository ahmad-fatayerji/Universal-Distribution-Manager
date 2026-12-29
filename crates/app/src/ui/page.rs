//! The frame of a page: the arrow, the name in the tab of the folder, what one
//! can do at the right of it, the folder itself and the foot below it.

use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{CollectionId, Failure};

use crate::motion;
use crate::nav;
use crate::theme::{TITLE_BAR, TextRole as _, dp, tokens};
use crate::ui::folder::{FolderSurface, travel};
use crate::ui::menu::{MenuItem, MenuRow, menu};
use crate::ui::room::{LIMIT, Room, Step};
use crate::ui::{
    ButtonExt as _, IconButton, advice, big, dot, failure_dialog, icon, main_button, path_line, quiet_button,
};

type Act = Rc<dyn Fn(&mut Window, &mut App)>;

/// What stands below the folder: a headline, one muted line, and the buttons,
/// the main one last.
pub struct Foot {
    /// Before, the words that count, and after: only those in the middle are strong.
    headline: [SharedString; 3],
    /// It says that something went wrong.
    failed: bool,
    line: Option<AnyElement>,
    /// Quiet ones, left of the others.
    aside: Vec<AnyElement>,
    buttons: Vec<Button>,
    /// What `Enter` does where no control has the focus.
    main: Option<Act>,
}

impl Foot {
    pub fn new(headline: impl Into<SharedString>) -> Self {
        Self::about("", headline, "")
    }

    /// "About **1.4 GB** instead of 48 GB": what counts stands out.
    pub fn about(
        before: impl Into<SharedString>,
        strong: impl Into<SharedString>,
        after: impl Into<SharedString>,
    ) -> Self {
        Self {
            headline: [before.into(), strong.into(), after.into()],
            failed: false,
            line: None,
            aside: Vec::new(),
            buttons: Vec::new(),
            main: None,
        }
    }

    /// What went wrong and what to do about it, with the technical words behind
    /// *Details*.
    pub fn failure(failure: &Failure, cx: &App) -> Self {
        let mut foot = Self::new(failure.title.clone()).line(advice(failure), cx);
        foot.failed = true;
        let shown = failure.clone();
        foot.aside(
            quiet_button("failure-details", None, "Details", cx)
                .on_click(move |_, window, cx| failure_dialog(shown.clone(), window, cx)),
        )
    }

    pub fn line(self, line: impl Into<SharedString>, cx: &App) -> Self {
        self.said(line.into(), None, cx)
    }

    /// The line as the reason why it does not go on by itself, with a dot.
    pub fn warning(self, line: impl Into<SharedString>, cx: &App) -> Self {
        self.said(line.into(), Some(tokens(cx).warning), cx)
    }

    fn said(mut self, line: SharedString, mark: Option<Hsla>, cx: &App) -> Self {
        let words = div().min_w_0().line_clamp(2).text_ellipsis().child(line.clone());
        self.line = Some(
            div()
                .id("foot-line")
                .role(Role::Status)
                .aria_label(line)
                .flex()
                .gap(dp(10.0))
                .text_support()
                .text_color(tokens(cx).fg_muted)
                .children(mark.map(|color| div().h(dp(18.0)).flex().flex_none().items_center().child(dot(color))))
                .child(words)
                .test_support()
                .into_any_element(),
        );
        self
    }

    /// The line as something that can be changed, from
    /// [`crate::ui::line_button`].
    pub fn line_button(mut self, line: impl IntoElement) -> Self {
        // Its words begin on the text line, not its fill.
        self.line = Some(div().flex().min_w_0().ml(dp(-4.0)).child(line).into_any_element());
        self
    }

    /// A quiet button left of the others, such as *Details*.
    pub fn aside(mut self, button: impl IntoElement) -> Self {
        self.aside.push(button.into_any_element());
        self
    }

    /// A button beside the main one, or in its stead one that `Enter` must not
    /// press because files could be lost.
    pub fn button(mut self, button: Button) -> Self {
        self.buttons.push(button);
        self
    }

    /// The main button, which comes last. `Enter` presses it as well, once the
    /// page has [`PageFrame::focus`]. While it is `off` a sentence says why.
    pub fn main(
        mut self,
        label: impl Into<SharedString>,
        off: bool,
        act: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Self {
        let act: Act = Rc::new(act);
        self.main = (!off).then(|| act.clone());
        let button = main_button("foot-main", label).main_off(off, &tokens(cx));
        self.button(button.on_click(move |_, window, cx| act(window, cx)))
    }

    fn render(self, room: &Room, cx: &App) -> Div {
        let t = tokens(cx);
        let small = room.step == Step::Small;
        let [before, strong, after] = self.headline;
        let whole: SharedString = format!("{before}{strong}{after}").into();
        let quiet = HighlightStyle {
            color: Some(t.fg_muted),
            font_weight: Some(FontWeight::NORMAL),
            ..HighlightStyle::default()
        };
        let muted = [0..before.len(), before.len() + strong.len()..whole.len()];
        let muted = muted.into_iter().filter(|range| !range.is_empty()).map(move |range| (range, quiet));
        let headline = div()
            .id("foot-headline")
            .role(Role::Heading)
            .aria_level(2)
            .aria_label(whole.clone())
            .min_w_0()
            .truncate()
            // Beside two buttons there is not much left in a narrow window.
            .map(|words| if room.narrow() { words.text_page_title() } else { words.text_headline() })
            .child(StyledText::new(whole).with_highlights(muted.collect::<Vec<_>>()))
            .test_support();
        let failed = self.failed.then(|| icon(IconName::CircleAlert, 20.0, t.danger).flex_none());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(12.0))
            .h(dp(foot_height(room)))
            .pl(dp(room.text))
            .when(small, |foot| foot.flex_wrap().content_start())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    // The buttons go below the words where both have no room.
                    .map(|words| if small { words.flex_basis(relative(1.0)) } else { words.mr(dp(12.0)) })
                    .child(div().flex().items_center().gap(dp(12.0)).children(failed).child(headline))
                    .children(self.line.map(|line| div().min_w_0().mt(dp(2.0)).child(line))),
            )
            .children(self.aside)
            .children(self.buttons.into_iter().map(|button| {
                let button = big(button);
                if room.narrow() { button.px(dp(18.0)).min_w(dp(104.0)) } else { button.min_w(dp(148.0)) }
            }))
    }
}

/// The height of the foot. With very little room the buttons have a line of their
/// own.
fn foot_height(room: &Room) -> f32 {
    if room.step == Step::Small { 116.0 } else { 64.0 }
}

/// The square of the arrow.
const ARROW: f32 = 36.0;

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
    let (heading, around) = travel::tab_name(heading, title.clone(), window, cx);
    let second = second
        .map(|line| path_line("second-line", line).max_w_full().text_support().text_color(t.fg_muted).opacity(around));
    let name = match switcher {
        None => div().min_w_0().px(dp(10.0)).child(heading).children(second).into_any_element(),
        Some(Switcher { current }) => {
            let trigger = Button::new("folder-switch")
                .ghost()
                .h_auto()
                .py(dp(5.0))
                .px(dp(10.0))
                .rounded(px(10.0))
                // Or a long path keeps the button wide, and it is cut at both ends.
                .min_w_0()
                .max_w_full()
                .accessibility_label(format!("{title}, choose a folder"))
                .child(
                    div()
                        .min_w_0()
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .items_start()
                        .max_w(dp(340.0))
                        .child(div().flex().items_center().max_w_full().gap(dp(10.0)).child(heading).child(icon(
                            IconName::ChevronDown,
                            12.0,
                            t.fg_muted.opacity(around),
                        )))
                        .children(second),
                );
            div()
                .min_w_0()
                .child(menu("folders", trigger, move |cx| folders(current, cx), window, cx))
                .into_any_element()
        }
    };
    let arrow = back.then(|| {
        let arrow = IconButton::new("back", IconName::ArrowLeft, "Back")
            .tooltip("Back (Alt+Left)")
            .leads()
            .on_click(|_, window, cx| nav::back(window, cx));
        div().flex_none().opacity(around).child(arrow)
    });
    // The name stands on the text line, with 10 of its own around it.
    let lead = dp(room.arrow);
    let between = dp(room.text - 10.0 - room.arrow - ARROW);
    div()
        .flex()
        .items_center()
        .min_w_0()
        .pr(dp(20.0))
        .map(|head| match arrow {
            Some(arrow) => head.pl(lead).gap(between).child(arrow),
            None => head.pl(lead),
        })
        .child(name)
}

/// A page: tab, folder, and what is below it.
#[derive(IntoElement)]
pub struct PageFrame {
    id: ElementId,
    title: SharedString,
    second: Option<SharedString>,
    switcher: Option<Switcher>,
    commands: Option<AnyElement>,
    surface: Box<dyn FnOnce(Room) -> FolderSurface>,
    below: Option<(AnyElement, f32)>,
    foot: Option<Foot>,
    focus: Option<FocusHandle>,
    field: Option<AnyElement>,
    kind: Kind,
}

/// What the measures of a page follow from.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Folder,
    Making,
    Tall,
}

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
            focus: None,
            field: None,
            kind: Kind::Folder,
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

    /// Below the folder and above the foot, e.g. a list, and how high it would like
    /// to be. The folder takes what that leaves, but is never lower than it has to be.
    pub fn below(mut self, below: impl IntoElement, height: f32) -> Self {
        self.below = Some((below.into_any_element(), height));
        self
    }

    pub fn foot(mut self, foot: Foot) -> Self {
        self.foot = Some(foot);
        self
    }

    /// What has the focus while nothing on the page has it.
    pub fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Stands in the tab in place of the name while that is being changed.
    pub fn name_field(mut self, field: impl IntoElement) -> Self {
        self.field = Some(field.into_any_element());
        self
    }

    /// The create page: larger tiles, and a higher folder.
    pub fn making(mut self) -> Self {
        self.kind = Kind::Making;
        self
    }

    /// The offer and apply pages: only the folder may be higher.
    pub fn tall(mut self) -> Self {
        self.kind = Kind::Tall;
        self
    }
}

/// What stands below a folder has room for that many rows, or the page scrolls.
const LEAST_ROWS: f32 = 2.5;

/// The least height of a folder with something below it: in a low window that must
/// not squeeze the lines of the pieces.
fn least_above(room: &Room) -> f32 {
    match room.step {
        // Every line takes two there, and the page scrolls.
        Step::Small => 350.0,
        Step::Roomy => 260.0,
        _ => 256.0,
    }
}

/// What a folder of its least height leaves below itself, on a page without a foot.
pub fn room_below(room: &Room) -> f32 {
    room.height - TITLE_BAR - room.top() - room.tab_row() - least_above(room) - room.gap - room.edge
}

impl RenderOnce for PageFrame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let room = Room::of(window);
        let room = match self.kind {
            Kind::Folder => room,
            Kind::Making => room.for_making(),
            Kind::Tall => Room { limit: 640.0, ..room },
        };
        let head = match self.field {
            None => tab_head(&room, true, self.title, self.second, self.switcher, window, cx),
            // As wide as a tab can be beside a seam.
            Some(field) => {
                let width = if room.narrow() { 330.0 } else { 440.0 };
                div().flex().items_center().w(dp(width)).pl(dp(room.text)).pr(dp(20.0)).child(field)
            }
        };
        let surface = (self.surface)(room).tab(head);
        let surface = match self.commands {
            Some(commands) => surface.commands(commands),
            None => surface,
        };
        // Both blocks of the pieces must find room above and below the flat seam.
        let least = match (self.kind, room.tight()) {
            (Kind::Making, _) if room.step == Step::Small => 320.0,
            (Kind::Making, _) => 280.0,
            _ if self.below.is_some() || room.step == Step::Small => least_above(&room),
            (_, true) => 216.0,
            (_, false) => 260.0,
        };
        let most = room.limit + room.tab_row();
        let below = self
            .below
            .map(|(below, wanted)| (below, wanted.min(room_below(&room)).max(wanted.min(LEAST_ROWS * room.row))));
        let below_height = below.as_ref().map_or(0.0, |(_, height)| room.gap + height);
        let foot = if self.foot.is_some() { room.gap + foot_height(&room) } else { 0.0 };
        let all = room.top() + room.tab_row() + least + below_height + foot + room.edge;
        // Where that is more than the window has, the page scrolls as a whole.
        let scrolls = all > room.height - TITLE_BAR;
        let main = self.foot.as_ref().and_then(|foot| foot.main.clone());
        let page = div().id(self.id).size_full().flex().justify_center().when(scrolls, |page| page.overflow_y_scroll());
        let page = page.when_some(self.focus, |page, focus| {
            page.track_focus(&focus).on_key_down(move |event, window, cx| {
                let enter = event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() && !event.is_held;
                if let Some(act) = main.as_ref().filter(|_| enter && focus.is_focused(window)) {
                    cx.stop_propagation();
                    act(window, cx);
                }
            })
        });
        page.child(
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
                .children(below.map(|(below, height)| {
                    div()
                        .flex_none()
                        .h(dp(height))
                        .mt(dp(room.gap))
                        .child(motion::content_in("below", div().size_full().child(below)))
                }))
                .children(self.foot.map(|foot| motion::content_in("foot", foot.render(&room, cx).mt(dp(room.gap)))))
                .min_h(dp(all)),
        )
    }
}
