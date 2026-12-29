//! Making an invitation, with sharing turned on and a version offered to whoever
//! uses it if that is wanted: one step for the user, so either all of it happens or
//! nothing. And the message around it, which tells its reader what to do.

use gpui_kit::{App, ClipboardItem};
use udm_api::{Backend, BuildId, CollectionId, GroupId, Invitation, OfferRequest, Result, Role};

/// What whoever is invited can get at once.
#[derive(Debug, Clone)]
pub struct Offered {
    pub item: CollectionId,
    pub build: BuildId,
    /// Versions that it is newer than, as in [`OfferRequest`].
    pub follows: Vec<BuildId>,
    pub text: Option<String>,
}

/// Whom the invitation is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Into {
    Friends,
    Group(GroupId, Role),
}

/// Blocks. `name` is what the other person will read, if it was asked for here.
/// Only an invitation for a friend can bring an offer along.
pub fn invite(backend: &dyn Backend, into: Into, name: Option<&str>, offered: Option<Offered>) -> Result<Invitation> {
    let before = backend.settings()?;
    let made = (|| {
        if let Some(name) = name {
            backend.set_display_name(name)?;
        }
        let invitation = match into {
            Into::Friends => backend.create_invitation(None, Role::Member)?,
            Into::Group(group, role) => backend.create_invitation(Some(group), role)?,
        };
        if let Some(Offered { item, build, follows, text }) = offered {
            let request = OfferRequest {
                item,
                build,
                audience: Vec::new(),
                invitation: Some(invitation.id),
                follows,
                text,
                allow_uploads: true,
            };
            backend.offer(request).inspect_err(|_| {
                // Nobody has it yet. If this fails too it is worth nothing to anybody
                // and expires by itself.
                let _ = backend.withdraw_invitation(invitation.id);
            })?;
        }
        Ok(invitation)
    })();
    if made.is_err() && !before.sharing_enabled {
        // What went wrong is worth more to the user than that this did as well.
        let _ = backend
            .settings()
            .and_then(|now| backend.save_settings(udm_api::Settings { sharing_enabled: false, ..now }));
    }
    made
}

/// The invitation on the clipboard, in a message that says what to do with it. It
/// is never shown: nobody can read or type it.
pub fn copy(invitation: &Invitation, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(message(&invitation.text)));
}

fn message(invitation: &str) -> String {
    format!("Get versions of my folders with UDM. Open UDM, choose Add folder, then Paste invitation:\n{invitation}")
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use udm_api::{Backend as _, BuildId, InvitationStanding, OfferState, Settings};

    use super::{Into, Offered, invite, message};
    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    /// The installed version of the first sample folder.
    fn installed(backend: &DemoBackend) -> Offered {
        let item = backend.library().expect("sample library")[0].id;
        let versions = backend.versions(item).expect("sample versions");
        let build = versions.iter().find(|version| version.is_current).expect("one is installed").build;
        Offered { item, build, follows: Vec::new(), text: None }
    }

    #[test]
    fn one_step_turns_sharing_on_invites_and_offers() {
        let backend = DemoBackend::manual(DemoState::Private);
        assert!(!backend.settings().expect("settings").sharing_enabled);
        let made = invite(&backend, Into::Friends, Some("Laptop"), Some(installed(&backend))).expect("made");
        assert!(backend.settings().expect("settings").sharing_enabled);
        assert_eq!(backend.my_device().expect("this device").display_name, "Laptop");
        let waits = |backend: &DemoBackend| {
            backend.offers().expect("offers").iter().any(|offer| offer.invitation == Some(made.id))
        };
        assert!(waits(&backend));
        // What the friend gets is a whole message, and UDM finds the invitation in it.
        let found = backend.inspect_invitation(&message(&made.text)).expect("an invitation");
        assert_eq!(found.standing, InvitationStanding::Own);
        backend.advance(120.0);
        assert!(!waits(&backend), "used, so the offer is that friend's now");
        let offers = backend.offers().expect("offers");
        assert!(offers.iter().flat_map(|offer| &offer.people).any(|person| person.state != OfferState::NotReached));
    }

    #[test]
    fn what_fails_leaves_nothing_behind() {
        let backend = DemoBackend::manual(DemoState::Private);
        let gone = Offered { build: BuildId([9; 32]), ..installed(&backend) };
        let before = backend.invitations().expect("invitations").len();
        assert!(invite(&backend, Into::Friends, None, Some(gone.clone())).is_err());
        assert!(!backend.settings().expect("settings").sharing_enabled);
        assert_eq!(backend.invitations().expect("invitations").len(), before);
        // Whoever shares already goes on sharing.
        backend.save_settings(Settings { sharing_enabled: true, ..backend.settings().expect("settings") }).expect("on");
        assert!(invite(&backend, Into::Friends, None, Some(gone)).is_err());
        assert!(backend.settings().expect("settings").sharing_enabled);
    }
}
