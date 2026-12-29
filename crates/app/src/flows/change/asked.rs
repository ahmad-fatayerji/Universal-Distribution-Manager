//! A change asked for with one click on a page: it is compared in the background,
//! goes ahead by itself if nothing can be lost by it, and is decided in the dialog
//! otherwise.

use gpui_kit::{App, AppContext as _, Context, Entity, Subscription, Window};
use udm_api::{Failure, UpdateSource};

use super::{Change, Host, State};
use crate::nav::{self, Dialog};

/// Dropping it before it has begun leaves everything as it is.
pub struct Asked {
    pub source: UpdateSource,
    change: Entity<Change>,
    _changed: Subscription,
}

/// What the page has to do about it.
pub enum Next {
    /// It is compared or about to begin, or the question waits until the page is
    /// in front again.
    Wait,
    /// The job is there, or the dialog has it now.
    Over,
    Failed(Failure),
}

impl Asked {
    /// `changed` is told whenever [`Self::go_on`] may say something else.
    pub fn new<V: 'static>(
        source: UpdateSource,
        window: &mut Window,
        cx: &mut Context<V>,
        changed: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let change = cx.new(|cx| Change::new(source.clone(), Host::Dialog, window, cx));
        let _changed = cx.observe_in(&change, window, move |view, _, window, cx| changed(view, window, cx));
        Self { source, change, _changed }
    }

    /// It is the way back to what was in the folder before another program changed
    /// it, and is called that.
    pub fn going_back(self, cx: &mut App) -> Self {
        self.change.update(cx, |change, _| change.goes_back = true);
        self
    }

    /// The same change for another page, which is told from now on.
    pub fn handed_to<V: 'static>(
        self,
        window: &mut Window,
        cx: &mut Context<V>,
        changed: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        let _changed = cx.observe_in(&self.change, window, move |view, _, window, cx| changed(view, window, cx));
        Self { _changed, ..self }
    }

    /// Makes the change, or asks about it while the page is `in_front`.
    pub fn go_on(&self, in_front: bool, window: &mut Window, cx: &mut App) -> Next {
        let change = self.change.read(cx);
        if let Some(refused) = change.refused() {
            return Next::Failed(refused.clone());
        }
        if change.is_made() {
            return Next::Over;
        }
        match change.state() {
            State::Failed(failure) => Next::Failed(failure.clone()),
            State::Comparing => Next::Wait,
            State::Ready(..) if change.is_starting() => Next::Wait,
            State::Ready(..) if change.goes_ahead() => {
                self.change.update(cx, |change, cx| change.install(window, cx));
                Next::Wait
            }
            State::Ready(..) if !in_front => Next::Wait,
            State::Ready(..) => {
                nav::open_dialog(Dialog::Decide(self.change.clone()), window, cx);
                Next::Over
            }
        }
    }
}
