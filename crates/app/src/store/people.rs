//! Friends, groups and what is offered, read together: wherever a person is named,
//! the page needs more than one of these to say what is true.

use udm_api::{Audience, Backend, DeviceId, Friend, GroupInfo, IncomingOffer, IssuedInvitation, Offer, Result};

#[derive(Debug, Clone, Default)]
pub struct People {
    /// Blocked ones too.
    pub friends: Vec<Friend>,
    pub groups: Vec<GroupInfo>,
    /// What was offered from here, the newest first.
    pub offers: Vec<Offer>,
    /// What others offer to this PC, the newest first.
    pub incoming: Vec<IncomingOffer>,
    /// The newest first, used ones too.
    pub invitations: Vec<IssuedInvitation>,
}

/// An invitation from here that somebody has just used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedInvitation {
    pub by: String,
    /// The group they are in now; `None` for a friend.
    pub group: Option<String>,
    /// The version that they are offered with it.
    pub offered: Option<String>,
}

impl People {
    /// The invitations that were open `before` and are used now.
    pub(super) fn used_since(&self, before: &Self) -> Vec<UsedInvitation> {
        let was_open = |id| before.invitations.iter().any(|one| one.id == id && one.used_by.is_none());
        let used = self.invitations.iter().filter_map(|one| Some((one, one.used_by.as_ref()?)));
        used.filter(|(one, _)| was_open(one.id))
            .map(|(one, by)| {
                let theirs = |with: &Audience| matches!(with, Audience::Friend { id, .. } if *id == by.id);
                let offer = self.offers.iter().find(|offer| offer.audience.iter().any(theirs));
                UsedInvitation {
                    by: by.name.clone(),
                    group: one.group.as_ref().map(|(_, name)| name.clone()),
                    offered: offer.map(|offer| offer.version.title().to_string()),
                }
            })
            .collect()
    }

    pub(super) fn read(backend: &dyn Backend) -> Result<Self> {
        Ok(Self {
            friends: backend.friends()?,
            groups: backend.groups()?,
            offers: backend.offers()?,
            incoming: backend.incoming_offers()?,
            invitations: backend.invitations()?,
        })
    }

    /// Somebody to offer something to, or somebody who was invited and may still
    /// come.
    pub fn is_anybody(&self) -> bool {
        self.friends.iter().any(|friend| !friend.blocked)
            || !self.groups.is_empty()
            || self.invitations.iter().any(|invitation| invitation.used_by.is_none())
    }

    /// The names of everybody one knows except `id`.
    pub fn others(&self, id: DeviceId) -> impl Iterator<Item = &str> {
        let friends = self.friends.iter().map(|friend| (friend.id, friend.name.as_str()));
        let members = self.groups.iter().flat_map(|group| &group.members).filter(|member| !member.is_me);
        let members = members.map(|member| (member.device, member.name.as_str()));
        friends.chain(members).filter(move |(known, _)| *known != id).map(|(_, name)| name)
    }

    /// The usual case of somebody who uses UDM alone.
    pub(super) fn is_empty(&self) -> bool {
        self.friends.is_empty()
            && self.groups.is_empty()
            && self.offers.is_empty()
            && self.incoming.is_empty()
            && self.invitations.is_empty()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` macro would shadow Rust's.
    use super::People;
    use udm_api::{Backend as _, Role};

    use crate::cli::DemoState;
    use crate::demo::DemoBackend;

    #[test]
    fn an_invitation_counts_as_used_once() {
        let backend = DemoBackend::manual(DemoState::Full);
        backend.create_invitation(None, Role::Member).expect("made");
        let before = People::read(&backend).expect("read");
        assert!(before.used_since(&People::default()).is_empty(), "what was used before the start is no news");

        let mut after = before.clone();
        let (friend, open) = (&before.friends[0], after.invitations.iter_mut().find(|one| one.used_by.is_none()));
        open.expect("an open one").used_by =
            Some(udm_api::PeerRef { id: friend.id, name: friend.name.clone(), presence: friend.presence });
        let used = after.used_since(&before);
        assert_eq!(used.len(), 1);
        assert_eq!((used[0].by.as_str(), used[0].group.as_deref()), (friend.name.as_str(), None));
        assert!(after.used_since(&after).is_empty(), "told once");
    }
}
