//! Ways to call the backend from a view. None of them blocks the UI thread, and
//! errors arrive as a [`Failure`] in plain words.

use gpui_kit::{App, AppContext as _, Context, Task, Window};
use udm_api::{Backend, Failure};

pub(super) fn call<T>(
    backend: &dyn Backend,
    work: impl FnOnce(&dyn Backend) -> udm_api::Result<T>,
) -> Result<T, Failure> {
    work(backend).map_err(|error| udm_api::explain::failure(&error))
}

/// Calls the backend and hands the result to the view. Keep the returned task in
/// the view: dropping it, or replacing it by a newer one, forgets the result, so
/// an answer that is no longer wanted can never overwrite a newer one.
pub fn run<V: 'static, T: Send + 'static>(
    cx: &mut Context<V>,
    work: impl FnOnce(&dyn Backend) -> udm_api::Result<T> + Send + 'static,
    done: impl FnOnce(&mut V, Result<T, Failure>, &mut Context<V>) + 'static,
) -> Task<()> {
    let backend = crate::app::backend(cx);
    cx.spawn(async move |view, cx| {
        let result = cx.background_spawn(async move { call(backend.as_ref(), work) }).await;
        let _ = view.update(cx, |view, cx| done(view, result, cx));
    })
}

/// [`run`] for callbacks that need the window.
pub fn run_in<V: 'static, T: Send + 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    work: impl FnOnce(&dyn Backend) -> udm_api::Result<T> + Send + 'static,
    done: impl FnOnce(&mut V, Result<T, Failure>, &mut Window, &mut Context<V>) + 'static,
) -> Task<()> {
    let backend = crate::app::backend(cx);
    cx.spawn_in(window, async move |view, cx| {
        let result = cx.background_spawn(async move { call(backend.as_ref(), work) }).await;
        let _ = view.update_in(cx, |view, window, cx| done(view, result, window, cx));
    })
}

/// A one-off action from a button that belongs to no view, e.g. "start this job,
/// then show its progress". A failure becomes a notice that stays until dismissed.
pub fn perform_then<T: Send + 'static>(
    window: &mut Window,
    cx: &mut App,
    work: impl FnOnce(&dyn Backend) -> udm_api::Result<T> + Send + 'static,
    then: impl FnOnce(T, &mut Window, &mut App) + 'static,
) {
    let backend = crate::app::backend(cx);
    window
        .spawn(cx, async move |cx| {
            let result = cx.background_spawn(async move { call(backend.as_ref(), work) }).await;
            let _ = cx.update(|window, cx| match result {
                Ok(value) => then(value, window, cx),
                Err(failure) => crate::ui::toast_failure(window, cx, &failure),
            });
        })
        .detach();
}

/// [`perform_then`] with nothing more to do than an optional short confirmation.
pub fn perform<T: Send + 'static>(
    window: &mut Window,
    cx: &mut App,
    confirmation: Option<&'static str>,
    work: impl FnOnce(&dyn Backend) -> udm_api::Result<T> + Send + 'static,
) {
    perform_then(window, cx, work, move |_, window, cx| {
        if let Some(text) = confirmation {
            crate::nav::report(text, window, cx);
        }
    });
}
