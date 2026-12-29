//! The two sides of a patch: what goes in on the left, what it is for on the
//! right. *New patch* and *Apply a patch* are drawn with these.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{TestSupportExt as _, *};

use crate::flows::parts::muted;
use crate::theme::{TextRole as _, dp, tokens, window_size};
use crate::ui::{IconButton, icon};

/// Below this width the sides stand under each other.
const STACKED_BELOW: f32 = 600.0;
/// Below this height, in design pixels, two filled sides are one line each.
const COMPACT_BELOW: f32 = 500.0;

/// How the sides are drawn, so that the button below them is in view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    stacked: bool,
    compact: bool,
}

impl Layout {
    /// `width` is that of the page, once it was drawn. Only two filled sides can
    /// be low: a place to drop on needs its room.
    pub fn of(width: Option<Pixels>, both_filled: bool, window: &Window) -> Self {
        Self {
            stacked: width.is_some_and(|width| width < px(STACKED_BELOW)),
            compact: both_filled && window_size(window).1 < COMPACT_BELOW,
        }
    }

    /// Of both sides, whether they are filled or not.
    pub fn height(self) -> f32 {
        if self.compact { 64.0 } else { 160.0 }
    }

    /// Between the parts of the page.
    pub fn gap(self) -> f32 {
        if self.compact { 12.0 } else { 16.0 }
    }
}

type Remove = Box<dyn Fn(&mut Window, &mut App)>;
type Dropped = Box<dyn Fn(Vec<PathBuf>, &mut Window, &mut App)>;

/// A side that has something in it, as Veil's cards look: a tile with a glyph,
/// the name and one muted line.
#[derive(IntoElement)]
pub struct SideCard {
    id: &'static str,
    glyph: IconName,
    name: SharedString,
    line: SharedString,
    layout: Layout,
    problem: Option<SharedString>,
    remove: Option<Remove>,
    on_drop: Option<Dropped>,
}

impl SideCard {
    pub fn new(
        id: &'static str,
        glyph: IconName,
        name: impl Into<SharedString>,
        line: impl Into<SharedString>,
        layout: Layout,
    ) -> Self {
        Self { id, glyph, name: name.into(), line: line.into(), layout, problem: None, remove: None, on_drop: None }
    }

    /// Why this side cannot be used.
    pub fn problem(mut self, problem: Option<SharedString>) -> Self {
        self.problem = problem;
        self
    }

    pub fn on_remove(mut self, remove: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.remove = Some(Box::new(remove));
        self
    }

    /// Something else is dropped on it, which takes its place.
    pub fn on_drop(mut self, on_drop: impl Fn(Vec<PathBuf>, &mut Window, &mut App) + 'static) -> Self {
        self.on_drop = Some(Box::new(on_drop));
        self
    }
}

impl RenderOnce for SideCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = tokens(cx);
        let compact = self.layout.compact;
        let line = self.problem.clone().unwrap_or_else(|| self.line.clone());
        let color = if self.problem.is_some() { t.danger } else { t.fg_muted };
        let remove_name = format!("Remove {}", self.name);
        let tile = div()
            .size(dp(40.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.0))
            .bg(t.tile)
            .child(icon(self.glyph, 20.0, t.fg));
        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(format!("{}, {line}", self.name))
            .relative()
            .flex()
            .map(|card| if compact { card.items_center().pr(dp(44.0)) } else { card.flex_col().pr(dp(16.0)) })
            .gap(dp(12.0))
            .min_h(dp(self.layout.height()))
            .py(dp(if compact { 8.0 } else { 16.0 }))
            .pl(dp(if compact { 12.0 } else { 16.0 }))
            .rounded(px(8.0))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .child(tile)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_card_title().truncate().child(self.name))
                    .child(div().text_support().text_color(color).truncate().text_ellipsis_middle().child(line)),
            )
            .when_some(self.remove, |card, remove| {
                card.child(
                    div().absolute().top(dp(8.0)).right(dp(8.0)).child(
                        IconButton::new((self.id, 1usize), IconName::X, remove_name)
                            .small()
                            .on_click(move |_, window, cx| remove(window, cx)),
                    ),
                )
            })
            .when_some(self.on_drop, |card, on_drop| {
                card.drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(t.accent).bg(t.tile)).on_drop(
                    move |paths: &ExternalPaths, window, cx| {
                        // Not also a drop on the page.
                        cx.stop_propagation();
                        on_drop(paths.paths().to_vec(), window, cx);
                    },
                )
            })
            .test_support()
    }
}

fn column(label: &'static str, side: impl IntoElement, cx: &App) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(dp(8.0))
        .child(div().text_section_title().text_color(tokens(cx).fg_muted).child(label))
        .child(side)
}

/// Both sides with `between` (an arrow or a swap button) between them.
pub fn sides(
    left: (&'static str, AnyElement),
    between: AnyElement,
    right: (&'static str, AnyElement),
    layout: Layout,
    cx: &App,
) -> Div {
    // As wide as the button, so that nothing moves when it takes the place of
    // the arrow.
    let middle = div().flex_none().size(dp(32.0)).flex().justify_center().items_center().child(between);
    let row = div().flex().gap(dp(8.0));
    let row = if layout.stacked { row.flex_col().items_stretch() } else { row.items_end() };
    row.child(column(left.0, left.1, cx))
        .child(match layout.stacked {
            true => middle.self_center(),
            // Level with the middle of the cards.
            false => middle.mb(dp((layout.height() - 32.0) / 2.0)),
        })
        .child(column(right.0, right.1, cx))
}

/// The last part of a path, or all of it.
pub fn file_title(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

/// The title of a tab's page, and the one sentence of help below it. A page that
/// began with that sentence keeps its place, so that nothing jumps once it has
/// done its work.
pub fn page_title(title: &'static str, help: Option<&'static str>, began_with_help: bool, cx: &App) -> Div {
    let title =
        div().id("page-title").role(Role::Heading).aria_level(1).aria_label(title).text_page_title().child(title);
    let help = help.map(|help| muted(help, cx));
    div().child(title).children(began_with_help.then(|| div().min_h(dp(20.0)).children(help)))
}
