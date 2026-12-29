//! "Free up space": says exactly what can no longer be restored, then does it.

use std::rc::Rc;

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle as _};
use gpui_kit::component::{Icon, VirtualListScrollHandle, WindowExt as _, v_virtual_list};
use gpui_kit::*;
use udm_api::{Backend, CleanupPreview, CollectionId, Failure, JobInfo, JobState, UpdateSource, VersionInfo, format};
use udm_core::Result;

use super::{DialogView, close_button};
use crate::flows::parts::muted;
use crate::nav::{self, Dialog};
use crate::store::{JobWatch, Loadable, Loaded, StoreEvent, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{ButtonExt as _, ErrorNotice, Notice, SkeletonRows, answer_footer, dialog_body, dialog_footer};

/// Design pixels.
const LINE: f32 = 28.0;
const LIST_HEIGHT: f32 = 196.0;

/// A line of the list: a folder's name, or a version that goes with it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Folder(SharedString),
    Version(SharedString),
}

/// Grouped by folder, in the order given. The safety copy of a folder, switched
/// off, is the last line below its name.
fn lines(removed: &[(String, String)], copies: &[String]) -> Vec<Line> {
    let mut lines = Vec::with_capacity(removed.len() + copies.len() + 1);
    let copy = || Line::Version("The copy for going back after updates".into());
    let mut folder: Option<&String> = None;
    let end = |folder: Option<&String>, lines: &mut Vec<Line>| {
        if folder.is_some_and(|name| copies.contains(name)) {
            lines.push(copy());
        }
    };
    for (name, version) in removed {
        if folder != Some(name) {
            end(folder, &mut lines);
            folder = Some(name);
            lines.push(Line::Folder(name.clone().into()));
        }
        lines.push(Line::Version(version.clone().into()));
    }
    end(folder, &mut lines);
    for name in copies.iter().filter(|name| !removed.iter().any(|(folder, _)| folder == *name)) {
        lines.extend([Line::Folder(name.clone().into()), copy()]);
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
    let Some(wanted) = versions.iter().find(|version| version.build == *build).map(VersionInfo::label) else {
        return Ok(None);
    };
    // Versions of the same name are listed with their date.
    let dated = format!("{} ({})", wanted.title(), wanted.date);
    let named = |title: &String| title == wanted.title() || *title == dated;
    let goes = preview.removed_versions.iter().any(|(name, title)| *name == folder && named(title));
    Ok(goes.then(|| wanted.title().to_string()))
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
                Rc::new(preview.read(cx).ready().map_or_else(Vec::new, |found| {
                    lines(&found.preview.removed_versions, &found.preview.removed_copies)
                }));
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
        let lists = !preview.removed_versions.is_empty() || !preview.removed_copies.is_empty();
        (preview.freed_bytes > 0 || lists).then_some(preview.freed_bytes)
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
                .caption("Back to the update")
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
        let found = self.preview.read(cx).ready();
        let copies = found.map_or(0, |found| found.preview.removed_copies.len());
        let versions = found.map_or(0, |found| found.preview.removed_versions.len());
        let name = match (versions, copies) {
            (_, 0) => format!("Versions that will be removed: {}", format::count(versions as u64)),
            (0, _) => format!("Copies that will be removed: {}", format::count(copies as u64)),
            _ => format!("Versions and copies that will be removed: {}", format::count((versions + copies) as u64)),
        };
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
            .focus_visible({
                let ring = t.focus_ring_inside();
                move |style| style.shadow(ring)
            })
            .child(
                v_virtual_list(cx.entity(), "removed-lines", sizes, |dialog, range, _, cx| {
                    let t = tokens(cx);
                    range
                        .filter_map(|at| dialog.lines.get(at))
                        .map(|line| {
                            let row = div().h(dp(LINE)).w_full().flex().items_center();
                            match line {
                                Line::Folder(name) => {
                                    row.child(div().min_w_0().text_item_name().truncate().child(name.clone()))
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
        // The folder's name is in the title only where it is not obvious.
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
            .caption(format!("Free up {}", format::bytes(freed)))
            .loading(busy)
            .off(busy, &tokens(cx))
            .on_click(cx.listener(|dialog, _, window, cx| dialog.run(window, cx)));
        let failure = self.failure.clone().map(|failure| ErrorNotice::new("cleanup-failed", failure));
        answer_footer(failure, None, [self.leave_button("Cancel", cx), go], cx)
    }

    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        // Enter must never remove anything by accident.
        Some(self.cancel.clone())
    }
}

impl Render for CleanupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = dialog_body();
        let (temporary_bytes, wanted) = match self.preview.read(cx).value() {
            Loadable::Loading => return body.child(SkeletonRows::new(3)),
            Loadable::Failed(failure) => {
                let preview = self.preview.clone();
                return body.child(
                    ErrorNotice::new("cleanup-error", failure.clone())
                        .on_retry(move |_, cx| preview.update(cx, |preview, cx| preview.reload(cx))),
                );
            }
            Loadable::Ready(found) => (found.preview.temporary_bytes, found.wanted.clone()),
        };
        if self.freed(cx).is_none() {
            let text = "There is nothing to free up. Only installed versions and what you chose to keep are stored.";
            return body.child(div().text_body().child(text));
        }
        let temporary = (temporary_bytes > 0)
            .then(|| muted(format!("{} is left over from downloads.", format::bytes(temporary_bytes)), cx));
        let only_copies = self.preview.read(cx).ready().is_some_and(|found| found.preview.removed_versions.is_empty());
        let versions = (!self.lines.is_empty()).then(|| {
            let warning = match wanted {
                Some(wanted) => {
                    Notice::warning("cleanup-wanted", format!("This also removes {wanted}, which you want to use"))
                        .text("Going back to it would then need somebody who has it.")
                        .into_any_element()
                }
                None if only_copies => muted("You switched these copies off:", cx).into_any_element(),
                None => muted("You cannot go back to these afterwards:", cx).into_any_element(),
            };
            (warning, self.list(window, cx))
        });
        match versions {
            Some((warning, list)) => {
                body.child(div().flex().flex_col().gap(dp(8.0)).child(warning).child(list)).children(temporary)
            }
            None => body.children(temporary),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Line, lines};

    #[test]
    fn a_copy_that_goes_is_named_below_its_folder() {
        let removed = [("A", "1"), ("B", "1")].map(|(a, b)| (a.to_string(), b.to_string()));
        let copies = ["A".to_string(), "C".to_string()];
        let copy = Line::Version("The copy for going back after updates".into());
        let folder = |name: &'static str| Line::Folder(name.into());
        let version = |name: &'static str| Line::Version(name.into());
        assert_eq!(
            lines(&removed, &copies),
            [folder("A"), version("1"), copy.clone(), folder("B"), version("1"), folder("C"), copy]
        );
    }

    #[test]
    fn versions_are_listed_under_their_folder() {
        let removed = [("A", "1"), ("A", "2"), ("B", "1")].map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(
            lines(&removed, &[]),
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
