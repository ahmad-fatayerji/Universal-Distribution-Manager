//! One dialog at a time, each a view entity with a fixed constructor. The
//! shell opens them from [`Dialog`]; see the crate README for how to fill one.

pub mod accept_invitation;
pub mod cleanup;
pub mod group;
pub mod invite;
pub mod link_item;
pub mod relate;
pub mod share;
pub mod version_info;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::*;

use crate::flows;
use crate::nav::Dialog;
use crate::theme::{dp, tokens};

pub trait DialogView: Render + Sized {
    fn title(&self, cx: &App) -> SharedString;

    /// The button row, rebuilt with the view. By default just *Close*. Always
    /// offer a way out here: there is no other close button.
    fn footer(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
        crate::ui::dialog_footer(None, [close_button("Close")])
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

/// A button that closes the open dialog.
pub fn close_button(label: &'static str) -> Button {
    Button::new("close-dialog").label(label).on_click(|_, window, cx| window.close_dialog(cx))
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
        dialog
            .title(title)
            .bg(tokens(cx).raised)
            .w(width)
            .overlay_closable(false)
            .close_button(false)
            // The library sets the title close to the text below it.
            .child(div().pt(dp(8.0)).child(crate::ui::fade_when_more(view.clone())))
            .footer(footer)
            .on_ok(move |_, window, cx| {
                confirmed.update(cx, |view, cx| view.confirm(window, cx));
                false
            })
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
        Dialog::Preview(source) => show!(flows::preview::PreviewDialog, source),
        Dialog::Progress(job) => show!(flows::progress::ProgressDialog, job),
        Dialog::Recovery(transaction) => show!(flows::recovery::RecoveryDialog, transaction),
        Dialog::PatchCreate { item, file_list } => {
            show!(flows::patch_create::PatchCreateDialog, item, file_list)
        }
        Dialog::PatchOpen { file } => show!(flows::patch_open::PatchOpenDialog, file),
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
        Dialog::Shortcuts => show!(crate::pages::settings::ShortcutsDialog),
    }
}
