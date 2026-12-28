use std::sync::Arc;

use gpui_kit::{App, AppContext as _, Context, Entity, Subscription};
use udm_api::Backend;

use super::{Loadable, StoreEvent, calls};

type Load<T> = Arc<dyn Fn(&dyn Backend) -> udm_api::Result<T> + Send + Sync>;

/// Data that a page needs beyond what [`super::AppStore`] keeps, e.g. the
/// friends list. It loads in the background, loads again when something it
/// depends on changes, and keeps the old value on screen meanwhile. Share one
/// entity between the views that show it and redraw them with `cx.observe`.
pub struct Loaded<T> {
    value: Loadable<T>,
    load: Load<T>,
    loading: bool,
    /// Something changed during a load, which may have missed it.
    stale: bool,
    _store: Subscription,
}

impl<T: Send + 'static> Loaded<T> {
    /// `depends_on` says after which store events the data has to be read again.
    pub fn new(
        cx: &mut App,
        load: impl Fn(&dyn Backend) -> udm_api::Result<T> + Send + Sync + 'static,
        depends_on: impl Fn(&StoreEvent) -> bool + 'static,
    ) -> Entity<Self> {
        let store = crate::app::store(cx);
        cx.new(|cx| {
            let _store = cx.subscribe(&store, move |loaded: &mut Self, _, event: &StoreEvent, cx| {
                if depends_on(event) {
                    loaded.reload(cx);
                }
            });
            let mut loaded =
                Self { value: Loadable::Loading, load: Arc::new(load), loading: false, stale: false, _store };
            loaded.reload(cx);
            loaded
        })
    }

    pub fn value(&self) -> &Loadable<T> {
        &self.value
    }

    pub fn ready(&self) -> Option<&T> {
        self.value.ready()
    }

    /// Reads the data again, e.g. from a "Try again" button.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.stale = true;
            return;
        }
        self.loading = true;
        if self.value.failure().is_some() {
            self.value.retry();
            cx.notify();
        }
        let backend = crate::app::backend(cx);
        let load = self.load.clone();
        cx.spawn(async move |loaded, cx| {
            let result = cx.background_spawn(async move { calls::call(backend.as_ref(), |b| load(b)) }).await;
            let _ = loaded.update(cx, |loaded, cx| {
                loaded.value = Loadable::from_result(result);
                loaded.loading = false;
                if std::mem::take(&mut loaded.stale) {
                    loaded.reload(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
