//! The *Activity* page: what is running, what waits for a decision and what is
//! over, as the rows of one folder.

mod model;
#[cfg(test)]
mod tests;
mod words;

use std::collections::{HashMap, HashSet};

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{
    Backend, CalendarDate, CollectionId, ErrorKind, InterruptedUpdate, JobId, JobInfo, JobKind, JobState, UnixTime,
};

use self::model::HISTORY_SHOWN;
use crate::flows::recovery::way_in;
use crate::nav::{self, Dialog, ItemTab, Place};
use crate::store::{Loadable, StoreEvent, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::folder::FolderSurface;
use crate::ui::page::PageFrame;
use crate::ui::room::Room;
use crate::ui::seam::SmallSeam;
use crate::ui::{
    ButtonExt as _, ErrorNotice, FailureDetails, SkeletonRows, Tile, day_label, dot, local_day, local_offset_seconds,
    quiet_button, time_at, toast_failure,
};

pub struct ActivityPage {
    /// The control of each job that the keyboard is moved to.
    handles: HashMap<JobId, FocusHandle>,
    /// Jobs that the backend has not answered about yet.
    acting: HashMap<JobId, Task<()>>,
    clearing: Option<Task<()>>,
    /// Has taken the place of one that was tried again; gets the focus once it is listed.
    replacement: Option<JobId>,
    _subscription: Subscription,
}

fn now() -> UnixTime {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as UnixTime)
}

impl ActivityPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscription = cx.subscribe_in(&store, window, |page, _, event: &StoreEvent, window, cx| {
            if matches!(event, StoreEvent::Job(_) | StoreEvent::Jobs | StoreEvent::Library) {
                page.read_jobs(cx);
                page.focus_replacement(window, cx);
            }
        });
        let mut page =
            Self { handles: HashMap::new(), acting: HashMap::new(), clearing: None, replacement: None, _subscription };
        page.read_jobs(cx);
        page
    }

    /// Makes a focus handle for every job listed.
    fn read_jobs(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let jobs = store.read(cx).jobs().ready().map_or(&[][..], Vec::as_slice);
        let listed: HashSet<JobId> = jobs.iter().map(|job| job.id).collect();
        self.handles.retain(|id, _| listed.contains(id));
        for id in listed {
            self.handles.entry(id).or_insert_with(|| cx.focus_handle());
        }
        cx.notify();
    }

    fn focus_replacement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.replacement.and_then(|id| self.handles.get(&id)) {
            handle.focus(window, cx);
            self.replacement = None;
        }
    }

    /// `work` returns the job that has taken the place of this one, if any.
    fn act(
        &mut self,
        id: JobId,
        work: impl FnOnce(&dyn Backend) -> udm_api::Result<Option<JobId>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.acting.contains_key(&id) {
            return;
        }
        let task = run_in(window, cx, work, move |page: &mut Self, done, window, cx| {
            page.acting.remove(&id);
            match done {
                Ok(replacement) => {
                    page.replacement = replacement;
                    page.focus_replacement(window, cx);
                }
                Err(failure) => toast_failure(window, cx, &failure),
            }
            cx.notify();
        });
        self.acting.insert(id, task);
        cx.notify();
    }

    /// Takes a finished job off the list. The focus goes on to a neighbour, or
    /// the keyboard would start over.
    fn dismiss(&mut self, id: JobId, window: &mut Window, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let jobs = store.read(cx).jobs().ready().map_or(&[][..], Vec::as_slice);
        let model = model::build(jobs);
        let order: Vec<JobId> = model.failed.iter().chain(&model.done).map(|job| job.id).collect();
        let beside = order
            .iter()
            .position(|job| *job == id)
            .and_then(|at| [at + 1, at.wrapping_sub(1)].into_iter().find_map(|at| order.get(at)));
        if let Some(handle) = beside.and_then(|job| self.handles.get(job)) {
            handle.focus(window, cx);
        }
        self.act(id, move |backend| backend.dismiss_job(id).map(|()| None), window, cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.clearing.is_some() {
            return;
        }
        let work = |backend: &dyn Backend| backend.clear_finished_jobs();
        self.clearing = Some(run_in(window, cx, work, |page: &mut Self, cleared, window, cx| {
            page.clearing = None;
            if let Err(failure) = cleared {
                toast_failure(window, cx, &failure);
            }
            cx.notify();
        }));
        cx.notify();
    }

    /// The folder of a job, if it is still in the library.
    fn folder(job: &JobInfo, cx: &App) -> Option<CollectionId> {
        job.collection.filter(|item| crate::app::store(cx).read(cx).item(*item).is_some())
    }

    fn running(&self, job: &JobInfo, room: &Room, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = tokens(cx);
        let id = job.id;
        let busy = self.acting.contains_key(&id);
        let (live, paused) = match &job.state {
            JobState::Running(live) => (Some(live), false),
            JobState::Paused(live) => (Some(live), true),
            _ => (None, false),
        };
        let (title, step, line) = (words::title(job), words::step(job), words::line(job));
        let described =
            [&title, &step, &line].into_iter().filter(|said| !said.is_empty()).cloned().collect::<Vec<_>>().join(". ");
        let pause = job.can_pause.then(|| {
            let (label, icon) = if paused { ("Resume", IconName::Play) } else { ("Pause", IconName::Pause) };
            small_button("pause", id, icon)
                .accessibility_label(format!("{label}: {}", job.subject))
                .tooltip(label)
                .map(|button| resting(button, busy))
                .on_click(cx.listener(move |page, _, window, cx| {
                    let work =
                        move |b: &dyn Backend| if paused { b.resume_job(id) } else { b.pause_job(id) }.map(|()| None);
                    page.act(id, work, window, cx);
                }))
        });
        let cancel = small_button("cancel", id, IconName::X)
            .accessibility_label(format!("Cancel: {}", job.subject))
            .tooltip(match job.kind {
                JobKind::Upload | JobKind::Share => "Cancel. Your files stay as they are.",
                JobKind::Recovery => "Cancel. The update stays unfinished.",
                _ => "Cancel. Everything is put back as it was.",
            })
            .map(|button| resting(button, busy || !job.can_cancel))
            .when_some(self.handles.get(&id), |button, handle| button.track_focus(handle))
            .on_click(cx.listener(move |page, _, window, cx| {
                page.act(id, move |b| crate::pages::actions::cancel_job(b, id).map(|()| None), window, cx)
            }));
        let name = match Self::folder(job, cx) {
            Some(item) => {
                open_folder_line(id, title.clone(), title.clone(), item, cx).test_support().into_any_element()
            }
            None => div().truncate().text_item_name().child(title.clone()).into_any_element(),
        };
        let progress = format!("Progress: {}", job.subject);
        let seam = live.map(|live| SmallSeam::new(row_key("progress", id), live.overall, progress).tight(room.tight()));
        // With little room how far it is stands with the step instead of beside it.
        let line = (!line.is_empty()).then_some(line);
        let (step, beside) = match line {
            Some(line) if room.narrow() => (format!("{step}, {line}"), None),
            line => (step, line),
        };
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(name)
            .child(div().truncate().text_support().tabular().text_color(t.fg_muted).child(step))
            .children(seam.map(|seam| div().mt(dp(8.0)).child(seam)));
        let beside = beside.map(|line| div().text_support().tabular().text_color(t.fg_muted).child(line));
        row(row_key("running", id), room)
            .role(Role::Group)
            .aria_label(described)
            .child(Tile::new(job_glyph(job.kind), room))
            .child(words.ml(dp(room.tile_gap())))
            .children(beside.map(|line| div().flex_none().ml(dp(room.gap)).child(line)))
            .child(div().flex_none().flex().ml(dp(room.gap)).gap(dp(4.0)).children(pause).child(cancel))
    }

    fn dismiss_button(&self, id: JobId, what: String, cx: &mut Context<Self>) -> Button {
        small_button("dismiss", id, IconName::X)
            .accessibility_label(format!("Remove from the list: {what}"))
            .tooltip("Remove from the list")
            .map(|button| resting(button, self.acting.contains_key(&id)))
            .when_some(self.handles.get(&id), |button, handle| button.track_focus(handle))
            .on_click(cx.listener(move |page, _, window, cx| page.dismiss(id, window, cx)))
    }

    fn failed(&self, job: &JobInfo, room: &Room, cx: &mut Context<Self>) -> Stateful<Div> {
        let JobState::Failed(failure) = &job.state else { return div().id("failed") };
        let t = tokens(cx);
        let id = job.id;
        let title = words::title(job);
        let text = words::ending(job);
        let space = (failure.kind == ErrorKind::InsufficientSpace).then(|| {
            Button::new(row_key("free", id))
                .caption("Free up space…")
                .accessibility_label(format!("Free up space: {title}"))
                .on_click(|_, window, cx| nav::open_dialog(Dialog::cleanup(None), window, cx))
        });
        let again =
            job.can_retry.then(|| {
                Button::new(row_key("retry", id))
                    .caption("Try again")
                    .accessibility_label(format!("Try again: {title}"))
                    .off(self.acting.contains_key(&id), &t)
                    .on_click(cx.listener(move |page, _, window, cx| {
                        page.act(id, move |b| b.retry_job(id).map(Some), window, cx)
                    }))
            });
        // What was decided does not hold any more, so it is compared and asked anew.
        let afresh = job.update.as_ref().filter(|_| !job.can_retry).map(|update| {
            let source = update.source.clone();
            Button::new(row_key("look", id))
                .caption("Look again…")
                .accessibility_label(format!("Look again: {title}"))
                .on_click(move |_, window, cx| nav::open_dialog(Dialog::Preview(source.clone()), window, cx))
        });
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(dp(6.0))
            .child(marked(t.danger, title.clone()))
            .child(muted(text.clone(), cx))
            .child(div().flex().flex_wrap().gap(dp(8.0)).children(space).children(again).children(afresh))
            .child(FailureDetails::new(row_key("details", id), failure).about(title.clone()));
        row(row_key("failed", id), room)
            .items_start()
            .role(Role::Group)
            .aria_label(format!("{title}. {text}"))
            .child(Tile::new(job_glyph(job.kind), room).quiet(true))
            .child(words.ml(dp(room.tile_gap())))
            .child(div().flex_none().ml(dp(room.gap)).child(self.dismiss_button(id, title, cx)))
    }

    fn finished(&self, job: &JobInfo, room: &Room, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let title = words::title(job);
        let at = time_at(job.finished.unwrap_or(job.started), local_offset_seconds);
        let ending = words::ending(job);
        let beside = if ending == "Finished" { at.clone() } else { format!("{ending}, {at}") };
        let spoken = format!("{title}. {ending}. {at}");
        let name = match Self::folder(job, cx) {
            Some(item) => {
                open_folder_line(job.id, spoken.clone(), title.clone(), item, cx).test_support().into_any_element()
            }
            None => div().truncate().text_item_name().child(title.clone()).into_any_element(),
        };
        // The keyboard sees the button it is on, the pointer that of its row.
        let group = SharedString::from(format!("done-{}", job.id.0));
        let reached = self.handles.get(&job.id).is_some_and(|handle| handle.is_focused(window));
        let dismiss = div()
            .opacity(if reached { 1.0 } else { 0.0 })
            .group_hover(group.clone(), |s| s.opacity(1.0))
            .child(self.dismiss_button(job.id, format!("{title}, {at}"), cx));
        let muted = tokens(cx).fg_muted;
        let note = div().min_w_0().truncate().text_support().text_color(muted).child(beside);
        // One line each; with little room what came of it goes below.
        let words = div().flex_1().min_w_0().flex().gap(dp(room.gap)).map(|words| {
            if room.narrow() {
                words.flex_col().gap(dp(2.0)).child(name).child(note)
            } else {
                words.items_center().child(div().flex_1().min_w_0().child(name)).child(note.max_w(relative(0.5)))
            }
        });
        row(row_key("done", job.id), room)
            .group(group)
            .role(Role::ListItem)
            .aria_label(spoken)
            .pl(dp(room.text))
            .child(words)
            .child(div().flex_none().ml(dp(12.0)).child(dismiss))
    }

    fn interrupted(update: &InterruptedUpdate, room: &Room, cx: &App) -> Stateful<Div> {
        let id = update.id;
        let title = format!("Updating {} was interrupted", update.item_name);
        let resume = Button::new(("decide", id.0.as_u128() as u64))
            .caption(way_in(update))
            .accessibility_label(format!("{}: {}", way_in(update).trim_end_matches('…'), update.item_name))
            .on_click(move |_, window, cx| nav::open_dialog(Dialog::Recovery(id), window, cx));
        let words = div().flex_1().min_w_0().child(marked(tokens(cx).warning, title));
        row(("interrupted", id.0.as_u128() as u64).into(), room)
            .child(Tile::new(IconName::Folder, room).quiet(true))
            .child(words.ml(dp(room.tile_gap())))
            .child(div().flex_none().ml(dp(room.gap)).child(resume))
    }

    fn content(&self, room: &Room, window: &Window, cx: &mut Context<Self>) -> Div {
        let body = div().flex().flex_col().py(dp(room.pad));
        let at_text = |part: AnyElement| div().pl(dp(room.text)).pr(dp(room.pad)).child(part);
        let store = crate::app::store(cx);
        let jobs = match store.read(cx).jobs() {
            Loadable::Loading => return body.child(at_text(SkeletonRows::new(3).into_any_element())),
            Loadable::Failed(failure) => {
                let notice = ErrorNotice::new("activity-error", failure.clone());
                let store = store.clone();
                let notice = notice.on_retry(move |_, cx| store.update(cx, |store, cx| store.reload(cx)));
                return body.child(at_text(notice.into_any_element()));
            }
            Loadable::Ready(jobs) => jobs.clone(),
        };
        let interrupted = store.read(cx).interrupted();
        let model = model::build(&jobs);
        let line = tokens(cx).border;
        // The first one has the room of the folder above it.
        let heading = |text: String, first: bool, cx: &App| {
            let label = div()
                .id(SharedString::from(format!("section-{text}")))
                .role(Role::Heading)
                .aria_level(2)
                .aria_label(text.clone())
                .text_support()
                .text_color(tokens(cx).fg_muted)
                .child(text)
                .test_support();
            at_text(label.into_any_element()).when(!first, |label| label.pt(dp(room.gap + 8.0))).pb(dp(4.0))
        };
        // Lines between the rows of a section, from the text line on.
        let listed = |rows: Vec<AnyElement>| {
            rows.into_iter().enumerate().map(move |(at, row)| {
                let between = (at > 0).then(|| div().ml(dp(room.text)).mr(dp(room.pad)).h(px(1.0)).bg(line));
                div().children(between).child(row)
            })
        };
        let mut parts: Vec<AnyElement> = Vec::new();
        if !model.running.is_empty() {
            let rows: Vec<AnyElement> =
                model.running.iter().map(|job| self.running(job, room, cx).test_support().into_any_element()).collect();
            parts.push(div().child(heading("Now".into(), true, cx)).children(listed(rows)).into_any_element());
        }
        let mut waiting: Vec<AnyElement> =
            interrupted.iter().map(|update| Self::interrupted(update, room, cx).into_any_element()).collect();
        waiting.extend(model.failed.iter().map(|job| self.failed(job, room, cx).test_support().into_any_element()));
        if !waiting.is_empty() {
            let heading = heading("Waiting for you".into(), parts.is_empty(), cx);
            parts.push(div().child(heading).children(listed(waiting)).into_any_element());
        }
        let today = local_day(now());
        let mut days: Vec<(CalendarDate, Vec<AnyElement>)> = Vec::new();
        for job in model.done.iter().take(HISTORY_SHOWN) {
            let ended = local_day(job.finished.unwrap_or(job.started));
            if days.last().is_none_or(|(day, _)| *day != ended) {
                days.push((ended, Vec::new()));
            }
            let row = self.finished(job, room, window, cx).test_support().into_any_element();
            if let Some((_, rows)) = days.last_mut() {
                rows.push(row);
            }
        }
        for (day, rows) in days {
            let heading = heading(day_label(day, today), parts.is_empty(), cx);
            parts.push(div().child(heading).children(listed(rows)).into_any_element());
        }
        if parts.is_empty() {
            let empty = muted("What UDM does is listed here.".to_string(), cx);
            parts.push(at_text(empty.into_any_element()).into_any_element());
        }
        let clear = (!model.done.is_empty() || !model.failed.is_empty()).then(|| {
            let clear = cx.listener(|page, _, window, cx| page.clear(window, cx));
            // In line with the text above it, not with its own padding.
            div()
                .flex()
                .pl(dp(room.text - 12.0))
                .pt(dp(room.gap))
                .child(quiet_button("clear-finished", None, "Clear finished", cx).on_click(clear))
        });
        body.children(parts).children(clear)
    }
}

/// A row of the folder: the tile beside the text line, at least as high as the
/// rows of every list.
fn row(id: ElementId, room: &Room) -> Stateful<Div> {
    div().id(id).flex().items_center().min_h(dp(room.row)).py(dp(10.0)).pl(dp(room.tile_left)).pr(dp(room.pad))
}

fn job_glyph(kind: JobKind) -> IconName {
    match kind {
        JobKind::Download => IconName::Download,
        JobKind::Upload | JobKind::Share => IconName::Upload,
        JobKind::AppUpdate => IconName::RefreshCw,
        JobKind::Recovery => IconName::RotateCcw,
        _ => IconName::Folder,
    }
}

fn row_key(prefix: &'static str, id: JobId) -> ElementId {
    (prefix, id.0.as_u128() as u64).into()
}

fn muted(text: String, cx: &App) -> Div {
    div().text_support().text_color(tokens(cx).fg_muted).child(text)
}

/// What waits for a decision: the title with a dot in front of its first line.
fn marked(color: Hsla, title: String) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .gap(dp(8.0))
        .child(div().flex_none().h(dp(22.0)).flex().items_center().child(dot(color)))
        .child(div().flex_1().min_w_0().text_item_name().child(title))
}

fn small_button(prefix: &'static str, id: JobId, icon: IconName) -> Button {
    Button::new(row_key(prefix, id)).ghost().flex_none().icon(icon).size(dp(36.0)).px(dp(0.0)).rounded(px(10.0))
}

/// One that cannot be pressed now stands back. It has no fill to dim.
fn resting(button: Button, off: bool) -> Button {
    button.disabled(off).when(off, |button| button.opacity(0.4))
}

/// A title that leads to the folder it is about.
fn open_folder_line(id: JobId, name: String, title: String, item: CollectionId, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    let (ring, hover) = (t.focus_ring_inside(), t.accent_hover);
    div()
        .id(row_key("open", id))
        .role(Role::Button)
        .aria_label(name)
        .focusable()
        .tab_stop(true)
        .rounded(px(4.0))
        .cursor_pointer()
        .truncate()
        .text_item_name()
        .hover(move |s| s.text_color(hover))
        .focus_visible(move |s| s.shadow(ring))
        .on_click(move |_, window, cx| nav::go(Place::Folder { id: item, tab: ItemTab::Versions }, window, cx))
        .child(title)
}

impl Render for ActivityPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = Room::of(window);
        let content = self.content(&room, window, cx);
        let body = div().id("activity").size_full().overflow_y_scrollbar().child(content).into_any_element();
        PageFrame::new("activity-page", "Activity", move |room| FolderSurface::new("activity-folder", room).whole(body))
    }
}
