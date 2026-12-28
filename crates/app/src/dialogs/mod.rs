//! One dialog at a time, each a view entity with a fixed constructor. The
//! shell opens them from [`Dialog`]; see the crate README for how to fill one.

pub mod accept_invitation;
pub mod cleanup;
pub mod group;
pub mod invite;
pub mod link_item;
pub mod relate;
pub mod settings;
pub mod share;
pub mod shortcuts;
pub mod version_info;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

use crate::flows;
use crate::nav::Dialog;
use crate::theme::dp;
use crate::ui::{IconButton, dialog_title};

pub trait DialogView: Render + Sized {
    fn title(&self, cx: &App) -> SharedString;

    /// Whether there is a button row. Without one the X in the title row and
    /// Escape are the ways out, which every dialog has.
    const HAS_FOOTER: bool = true;

    /// Whether the view goes to the edges below the title row and scrolls by itself.
    const FILLS: bool = false;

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

    /// Width in pixels at normal text size.
    fn width(&self) -> f32 {
        480.0
    }
}

/// A button that leaves a form: it closes the open dialog, or the tab that holds
/// the form.
pub fn close_button(label: &'static str) -> Button {
    Button::new("close-dialog").label(label).on_click(|_, window, cx| {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
        } else {
            crate::nav::close_tab(window, cx);
        }
    })
}

/// The library draws open dialogs with every frame of the window, so the builder
/// below only puts together what the view has ready.
fn show<V: DialogView>(view: Entity<V>, window: &mut Window, cx: &mut App) {
    let first = view.read(cx).initial_focus(cx);
    window.open_dialog(cx, move |dialog, window, cx| {
        let title = view.read(cx).title(cx);
        let width = dp(view.read(cx).width()).to_pixels(window.rem_size());
        let footer = view.update(cx, |view, cx| view.footer(window, cx));
        let confirmed = view.clone();
        let heading = div().flex().items_center().justify_between().gap(dp(16.0)).child(dialog_title(title)).child(
            IconButton::new("dialog-close", IconName::X, "Close dialog")
                .on_click(|_, window, cx| window.close_dialog(cx)),
        );
        let dialog = crate::ui::dialog_frame(dialog, cx).title(heading).w(width);
        let dialog = match V::FILLS {
            true => dialog.pb(px(0.0)).child(div().mx(dp(-24.0)).child(view.clone())),
            // The library sets the title close to the text below it.
            false => dialog.child(div().pt(dp(8.0)).child(crate::ui::fade_when_more(view.clone()))),
        };
        let dialog = dialog.on_ok(move |_, window, cx| {
            confirmed.update(cx, |view, cx| view.confirm(window, cx));
            false
        });
        if V::HAS_FOOTER { dialog.footer(footer) } else { dialog }
    });
    if let Some(first) = first {
        first.focus(window, cx);
    }
}

/// Central registration: every [`Dialog`] and the view that shows it.
pub fn open(dialog: Dialog, window: &mut Window, cx: &mut App) {
    macro_rules! show {
        ($view:ty $(, $argument:expr)*) => {{
            let view = cx.new(|cx| <$view>::new($($argument,)* window, cx));
            show(view, window, cx)
        }};
    }
    match dialog {
        Dialog::AddFolder { path } => show!(flows::add_folder::AddFolderDialog, path),
        Dialog::Preview(source) => show!(flows::change::ChangeDialog, source),
        Dialog::Progress(job) => show!(flows::progress::ProgressDialog, job),
        Dialog::Recovery(transaction) => show!(flows::recovery::RecoveryDialog, transaction),
        Dialog::Settings(section) => show!(settings::SettingsDialog, section),
        Dialog::ImportAddon { file, item } => {
            let view = cx.new(|cx| flows::import_addon::ImportAddonDialog::opened(file, item, window, cx));
            show(view, window, cx)
        }
        Dialog::NewAddon { item, profile } => show!(flows::import_addon::ImportAddonDialog, item, profile),
        Dialog::VersionInfo { item, build } => show!(version_info::VersionInfoDialog, item, build),
        Dialog::Relate { item, build } => show!(relate::RelateDialog, item, build),
        Dialog::Share { item } => show!(share::ShareDialog, item),
        Dialog::Invite { group } => show!(invite::InviteDialog, group),
        Dialog::AcceptInvitation { text } => show!(accept_invitation::AcceptInvitationDialog, text),
        Dialog::Group { id } => show!(group::GroupDialog, id),
        Dialog::LinkItem { collection } => show!(link_item::LinkItemDialog, collection),
        Dialog::Cleanup { item, back_to } => show!(cleanup::CleanupDialog, item, back_to),
        Dialog::Shortcuts => show!(shortcuts::ShortcutsDialog),
    }
}
