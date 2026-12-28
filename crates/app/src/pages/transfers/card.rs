//! A transfer that is not finished: what it does, how far it is, and its
//! controls. It follows its own job, so that progress redraws nothing else.

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use udm_api::{Backend, JobId, JobInfo, JobKind, JobState};

use super::rows::lane;
use super::words;
use crate::nav::ItemTab;
use crate::store::{StoreEvent, run_in};
use crate::theme::{TextRole as _, dp, tokens};
use crate::ui::{JobProgressBar, Tone, card, percent, show_item, toast_failure};

pub struct TransferCard {
    id: JobId,
    job: Option<JobInfo>,
    /// Pausing, going on or cancelling, until the backend has answered.
    acting: Option<Task<()>>,
    _subscription: Subscription,
}

fn icon(kind: JobKind) -> Icons {
    match kind {
        JobKind::Upload | JobKind::Share => Icons::Upload,
        JobKind::InstallPatch => Icons::PackageOpen,
        JobKind::CreatePatch => Icons::Package,
        _ => Icons::Download,
    }
}

impl TransferCard {
    pub fn new(id: JobId, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscription = cx.subscribe(&store, |card, store, event: &StoreEvent, cx| {
            let news = match event {
                StoreEvent::Job(id) => *id == card.id,
                // The list may have been loaded again; the library decides
                // whether there is a folder to go to.
                StoreEvent::Jobs | StoreEvent::Library => true,
                _ => false,
            };
            if news {
                card.job = store.read(cx).job(card.id).cloned();
                cx.notify();
            }
        });
        let job = store.read(cx).job(id).cloned();
        Self { id, job, acting: None, _subscription }
    }

    fn act(
        &mut self,
        work: impl FnOnce(&dyn Backend) -> udm_api::Result<()> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.acting = Some(run_in(window, cx, work, |card, result, window, cx| {
            card.acting = None;
            if let Err(failure) = result {
                toast_failure(window, cx, &failure);
            }
            cx.notify();
        }));
        cx.notify();
    }

    fn controls(&self, job: &JobInfo, cx: &mut Context<Self>) -> Div {
        let id = job.id;
        let busy = self.acting.is_some();
        let paused = matches!(job.state, JobState::Paused(_));
        let pause = job.can_pause.then(|| {
            let label = if paused { "Resume" } else { "Pause" };
            Button::new("pause")
                .label(label)
                .icon(if paused { Icons::Play } else { Icons::Pause })
                .accessibility_label(format!("{label}: {}", job.subject))
                .disabled(busy)
                .on_click(cx.listener(move |card, _, window, cx| {
                    let work = move |b: &dyn Backend| if paused { b.resume_job(id) } else { b.pause_job(id) };
                    card.act(work, window, cx);
                }))
        });
        let cancel = Button::new("cancel")
            .label("Cancel")
            .accessibility_label(format!("Cancel: {}", job.subject))
            .tooltip(match job.kind {
                JobKind::Upload | JobKind::Share => "Stops sending. Your files stay as they are.",
                _ => "Puts everything back as it was.",
            })
            .disabled(busy || !job.can_cancel)
            .on_click(cx.listener(move |card, _, window, cx| card.act(move |b| b.cancel_job(id), window, cx)));
        div().flex().flex_none().gap(dp(8.0)).children(pause).child(cancel)
    }
}

impl Render for TransferCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(job) = &self.job else { return Empty.into_any_element() };
        let t = tokens(cx);
        let (live, tone) = match &job.state {
            JobState::Running(live) => (Some(live), Tone::Info),
            JobState::Paused(live) => (Some(live), Tone::Neutral),
            _ => (None, Tone::Neutral),
        };
        let running = tone == Tone::Info;
        let (title, step) = (words::title(job), words::step(job));
        let done = live.and_then(|live| live.overall).map(percent).unwrap_or_default();
        let pace = live.filter(|_| running).map(words::pace).unwrap_or_default();
        let described = [&step, &done, &pace].map(String::as_str).into_iter().filter(|part| !part.is_empty());
        let described = format!("{title}. {}", described.collect::<Vec<_>>().join(". "));
        let item = job.collection.filter(|item| crate::app::store(cx).read(cx).item(*item).is_some());
        let numbers = |text: String| div().text_support().tabular().text_color(t.secondary).child(text);
        card(cx)
            .id(("transfer", self.id.0.as_u128() as u64))
            .role(Role::Group)
            .aria_label(described)
            .flex_row()
            .gap(dp(12.0))
            .p(dp(16.0))
            .child(
                div()
                    .flex_none()
                    .h(dp(22.0))
                    .flex()
                    .items_center()
                    .child(Icon::new(icon(job.kind)).size(dp(20.0)).text_color(tone.color(&t))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(dp(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(dp(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(dp(200.0))
                                    .child(div().text_item_name().truncate().child(title))
                                    .child(div().text_support().text_color(t.secondary).child(step)),
                            )
                            .child(self.controls(job, cx)),
                    )
                    .when_some(live, |body, live| {
                        body.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(dp(6.0))
                                .child(JobProgressBar::new("progress", live.overall).tone(tone))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .justify_between()
                                        .gap_x(dp(16.0))
                                        .min_h(dp(19.0))
                                        .child(numbers(done))
                                        .child(numbers(pace)),
                                ),
                        )
                    }),
            )
            .children(item.map(|item| lane(show_item("show-item", item, ItemTab::Overview, &job.subject))))
            .into_any_element()
    }
}
