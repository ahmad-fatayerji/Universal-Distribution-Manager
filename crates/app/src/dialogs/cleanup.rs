//! "Free up space": says exactly what can no longer be restored, then does it.

use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle as _};
use gpui_kit::component::{Disableable as _, Icon, VirtualListScrollHandle, WindowExt as _, v_virtual_list};
use gpui_kit::*;
use udm_api::{Backend, CleanupPreview, CollectionId, Failure, JobInfo, JobState, UpdateSource, format};
use udm_core::Result;

use super::{DialogView, close_button};
use crate::nav::{self, Dialog};
use crate::store::{JobWatch, Loadable, Loaded, StoreEvent, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ErrorNotice, Notice, SkeletonRows, dialog_body, dialog_footer};

/// Design pixels.
const LINE: f32 = 28.0;
const LIST_HEIGHT: f32 = 196.0;

/// A line of the list: a folder's name, or a version that goes with it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Folder(SharedString),
    Version(SharedString),
}

/// Grouped by folder, in the order given.
fn lines(removed: &[(String, String)]) -> Vec<Line> {
    let mut lines = Vec::with_capacity(removed.len() + 1);
    let mut folder = None;
    for (name, version) in removed {
        if folder != Some(name) {
            folder = Some(name);
            lines.push(Line::Folder(name.clone().into()));
        }
        lines.push(Line::Version(version.clone().into()));
    }
    lines
}

/// What cleaning up would do.
struct Found {
    preview: CleanupPreview,
    /// The version that is waiting for room, if it is itself among those to go.
    wanted: Option<String>,
}

/// Whether making room for a version would remove that very version.
fn removes_wanted(backend: &dyn Backend, preview: &CleanupPreview, update: &UpdateSource) -> Result<Option<String>> {
    let UpdateSource::Version { item, build } = update else { return Ok(None) };
    let folder = backend.item(*item)?.item.name;
    let versions = backend.versions(*item)?;
    let wanted = versions.iter().find(|version| version.build == *build).map(|version| version.title().to_string());
    Ok(wanted.filter(|wanted| preview.removed_versions.iter().any(|(name, title)| *name == folder && title == wanted)))
}

pub struct CleanupDialog {
    item: Option<CollectionId>,
    /// The update that asked for room. The dialog leads back to it.
    back_to: Option<UpdateSource>,
    preview: Entity<Loaded<Found>>,
    lines: Rc<Vec<Line>>,
    scroll: VirtualListScrollHandle,
    cancel: FocusHandle,
    list_focus: FocusHandle,
    /// Until the backend has taken the job on.
    starting: Option<Task<()>>,
    /// The running job, when there is an update to go back to afterwards.
    freeing: Option<JobWatch>,
    failure: Option<Failure>,
    _subscription: Subscription,
}

impl CleanupDialog {
    pub fn new(
        item: Option<CollectionId>,
        back_to: Option<UpdateSource>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let update = back_to.clone();
        let load = move |backend: &dyn Backend| {
            let preview = backend.preview_cleanup(item)?;
            let wanted = match &update {
                Some(update) => removes_wanted(backend, &preview, update)?,
                None => None,
            };
            Ok(Found { preview, wanted })
        };
        let preview = Loaded::new(cx, load, |event| matches!(event, StoreEvent::Storage));
        let _subscription = cx.observe(&preview, |dialog, preview, cx| {
            dialog.lines =
                Rc::new(preview.read(cx).ready().map_or_else(Vec::new, |found| lines(&found.preview.removed_versions)));
            cx.notify();
        });
        Self {
            item,
            back_to,
            preview,
            lines: Rc::default(),
            scroll: VirtualListScrollHandle::new(),
            cancel: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            starting: None,
            freeing: None,
            failure: None,
            _subscription,
        }
    }

    fn freed(&self, cx: &App) -> Option<u64> {
        let preview = &self.preview.read(cx).ready()?.preview;
        (preview.freed_bytes > 0 || !preview.removed_versions.is_empty()).then_some(preview.freed_bytes)
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.item;
        self.failure = None;
        self.starting = Some(run_in(
            window,
            cx,
            move |backend| backend.clean_up(item),
            |dialog, started, window, cx| {
                dialog.starting = None;
                match started {
                    // The shell says how much was freed when the job is done.
                    Ok(_) if dialog.back_to.is_none() => window.close_dialog(cx),
                    Ok(job) => dialog.freeing = Some(JobWatch::new(job, window, cx, Self::on_job)),
                    Err(failure) => dialog.failure = Some(failure),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    /// Only watched with an update waiting: with the room there is now, it is
    /// worked out again.
    fn on_job(&mut self, job: &JobInfo, window: &mut Window, cx: &mut Context<Self>) {
        match &job.state {
            JobState::Completed(_) => self.go_back(window, cx),
            JobState::Failed(failure) => {
                self.freeing = None;
                self.failure = Some(failure.clone());
            }
            JobState::Cancelled => self.freeing = None,
            _ => return,
        }
        cx.notify();
    }

    fn go_back(&self, window: &mut Window, cx: &mut App) {
        if let Some(source) = self.back_to.clone() {
            nav::open_dialog(Dialog::Preview(source), window, cx);
        }
    }

    /// The way out: back to the update that needed room, or just closed.
    fn leave_button(&self, label: &'static str, cx: &mut Context<Self>) -> Button {
        let button = if self.back_to.is_some() {
            Button::new("back-to-update")
                .label("Back to the update")
                .on_click(cx.listener(|dialog, _, window, cx| dialog.go_back(window, cx)))
        } else {
            close_button(label)
        };
        button.track_focus(&self.cancel)
    }

    fn scroll_by(&self, lines: f32, window: &mut Window) {
        let step = dp(LINE * lines).to_pixels(window.rem_size());
        let mut offset = self.scroll.offset();
        let lowest = (self.scroll.viewport_bounds().size.height - self.scroll.content_size().height).min(px(0.0));
        offset.y = (offset.y - step).clamp(lowest, px(0.0));
        self.scroll.set_offset(offset);
        window.refresh();
    }

    fn list(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let line = dp(LINE).to_pixels(window.rem_size());
        let height = (LINE * self.lines.len() as f32).min(LIST_HEIGHT);
        let sizes = Rc::new(vec![size(px(0.0), line); self.lines.len()]);
        let versions = self.lines.iter().filter(|l| matches!(l, Line::Version(_))).count() as u64;
        let name = format!("Versions that will be removed: {}", format::count(versions));
        div()
            .id("removed-versions")
            .role(Role::List)
            .aria_label(name)
            .track_focus(&self.list_focus)
            .on_key_down(cx.listener(|dialog, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "up" => dialog.scroll_by(-1.0, window),
                    "down" => dialog.scroll_by(1.0, window),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .relative()
            .h(dp(height + 8.0))
            .py(dp(3.0))
            .rounded(dp(6.0))
            .border_1()
            .border_color(t.border)
            .focus_visible(|style| style.border_2().border_color(t.link))
            .child(
                v_virtual_list(cx.entity(), "removed-lines", sizes, |dialog, range, _, cx| {
                    let t = tokens(cx);
                    range
                        .filter_map(|at| dialog.lines.get(at))
                        .map(|line| {
                            let row = div().h(dp(LINE)).w_full().flex().items_center().px(dp(12.0));
                            match line {
                                Line::Folder(name) => {
                                    row.child(div().text_badge().text_color(t.secondary).truncate().child(name.clone()))
                                }
                                Line::Version(version) => row
                                    .gap(dp(8.0))
                                    .child(Icon::new(Icons::Minus).flex_none().size(dp(14.0)).text_color(t.danger))
                                    .child(div().text_body().truncate().child(version.clone())),
                            }
                        })
                        .collect()
                })
                .track_scroll(&self.scroll),
            )
            .child(Scrollbar::vertical(&self.scroll))
            .test_support()
            .into_any_element()
    }
}

impl DialogView for CleanupDialog {
    fn title(&self, cx: &App) -> SharedString {
        let name = self.item.and_then(|id| crate::app::store(cx).read(cx).item(id).map(|item| item.name.clone()));
        match name {
            Some(name) => format!("Free up space: {name}").into(),
            None => "Free up space".into(),
        }
    }

    fn footer(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(freed) = self.freed(cx) else {
            return dialog_footer(None, [self.leave_button("Close", cx)]);
        };
        let busy = self.starting.is_some() || self.freeing.is_some();
        let go = Button::new("clean-up")
            .danger()
            .label(format!("Free up {}", format::bytes(freed)))
            .loading(busy)
            .disabled(busy)
            .on_click(cx.listener(|dialog, _, window, cx| dialog.run(window, cx)));
        dialog_footer(None, [self.leave_button("Cancel", cx), go])
    }

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        // Enter must never remove anything by accident.
        Some(self.cancel.clone())
    }

    fn width(&self) -> f32 {
        520.0
    }
}

impl Render for CleanupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let body = dialog_body();
        let (freed_bytes, temporary_bytes, wanted) = match self.preview.read(cx).value() {
            Loadable::Loading => return body.child(SkeletonRows::new(3)),
            Loadable::Failed(failure) => {
                let preview = self.preview.clone();
                return body.child(
                    ErrorNotice::new("cleanup-error", failure.clone())
                        .on_retry(move |_, cx| preview.update(cx, |preview, cx| preview.reload(cx))),
                );
            }
            Loadable::Ready(found) => (found.preview.freed_bytes, found.preview.temporary_bytes, found.wanted.clone()),
        };
        if self.freed(cx).is_none() {
            return body.child(div().text_body().child(
                "There is nothing to free up. Only the installed versions and what you chose to keep are stored.",
            ));
        }
        let temporary = (temporary_bytes > 0).then(|| {
            let text = format!(
                "{} of leftover and partly downloaded files will be removed. Nothing you use is among them.",
                format::bytes(temporary_bytes)
            );
            div().text_body().child(text)
        });
        let versions = if self.lines.is_empty() {
            None
        } else {
            Some((
                match wanted {
                    Some(wanted) => {
                        Notice::warning("cleanup-wanted", format!("This also removes {wanted}, which you want to use"))
                            .text("Going back to it would then need somebody who has it. Your folders do not change.")
                    }
                    None => Notice::warning("cleanup-warning", "You will not be able to go back to these versions")
                        .text("You can only get them again from someone who has them. Your folders do not change."),
                },
                self.list(window, cx),
            ))
        };
        let body = body.child(
            div()
                .id("cleanup-total")
                .role(Role::Group)
                .aria_label(format!("{} will be freed", format::bytes(freed_bytes)))
                .flex()
                .items_end()
                .gap(dp(8.0))
                .child(div().text_page_title().child(format::bytes(freed_bytes)))
                .child(div().pb(dp(5.0)).text_support().text_color(t.secondary).child("will be freed")),
        );
        let body = match versions {
            Some((notice, list)) => body.child(notice).child(list).children(temporary),
            None => body.children(temporary),
        };
        body.children(self.failure.clone().map(|failure| ErrorNotice::new("cleanup-failed", failure)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Line, lines};

    #[test]
    fn versions_are_listed_under_their_folder() {
        let removed = [("A", "1"), ("A", "2"), ("B", "1")].map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(
            lines(&removed),
            [
                Line::Folder("A".into()),
                Line::Version("1".into()),
                Line::Version("2".into()),
                Line::Folder("B".into()),
                Line::Version("1".into()),
            ]
        );
    }
}
