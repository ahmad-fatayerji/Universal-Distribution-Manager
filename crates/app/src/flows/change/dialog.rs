//! The decision about a change: the title says what it is, the buttons are below.

use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use udm_api::UpdateSource;

use super::{Change, Host, Started};
use crate::dialogs::DialogView;
use crate::ui::{answer_footer, dialog_body};

pub struct ChangeDialog {
    change: Entity<Change>,
    _started: Subscription,
}

impl ChangeDialog {
    pub fn new(source: UpdateSource, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let change = cx.new(|cx| Change::new(source, Host::Dialog, window, cx));
        Self::about(change, window, cx)
    }

    /// The decision about a change that a page shows.
    pub fn about(change: Entity<Change>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The page shows the work.
        let _started = cx.subscribe_in(&change, window, |_, _, _: &Started, window, cx| window.close_all_dialogs(cx));
        Self { change, _started }
    }
}

impl DialogView for ChangeDialog {
    fn title(&self, cx: &App) -> SharedString {
        self.change.read(cx).title()
    }

    fn holds_work(&self, cx: &App) -> bool {
        self.change.read(cx).holds_work()
    }

    fn footer(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (refused, buttons) = self.change.update(cx, |change, cx| (change.refusal(cx), change.buttons(cx)));
        answer_footer(refused, None, buttons, cx)
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change.update(cx, |change, cx| change.confirm(window, cx));
    }

    fn initial_focus(&self, cx: &App) -> Option<FocusHandle> {
        // What a page has compared already can be decided at once.
        let change = self.change.read(cx);
        Some(change.safe_primary().unwrap_or_else(|| change.dismiss.clone()))
    }
}

impl Render for ChangeDialog {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        dialog_body().child(self.change.clone())
    }
}
