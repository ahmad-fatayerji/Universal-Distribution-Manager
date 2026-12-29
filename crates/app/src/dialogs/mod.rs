//! One dialog at a time, each a view entity with a fixed constructor. The
//! shell opens them from [`Dialog`]; see the crate README for how to fill one.

pub mod accept_invitation;
pub mod cleanup;
pub mod group;
pub mod invite;
pub mod profile;
pub mod relate;
pub mod settings;
pub mod share;
pub mod shortcuts;
pub mod version_info;

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::flows;
use crate::nav::Dialog;
use crate::theme::dp;
use crate::ui::{ButtonExt as _, IconButton, dialog_title};

pub trait DialogView: Render + Sized {
    fn title(&self, cx: &App) -> SharedString;

    /// Whether there is a button row.
    const HAS_FOOTER: bool = true;

    /// The same for one that has buttons only at some of its steps.
    fn has_footer(&self) -> bool {
        Self::HAS_FOOTER
    }

    /// Whether there is an X beside the title: where no button leads out.
    const HAS_CLOSE: bool = !Self::HAS_FOOTER;

    /// Whether the view draws everything up to the edges itself, with its title
    /// and the X, and scrolls by itself.
    const FILLS: bool = false;

    /// Something typed or chosen, or a comparison that is running, would be lost
    /// if the dialog closed. A click beside it then does nothing, and what is
    /// opened from outside waits.
    fn holds_work(&self, _cx: &App) -> bool {
        false
    }

    /// The button row, rebuilt with the view.
    fn footer(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
        Empty.into_any_element()
    }

    /// Enter was pressed outside a button. Do the primary action unless it is
    /// destructive or not possible yet.
    fn confirm(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// Has the focus when the dialog opens; otherwise the first control has it.
    /// A dialog without a field should name its primary button here (created with
    /// `Button::track_focus`), or Enter would press the button that comes first,
    /// which is *Cancel*.
    fn initial_focus(&self, _cx: &App) -> Option<FocusHandle> {
        None
    }

    /// Width in pixels at normal text size: 460 for a question, 560 for a form or
    /// a list.
    fn width(&self) -> f32 {
        460.0
    }
}

/// A button that leaves a form: it closes the open dialog, or leaves the page
/// that holds the form.
pub fn close_button(label: &'static str) -> Button {
    Button::new("close-dialog").caption(label).on_click(|_, window, cx| {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
        } else {
            crate::nav::back(window, cx);
        }
    })
}

/// The X of a dialog.
pub fn close_cross() -> IconButton {
    IconButton::new("dialog-close", IconName::X, "Close dialog").on_click(|_, window, cx| window.close_dialog(cx))
}

/// The dialog on screen, as far as the window has to know it.
pub struct Opened {
    holds_work: Rc<dyn Fn(&App) -> bool>,
    /// Kept a moment longer than the dialog: what is typed in a field of the
    /// settings is taken when the focus leaves it, which it does by closing.
    pub view: AnyView,
}

impl Opened {
    pub fn holds_work(&self, cx: &App) -> bool {
        (self.holds_work)(cx)
    }
}

/// The library draws open dialogs with every frame of the window, so the builder
/// below only puts together what the view has ready.
fn show<V: DialogView>(view: Entity<V>, window: &mut Window, cx: &mut App) -> Opened {
    let first = view.read(cx).initial_focus(cx);
    let asked = view.clone();
    let opened = Opened { holds_work: Rc::new(move |cx| asked.read(cx).holds_work(cx)), view: view.clone().into() };
    window.open_dialog(cx, move |dialog, window, cx| {
        let shown = view.read(cx);
        let (title, holds_work) = (shown.title(cx), shown.holds_work(cx));
        let width = dp(shown.width()).to_pixels(window.rem_size());
        let has_footer = shown.has_footer();
        let footer = has_footer.then(|| view.update(cx, |view, cx| view.footer(window, cx)));
        let confirmed = view.clone();
        let dialog = crate::ui::dialog_frame(dialog, holds_work, window, cx).w(width).on_ok(move |_, window, cx| {
            confirmed.update(cx, |view, cx| view.confirm(window, cx));
            false
        });
        if V::FILLS {
            return dialog.p(px(0.0)).child(view.clone());
        }
        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(dp(16.0))
            .child(dialog_title(title))
            .children((V::HAS_CLOSE || !has_footer).then(close_cross));
        dialog
            .title(heading)
            // The library sets the title close to the text below it.
            .child(div().pt(dp(8.0)).child(crate::ui::fade_when_more(view.clone())))
            .when_some(footer, |dialog, footer| dialog.footer(footer))
    });
    if let Some(first) = first {
        first.focus(window, cx);
    }
    opened
}

/// Central registration: every [`Dialog`] and the view that shows it.
pub fn open(dialog: Dialog, window: &mut Window, cx: &mut App) -> Opened {
    macro_rules! show {
        ($view:ty $(, $argument:expr)*) => {{
            let view = cx.new(|cx| <$view>::new($($argument,)* window, cx));
            show(view, window, cx)
        }};
    }
    match dialog {
        Dialog::AddFolder { path } => show!(flows::add_folder::AddFolderDialog, path),
        Dialog::Preview(source) => show!(flows::change::ChangeDialog, source),
        Dialog::Decide(change) => {
            let view = cx.new(|cx| flows::change::ChangeDialog::about(change, window, cx));
            show(view, window, cx)
        }
        Dialog::Progress(job) => show!(flows::progress::ProgressDialog, job),
        Dialog::Recovery(transaction) => show!(flows::recovery::RecoveryDialog, transaction),
        Dialog::ImportAddon { file, item } => {
            let view = cx.new(|cx| flows::import_addon::ImportAddonDialog::opened(file, item, window, cx));
            show(view, window, cx)
        }
        Dialog::NewAddon { item, profile } => show!(flows::import_addon::ImportAddonDialog, item, profile),
        Dialog::VersionInfo { item, build } => show!(version_info::VersionInfoDialog, item, build),
        Dialog::Relate { item, build } => show!(relate::RelateDialog, item, build),
        Dialog::Share { item, with } => show!(share::ShareDialog, item, with),
        Dialog::Invite { group } => show!(invite::InviteDialog, group),
        Dialog::AcceptInvitation { text } => show!(accept_invitation::AcceptInvitationDialog, text),
        Dialog::Group { id } => show!(group::GroupDialog, id),
        Dialog::LeaveGroup(id) => {
            let view = cx.new(|cx| group::GroupDialog::leaving(id, window, cx));
            show(view, window, cx)
        }
        Dialog::Cleanup { item, back_to } => show!(cleanup::CleanupDialog, item, back_to),
        Dialog::Shortcuts => show!(shortcuts::ShortcutsDialog),
        Dialog::Profile { item, form } => show!(profile::ProfileDialog, item, form),
        Dialog::Settings(section) => show!(settings::SettingsDialog, section),
    }
}
