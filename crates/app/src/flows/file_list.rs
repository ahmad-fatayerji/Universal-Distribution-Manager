//! File names in a box that scrolls by itself. Only the visible lines exist, so a
//! list of hundreds costs as much as a short one.

use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle as _};
use gpui_kit::component::{ThemeStyled as _, VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{ChangeList, Conflict, ConflictReason, RelPath, format};

use crate::theme::{TextRole as _, dp, tokens};

/// Design pixels.
const LINE: f32 = 26.0;
const EXPLAINED_LINE: f32 = 48.0;
const HEIGHT: f32 = 208.0;
const PADDING: f32 = 4.0;

struct Line {
    path: SharedString,
    why: Option<&'static str>,
}

pub struct FileList {
    name: SharedString,
    lines: Vec<Line>,
    line_height: f32,
    /// One size per line, for the text size they were made for.
    sizes: Option<(Pixels, Rc<Vec<Size<Pixels>>>)>,
    scroll: VirtualListScrollHandle,
    focus: FocusHandle,
}

impl FileList {
    /// The files of one kind of change. The engine names at most a few hundred;
    /// the last line says how many more there are.
    pub fn of_changes(name: impl Into<SharedString>, changes: &ChangeList, cx: &mut Context<Self>) -> Self {
        let mut lines: Vec<_> =
            changes.examples.iter().map(|path| Line { path: path.as_str().to_string().into(), why: None }).collect();
        let more = changes.count.saturating_sub(lines.len() as u64);
        if more > 0 {
            let text = format!("and {}", format::plural(more, "more file", "more files"));
            lines.push(Line { path: text.into(), why: None });
        }
        Self::new(name.into(), lines, LINE, cx)
    }

    /// Files that are all known by name.
    pub fn of_paths(name: impl Into<SharedString>, paths: &[RelPath], cx: &mut Context<Self>) -> Self {
        let lines = paths.iter().map(|path| Line { path: path.as_str().to_string().into(), why: None }).collect();
        Self::new(name.into(), lines, LINE, cx)
    }

    /// Files of the user that are in the way, each with the reason.
    pub fn of_conflicts(name: impl Into<SharedString>, conflicts: &[Conflict], cx: &mut Context<Self>) -> Self {
        let line = |conflict: &Conflict| Line {
            path: conflict.path.as_str().to_string().into(),
            why: Some(match conflict.reason {
                ConflictReason::ModifiedLocally => "You or another program changed it",
                ConflictReason::UntrackedInTheWay => "Your own file has the same name as a new one",
            }),
        };
        Self::new(name.into(), conflicts.iter().map(line).collect(), EXPLAINED_LINE, cx)
    }

    fn new(name: SharedString, lines: Vec<Line>, line_height: f32, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        Self { name, lines, line_height, sizes: None, scroll: VirtualListScrollHandle::new(), focus }
    }

    fn sizes(&mut self, window: &Window) -> Rc<Vec<Size<Pixels>>> {
        let line = dp(self.line_height).to_pixels(window.rem_size());
        if let Some((made_for, sizes)) = &self.sizes
            && *made_for == line
        {
            return sizes.clone();
        }
        let sizes = Rc::new(vec![size(px(0.0), line); self.lines.len()]);
        self.sizes = Some((line, sizes.clone()));
        sizes
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let line = dp(self.line_height).to_pixels(window.rem_size());
        let page = self.scroll.viewport_bounds().size.height;
        let lowest = (page - self.scroll.content_size().height).min(px(0.0));
        let mut offset = self.scroll.offset();
        offset.y = match event.keystroke.key.as_str() {
            "up" => offset.y + line,
            "down" => offset.y - line,
            "pageup" => offset.y + page,
            "pagedown" => offset.y - page,
            "home" => px(0.0),
            "end" => lowest,
            _ => return,
        }
        .clamp(lowest, px(0.0));
        self.scroll.set_offset(offset);
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for FileList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let sizes = self.sizes(window);
        let content = self.line_height * self.lines.len() as f32;
        let has_focus = self.focus.is_focused(window) && window.last_input_was_keyboard();
        div()
            .id("file-list")
            .role(Role::List)
            .aria_label(self.name.clone())
            // Nothing to do in it with the keyboard unless there is more to see.
            .when(content > HEIGHT, |list| list.track_focus(&self.focus))
            .on_key_down(cx.listener(|list, event, window, cx| list.on_key(event, window, cx)))
            .relative()
            .h(dp(content.min(HEIGHT) + 2.0 * PADDING))
            .py(dp(PADDING))
            .rounded(dp(6.0))
            .border_1()
            .border_color(t.border)
            .bg(t.background)
            .when(has_focus, |list| list.focus_ring_style(window, cx))
            .child(
                v_virtual_list(cx.entity(), "lines", sizes, |list, range, _, cx| {
                    let t = tokens(cx);
                    let height = list.line_height;
                    range
                        .filter_map(|at| list.lines.get(at))
                        .map(|line| {
                            div()
                                .h(dp(height))
                                .w_full()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .px(dp(12.0))
                                .text_support()
                                // The file's own name is at the end: keep both ends.
                                .child(div().w_full().truncate().text_ellipsis_middle().child(line.path.clone()))
                                .children(line.why.map(|why| div().text_color(t.secondary).truncate().child(why)))
                        })
                        .collect()
                })
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .test_support()
    }
}
