//! A change in a dialog: the title says what it is, the buttons are below.

use gpui_kit::*;
use udm_api::UpdateSource;

use super::{Change, Host};
use crate::dialogs::DialogView;
use crate::ui::{answer_footer, dialog_body};

pub struct ChangeDialog {
    change: Entity<Change>,
}

impl ChangeDialog {
    pub fn new(source: UpdateSource, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self { change: cx.new(|cx| Change::new(source, Host::Dialog, window, cx)) }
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
        Some(self.change.read(cx).dismiss.clone())
    }
}

impl Render for ChangeDialog {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        dialog_body().child(self.change.clone())
    }
}
