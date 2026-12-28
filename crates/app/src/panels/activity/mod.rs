//! The *Activity* panel: what is running, what needs a decision and what ran.
//! A plain list, 300 wide.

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
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Backend, CollectionId, ErrorKind, InterruptedUpdate, JobId, JobInfo, JobKind, JobState, UnixTime};

use self::model::HISTORY_SHOWN;
use crate::flows::recovery::way_in;
use crate::nav::{self, Dialog, ItemTab, Place};
use crate::store::{Loadable, StoreEvent, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{
    ButtonExt as _, ErrorNotice, FailureDetails, JobProgressBar, SkeletonRows, Tone, day_label, dot, local_day,
    local_offset_seconds, time_at, toast_failure,
};

pub struct ActivityPanel {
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

impl ActivityPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscription = cx.subscribe_in(&store, window, |panel, _, event: &StoreEvent, window, cx| {
            if matches!(event, StoreEvent::Job(_) | StoreEvent::Jobs | StoreEvent::Library) {
                panel.read_jobs(cx);
                panel.focus_replacement(window, cx);
            }
        });
        let mut panel =
            Self { handles: HashMap::new(), acting: HashMap::new(), clearing: None, replacement: None, _subscription };
        panel.read_jobs(cx);
        panel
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
        let task = run_in(window, cx, work, move |panel: &mut Self, done, window, cx| {
            panel.acting.remove(&id);
            match done {
                Ok(replacement) => {
                    panel.replacement = replacement;
                    panel.focus_replacement(window, cx);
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
        self.clearing = Some(run_in(window, cx, work, |panel: &mut Self, cleared, window, cx| {
            panel.clearing = None;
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

    fn running(&self, job: &JobInfo, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = tokens(cx);
        let id = job.id;
        let busy = self.acting.contains_key(&id);
        let (live, paused) = match &job.state {
            JobState::Running(live) => (Some(live), false),
            JobState::Paused(live) => (Some(live), true),
            _ => (None, false),
        };
        let (title, step, line) = (words::title(job), words::step(job), words::line(job));
        let described = format!("{title}. {line}. {step}");
        let pause = job.can_pause.then(|| {
            let (label, icon) = if paused { ("Resume", IconName::Play) } else { ("Pause", IconName::Pause) };
            small_button("pause", id, icon)
                .accessibility_label(format!("{label}: {}", job.subject))
                .tooltip(label)
                .disabled(busy)
                .on_click(cx.listener(move |panel, _, window, cx| {
                    let work =
                        move |b: &dyn Backend| if paused { b.resume_job(id) } else { b.pause_job(id) }.map(|()| None);
                    panel.act(id, work, window, cx);
                }))
        });
        let cancel = small_button("cancel", id, IconName::X)
            .accessibility_label(format!("Cancel: {}", job.subject))
            .tooltip(match job.kind {
                JobKind::Upload | JobKind::Share => "Cancel. Your files stay as they are.",
                JobKind::Recovery => "Cancel. The update stays unfinished.",
                _ => "Cancel. Everything is put back as it was.",
            })
            .disabled(busy || !job.can_cancel)
            .when_some(self.handles.get(&id), |button, handle| button.track_focus(handle))
            .on_click(cx.listener(move |panel, _, window, cx| {
                panel.act(id, move |b| b.cancel_job(id).map(|()| None), window, cx)
            }));
        let name = match Self::folder(job, cx) {
            Some(item) => open_folder_line(id, format!("Show in library: {}", job.subject), title, item, cx)
                .test_support()
                .into_any_element(),
            None => div().truncate().text_item_name().child(title).into_any_element(),
        };
        div()
            .id(row_key("running", id))
            .role(Role::Group)
            .aria_label(described)
            .flex()
            .flex_col()
            .gap(dp(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(dp(4.0))
                    .child(div().flex_1().min_w_0().child(name))
                    .child(div().flex().flex_none().mr(dp(-6.0)).children(pause).child(cancel)),
            )
            .children(live.map(|live| {
                let tone = if paused { Tone::Neutral } else { Tone::Info };
                JobProgressBar::new(row_key("progress", id), live.overall).tone(tone)
            }))
            .child(
                div()
                    .id("line")
                    .truncate()
                    .text_small()
                    .tabular()
                    .text_color(t.fg_muted)
                    // The amounts and the devices, for those who wonder.
                    .tooltip(move |window, cx| Tooltip::new(step.clone()).build(window, cx))
                    .child(line),
            )
    }

    fn dismiss_button(&self, id: JobId, what: String, cx: &mut Context<Self>) -> Button {
        small_button("dismiss", id, IconName::X)
            .accessibility_label(format!("Remove from list: {what}"))
            .tooltip("Removes only this entry")
            .disabled(self.acting.contains_key(&id))
            .when_some(self.handles.get(&id), |button, handle| button.track_focus(handle))
            .on_click(cx.listener(move |panel, _, window, cx| panel.dismiss(id, window, cx)))
    }

    fn failed(&self, job: &JobInfo, cx: &mut Context<Self>) -> Stateful<Div> {
        let JobState::Failed(failure) = &job.state else { return div().id("failed") };
        let t = tokens(cx);
        let id = job.id;
        let title = words::title(job);
        let text = words::ending(job);
        let space = (failure.kind == ErrorKind::InsufficientSpace).then(|| {
            Button::new(row_key("free", id))
                .label("Free up space…")
                .accessibility_label(format!("Free up space: {title}"))
                .slim()
                .on_click(|_, window, cx| nav::open_dialog(Dialog::cleanup(None), window, cx))
        });
        let again = job.can_retry.then(|| {
            Button::new(row_key("retry", id))
                .label("Try again")
                .accessibility_label(format!("Try again: {title}"))
                .slim()
                .disabled(self.acting.contains_key(&id))
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.act(id, move |b| b.retry_job(id).map(Some), window, cx)
                }))
        });
        div()
            .id(row_key("failed", id))
            .role(Role::Group)
            .aria_label(format!("{title}. {text}"))
            .flex()
            .flex_col()
            .items_start()
            .gap(dp(6.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(dp(4.0))
                    .child(marked(t.danger, title.clone()))
                    .child(self.dismiss_button(id, title.clone(), cx)),
            )
            .child(muted(text, cx))
            .child(div().flex().flex_wrap().gap(dp(8.0)).children(space).children(again))
            .child(FailureDetails::new(row_key("details", id), failure).about(title))
    }

    fn finished(&self, job: &JobInfo, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let title = words::title(job);
        let at = time_at(job.finished.unwrap_or(job.started), local_offset_seconds);
        let ending = words::ending(job);
        let below = if ending == "Finished" { at.clone() } else { format!("{ending} · {at}") };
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
            .mr(dp(-6.0))
            .child(self.dismiss_button(job.id, format!("{title}, {at}"), cx));
        div()
            .group(group)
            .id(row_key("done", job.id))
            .role(Role::ListItem)
            .aria_label(spoken)
            .flex()
            .items_start()
            .gap(dp(4.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(name)
                    .child(div().truncate().text_small().text_color(tokens(cx).fg_muted).child(below)),
            )
            .child(dismiss)
    }

    fn interrupted(update: &InterruptedUpdate, cx: &App) -> Div {
        let id = update.id;
        let title = format!("Updating {} was interrupted", update.item_name);
        let resume = Button::new(("decide", id.0.as_u128() as u64))
            .label(way_in(update))
            .accessibility_label(format!("{}: {}", way_in(update).trim_end_matches('…'), update.item_name))
            .slim()
            .on_click(move |_, window, cx| nav::open_dialog(Dialog::Recovery(id), window, cx));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(dp(6.0))
            .child(div().w_full().flex().child(marked(tokens(cx).warning, title)))
            .child(resume)
    }

    fn content(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let body = div().flex().flex_col().gap(dp(16.0));
        let store = crate::app::store(cx);
        let jobs = match store.read(cx).jobs() {
            Loadable::Loading => return body.child(SkeletonRows::new(3)),
            Loadable::Failed(failure) => {
                let notice = ErrorNotice::new("activity-error", failure.clone());
                let store = store.clone();
                return body.child(notice.on_retry(move |_, cx| store.update(cx, |store, cx| store.reload(cx))));
            }
            Loadable::Ready(jobs) => jobs.clone(),
        };
        let interrupted = store.read(cx).interrupted();
        let model = model::build(&jobs);
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.extend(model.running.iter().map(|job| self.running(job, cx).test_support().into_any_element()));
        rows.extend(interrupted.iter().map(|update| Self::interrupted(update, cx).into_any_element()));
        rows.extend(model.failed.iter().map(|job| self.failed(job, cx).test_support().into_any_element()));
        let today = local_day(now());
        let mut day = None;
        for job in model.done.iter().take(HISTORY_SHOWN) {
            let ended = local_day(job.finished.unwrap_or(job.started));
            if day != Some(ended) {
                day = Some(ended);
                let label = div().text_small().text_color(tokens(cx).fg_muted).child(day_label(ended, today));
                rows.push(label.into_any_element());
            }
            rows.push(self.finished(job, window, cx).test_support().into_any_element());
        }
        if rows.is_empty() {
            rows.push(muted("Nothing is running".to_string(), cx).into_any_element());
        }
        let clear = (!model.done.is_empty() || !model.failed.is_empty()).then(|| {
            let clear = cx.listener(|panel, _, window, cx| panel.clear(window, cx));
            // In line with the text above it, not with its own padding.
            div()
                .flex()
                .ml(dp(-8.0))
                .child(Button::new("clear-finished").ghost().slim().label("Clear finished").on_click(clear))
        });
        body.children(rows).children(clear)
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
        .child(div().flex_none().h(dp(20.0)).flex().items_center().child(dot(color)))
        .child(div().flex_1().min_w_0().text_item_name().child(title))
}

fn small_button(prefix: &'static str, id: JobId, icon: IconName) -> Button {
    Button::new(row_key(prefix, id)).ghost().flex_none().icon(icon).h(dp(28.0)).w(dp(28.0)).px(dp(0.0))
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

impl Render for ActivityPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.content(window, cx);
        div().id("activity").size_full().overflow_y_scrollbar().child(div().px(dp(16.0)).pb(dp(16.0)).child(content))
    }
}
