//! Transfers: what is moving now, what needs a decision, and what happened.
//! The page is one virtual list. Active transfers follow their own progress, so
//! a tick never rebuilds it.

mod card;
mod model;
mod rows;
#[cfg(test)]
mod tests;
mod words;

use std::collections::{HashMap, HashSet};

use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;
use udm_api::{Backend, CollectionId, JobId, UnixTime};

use self::card::TransferCard;
use self::model::{Ledger, Model, Row};
use crate::nav::{self, Destination};
use crate::store::{Loadable, StoreEvent, run_in};
use crate::theme::dp;
use crate::ui::{
    EmptyState, ErrorNotice, PageHeader, SkeletonRows, day_label, local_day, local_offset_seconds, long_page,
    page_body, toast_failure,
};

pub struct TransfersPage {
    model: Model,
    list: ListState,
    /// For the page while it is not a list: loading, empty or failed.
    scroll: ScrollHandle,
    cards: HashMap<JobId, Entity<TransferCard>>,
    /// The folders in the library, to know which ones can be shown.
    known: HashSet<CollectionId>,
    /// Failed jobs that show their technical details.
    details: HashSet<JobId>,
    /// One per row: the list keeps drawing the row that has the focus.
    handles: Vec<FocusHandle>,
    clearing: Option<Task<()>>,
    /// Jobs that are being started again or removed.
    acting: HashMap<JobId, Task<()>>,
    /// Has taken the place of one that was tried again. The focus goes there as
    /// soon as it is listed.
    replacement: Option<JobId>,
    _subscription: Subscription,
}

fn now() -> UnixTime {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs() as UnixTime)
}

impl TransfersPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = crate::app::store(cx);
        let _subscription = cx.subscribe_in(&store, window, |page, _, event: &StoreEvent, window, cx| match event {
            StoreEvent::Library => {
                page.read_library(cx);
                // Interrupted updates come with the library.
                page.rebuild(cx);
            }
            // Not `Job`: cards follow their own progress.
            StoreEvent::Jobs => {
                page.rebuild(cx);
                page.focus_replacement(window, cx);
            }
            _ => {}
        });
        let mut page = Self {
            model: Model::default(),
            list: ListState::new(0, ListAlignment::Top, px(100.0)),
            scroll: ScrollHandle::new(),
            cards: HashMap::new(),
            known: HashSet::new(),
            details: HashSet::new(),
            handles: Vec::new(),
            clearing: None,
            acting: HashMap::new(),
            replacement: None,
            _subscription,
        };
        page.read_library(cx);
        page.rebuild(cx);
        page
    }

    fn read_library(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let library = store.read(cx).library().ready();
        self.known = library.map_or_else(HashSet::new, |items| items.iter().map(|item| item.id).collect());
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let store = crate::app::store(cx);
        let finished = store.read(cx).jobs().ready().map_or_else(Vec::new, |jobs| Ledger::entries(jobs));
        let totals = cx.default_global::<Ledger>().count(&finished);
        let store = store.read(cx);
        let jobs = store.jobs().ready().map_or(&[][..], Vec::as_slice);
        let model = model::build(jobs, &store.interrupted(), totals, local_offset_seconds);
        if let Some((range, count)) = model::changed_range(&self.model.rows, &model.rows) {
            let added: Vec<_> = (0..count).map(|_| cx.focus_handle()).collect();
            self.list.splice_focusable(range.clone(), added.iter().map(|handle| Some(handle.clone())));
            self.handles.splice(range, added);
        }
        self.cards.retain(|id, _| model.active.contains(id));
        self.model = model;
        cx.notify();
    }

    fn toggle_details(&mut self, id: JobId, cx: &mut Context<Self>) {
        if !self.details.remove(&id) {
            self.details.insert(id);
        }
        if let Some(at) = self.model.rows.iter().position(|row| *row == Row::Failed(id)) {
            self.list.remeasure_items(at..at + 1);
        }
        cx.notify();
    }

    fn clear_finished(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clearing = Some(run_in(
            window,
            cx,
            |backend| backend.clear_finished_jobs(),
            |page, cleared, window, cx| {
                page.clearing = None;
                if let Err(failure) = cleared {
                    toast_failure(window, cx, &failure);
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    fn retry(&mut self, id: JobId, window: &mut Window, cx: &mut Context<Self>) {
        self.act(id, move |backend| backend.retry_job(id).map(Some), window, cx);
    }

    fn dismiss(&mut self, id: JobId, window: &mut Window, cx: &mut Context<Self>) {
        // The focus goes on to a neighbour, or the keyboard would start over.
        let rows = &self.model.rows;
        let beside = rows.iter().position(|row| row.job() == Some(id)).and_then(|at| {
            let alike = |beside: &Row| match rows[at] {
                Row::Done { .. } => matches!(beside, Row::Done { .. }),
                _ => matches!(beside, Row::Failed(_) | Row::Interrupted(_)),
            };
            [at + 1, at.wrapping_sub(1)].into_iter().find(|at| rows.get(*at).is_some_and(alike))
        });
        if let Some(handle) = beside.and_then(|at| self.handles.get(at)) {
            handle.focus(window, cx);
        }
        self.act(id, move |backend| backend.dismiss_job(id).map(|()| None), window, cx);
    }

    /// Shows the job that was started instead of a failed one, which may be above
    /// what can be seen, and lets the keyboard go on there.
    fn focus_replacement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.replacement else { return };
        let Some(at) = self.model.rows.iter().position(|row| row.job() == Some(id)) else { return };
        self.replacement = None;
        self.list.scroll_to_reveal_item(at);
        self.handles[at].focus(window, cx);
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

    /// Moves the focus to the next or previous finished transfer.
    fn step(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.handles.iter().position(|handle| handle.is_focused(window)) else { return };
        let mut at = from;
        while let Some(next) = at.checked_add_signed(step).filter(|next| *next < self.model.rows.len()) {
            at = next;
            match self.model.rows[at] {
                Row::Done { .. } => return self.handles[at].focus(window, cx),
                Row::Day(_) => {}
                _ => return,
            }
        }
    }

    fn header(&self, status: String, cx: &mut Context<Self>) -> PageHeader {
        let header = PageHeader::new("Transfers").status(status);
        if self.model.finished == 0 {
            return header;
        }
        header.action(
            Button::new("clear-finished")
                .label("Clear finished")
                .h(dp(36.0))
                .tooltip("Takes finished and failed transfers off this list. Your files stay as they are.")
                .disabled(self.clearing.is_some())
                .on_click(cx.listener(|page, _, window, cx| page.clear_finished(window, cx))),
        )
    }

    fn row(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (Some(row), Some(focus)) = (self.model.rows.get(at).copied(), self.handles.get(at).cloned()) else {
            return Empty.into_any_element();
        };
        let store = crate::app::store(cx);
        let known = |id: Option<CollectionId>| id.filter(|id| self.known.contains(id));
        let content = match row {
            Row::Top => self.header(self.model.status(), cx).into_any_element(),
            Row::Heading(group) => rows::heading(group.title()),
            Row::Active(id) => self
                .cards
                .entry(id)
                .or_insert_with(|| cx.new(|cx| TransferCard::new(id, cx)))
                .clone()
                .into_any_element(),
            Row::Interrupted(id) => {
                let updates = store.read(cx).interrupted();
                match updates.iter().find(|update| update.id == id) {
                    Some(update) => rows::interrupted(update, known(update.item), cx),
                    None => Empty.into_any_element(),
                }
            }
            Row::Failed(id) => match store.read(cx).job(id).cloned() {
                Some(job) => {
                    let (details, busy) = (self.details.contains(&id), self.acting.contains_key(&id));
                    rows::failed(&job, details, busy, known(job.collection), cx)
                }
                None => Empty.into_any_element(),
            },
            Row::Totals => rows::totals(self.model.totals, cx),
            Row::Day(day) => rows::day(day_label(day, local_day(now())), cx),
            Row::Done { job, first, last } => match store.read(cx).job(job).cloned() {
                Some(sent) => {
                    let (item, busy) = (known(sent.collection), self.acting.contains_key(&job));
                    rows::done(&sent, (first, last), item, busy, &focus, window, cx)
                }
                None => Empty.into_any_element(),
            },
        };
        // The rows of a day's card touch.
        let gap = if matches!(row, Row::Done { last: false, .. }) { 0.0 } else { 8.0 };
        let line = div().w_full().pb(dp(gap)).child(content);
        match row {
            // Has the focus itself.
            Row::Done { .. } => line.into_any_element(),
            _ => line.track_focus(&focus).into_any_element(),
        }
    }
}

impl Render for TransfersPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = crate::app::store(cx);
        let (status, content) = match store.read(cx).jobs() {
            Loadable::Loading => (String::new(), SkeletonRows::new(3).into_any_element()),
            Loadable::Failed(failure) => {
                let notice = ErrorNotice::new("transfers-error", failure.clone());
                let store = store.clone();
                let notice = notice.on_retry(move |_, cx| store.update(cx, |store, cx| store.reload(cx)));
                (String::new(), notice.into_any_element())
            }
            Loadable::Ready(_) if self.model.rows.is_empty() => {
                let to_library = Button::new("to-library")
                    .label("Go to Library")
                    .on_click(|_, window, cx| nav::go(Destination::Library.page(), window, cx));
                let empty = EmptyState::new(
                    Icons::ArrowDownUp,
                    "Nothing is moving",
                    "What you receive, send and patch appears here.",
                );
                (String::new(), empty.action(to_library).into_any_element())
            }
            Loadable::Ready(_) => {
                return long_page("transfers", &self.list, cx.processor(Self::row)).into_any_element();
            }
        };
        let page = div().flex().flex_col().gap(dp(16.0)).child(self.header(status, cx)).child(content);
        page_body("transfers", &self.scroll, page).into_any_element()
    }
}
