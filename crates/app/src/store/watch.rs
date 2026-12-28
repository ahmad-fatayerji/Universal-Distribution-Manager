use std::cell::{Cell, RefCell};
use std::mem::{Discriminant, discriminant};
use std::rc::Rc;

use gpui_kit::{Context, Subscription, Window};
use udm_api::{JobId, JobInfo, JobState};

use super::StoreEvent;

/// Follows one job for a dialog that shows its progress or its result. While the
/// watch is alive the shell shows no toast for that job. Drop it to stop.
pub struct JobWatch {
    id: JobId,
    watched: Rc<RefCell<Vec<JobId>>>,
    _store: Subscription,
}

impl JobWatch {
    /// `changed` runs soon with the job as it is, and then after changes: progress,
    /// pausing, and the outcome. The outcome is told exactly once.
    pub fn new<V: 'static>(
        id: JobId,
        window: &mut Window,
        cx: &mut Context<V>,
        changed: impl Fn(&mut V, &JobInfo, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let store = crate::app::store(cx);
        let watched = store.read(cx).watched.clone();
        watched.borrow_mut().push(id);
        let told: Cell<Option<Discriminant<JobState>>> = Cell::new(None);
        let tell = Rc::new(move |view: &mut V, progress: bool, window: &mut Window, cx: &mut Context<V>| {
            let Some(job) = crate::app::store(cx).read(cx).job(id).cloned() else { return };
            let state = Some(discriminant(&job.state));
            // A state is not told twice, however many events announce it.
            if told.replace(state) != state || progress {
                changed(view, &job, window, cx);
            }
        });
        // The job may have finished before anyone could subscribe.
        let first = tell.clone();
        cx.defer_in(window, move |view, window, cx| first(view, false, window, cx));
        let _store = cx.subscribe_in(&store, window, move |view, store, event: &StoreEvent, window, cx| match event {
            StoreEvent::Job(changed) if *changed == id => {
                let running = store.read(cx).job(id).is_some_and(|job| matches!(job.state, JobState::Running(_)));
                tell(view, running, window, cx);
            }
            // The list was loaded again and may hold news of its own.
            StoreEvent::Jobs => tell(view, false, window, cx),
            _ => {}
        });
        Self { id, watched, _store }
    }

    pub fn id(&self) -> JobId {
        self.id
    }
}

impl Drop for JobWatch {
    fn drop(&mut self) {
        let mut watched = self.watched.borrow_mut();
        if let Some(at) = watched.iter().position(|id| *id == self.id) {
            watched.swap_remove(at);
        }
    }
}
