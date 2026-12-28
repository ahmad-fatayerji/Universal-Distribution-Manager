//! Friends, groups and what is offered, read together: wherever a person is named,
//! the page needs more than one of these to say what is true.

use udm_api::{Backend, DeviceId, Friend, GroupInfo, IncomingOffer, IssuedInvitation, Offer, Result};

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

impl People {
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
