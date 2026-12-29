//! Invitations in the sample world. Those made here look like real ones and are
//! used by somebody after a while; texts that start with `udm1-` stand for
//! invitations of others.

use udm_api::*;

use super::seed::{self, DAY, NOW, id};
use super::state::{State, not_found};

/// As long as the engine's.
const DAYS: i64 = 7;
/// Characters after `udm1`, about as many as a real one has.
const LENGTH: usize = 420;
/// Seconds of work until somebody uses an invitation made in the app.
const USED_AFTER: f32 = 30.0;

pub(super) struct SampleInvite {
    pub info: IssuedInvitation,
    /// While it is open.
    text: Option<String>,
    used_in: Option<f32>,
}

fn invite_id(n: u64) -> InvitationId {
    let mut bytes = [0x1d; 32];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    InvitationId(bytes)
}

/// Letters and digits that look like a real invitation and mean nothing.
fn text_of(n: u64) -> String {
    let mut state = n.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let letters = std::iter::repeat_with(|| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        char::from(b"abcdefghijklmnopqrstuvwxyz234567"[(state >> 59) as usize])
    });
    format!("udm1{}", letters.take(LENGTH).collect::<String>())
}

fn not_open() -> Error {
    Error::new(ErrorKind::NotFound, "this invitation is not open any more")
}

fn used_already() -> Error {
    Error::new(ErrorKind::NotPossible, "this invitation was already used")
}

impl State {
    /// One invitation that waits, with an offer that waits for it, and one that
    /// Sam used.
    pub(super) fn seed_invitations(&mut self) {
        let entry = |n: u64, days: i64, used_by: Option<PeerRef>| {
            let expires = NOW + days * DAY;
            let text = used_by.is_none().then(|| text_of(n));
            let info = IssuedInvitation { id: invite_id(n), group: None, role: Role::Member, expires, used_by };
            SampleInvite { info, text, used_in: None }
        };
        self.invites = vec![entry(1, 6, None), entry(2, 3, Some(seed::peer(3)))];
        self.own_texts = vec![text_of(1), text_of(2)];
        let library = self.items.iter().find(|item| item.info.name == "Brand Design Kit");
        if let Some((item, version)) = library.and_then(|item| Some((item, item.current()?))) {
            self.sent.push(Offer {
                id: id(2_003),
                item: item.info.id,
                name: item.info.name.clone(),
                version: version.label(),
                available: true,
                audience: Vec::new(),
                invitation: Some(invite_id(1)),
                text: Some("The kit we talked about.".into()),
                made: NOW - 2 * 3_600,
                people: Vec::new(),
            });
        }
    }

    pub(super) fn create_invitation(&mut self, group: Option<GroupId>, role: Role) -> Result<Invitation> {
        let group = match group {
            Some(id) => {
                let found = self.group_mut(id)?;
                if found.my_role < Role::Admin || role >= found.my_role {
                    return Err(super::state::may_not());
                }
                Some((id, found.name.clone()))
            }
            None => None,
        };
        self.set_sharing(true);
        self.clock += 1;
        let n = 100 + self.clock as u64;
        let (id, text, expires) = (invite_id(n), text_of(n), NOW + self.clock + DAYS * DAY);
        let used_in = group.is_none().then_some(USED_AFTER);
        let role = if group.is_some() { role } else { Role::Member };
        let info = IssuedInvitation { id, group, role, expires, used_by: None };
        self.invites.insert(0, SampleInvite { info, text: Some(text.clone()), used_in });
        self.own_texts.push(text.clone());
        Ok(Invitation { id, text, expires })
    }

    pub(super) fn invitations(&self) -> Vec<IssuedInvitation> {
        self.invites.iter().map(|invite| invite.info.clone()).collect()
    }

    fn invite(&self, id: InvitationId) -> Option<&SampleInvite> {
        self.invites.iter().find(|invite| invite.info.id == id)
    }

    pub(super) fn invitation(&self, id: InvitationId) -> Result<Invitation> {
        let invite = self.invite(id).ok_or_else(not_open)?;
        let text = invite.text.clone().ok_or_else(not_open)?;
        Ok(Invitation { id, text, expires: invite.info.expires })
    }

    /// Refuses unless an offer may wait for it.
    pub(super) fn check_waits(&self, id: InvitationId) -> Result<()> {
        let invite = self.invite(id).ok_or_else(not_open)?;
        match (&invite.info.used_by, &invite.info.group) {
            (Some(_), _) => Err(used_already()),
            (None, Some(_)) => {
                Err(Error::new(ErrorKind::NotPossible, "an offer can only wait for an invitation for a friend"))
            }
            (None, None) => Ok(()),
        }
    }

    pub(super) fn withdraw_invitation(&mut self, id: InvitationId) -> Result<()> {
        if self.invite(id).ok_or_else(not_open)?.info.used_by.is_some() {
            return Err(used_already());
        }
        self.invites.retain(|invite| invite.info.id != id);
        for offer in &mut self.sent {
            offer.invitation = offer.invitation.filter(|waits| *waits != id);
        }
        self.sent.retain(|offer| offer.invitation.is_some() || !offer.audience.is_empty());
        Ok(())
    }

    /// What somebody used goes with them.
    pub(super) fn forget_used_by(&mut self, device: DeviceId) {
        self.invites.retain(|invite| invite.info.used_by.as_ref().is_none_or(|by| by.id != device));
    }

    pub(super) fn awaits_somebody(&self) -> bool {
        self.invites.iter().any(|invite| invite.used_in.is_some())
    }

    /// Kim uses what was made in the app, once it has been out for a while.
    pub(super) fn use_invitations(&mut self, seconds: f32, events: &mut Vec<Event>) {
        let mut due = Vec::new();
        for invite in &mut self.invites {
            if let Some(left) = &mut invite.used_in {
                *left -= seconds;
                if *left <= 0.0 {
                    invite.used_in = None;
                    due.push(invite.info.id);
                }
            }
        }
        for id in due {
            let who = PeerRef { id: seed::device(8), name: "Kim".into(), presence: Presence::Direct };
            // Somebody uses one only once as a new friend.
            if self.friends.iter().any(|friend| friend.id == who.id) {
                continue;
            }
            self.friends.push(Friend {
                id: who.id,
                name: who.name.clone(),
                presence: who.presence,
                blocked: false,
                shared_items: 0,
                last_seen: None,
            });
            for invite in self.invites.iter_mut().filter(|invite| invite.info.id == id) {
                invite.info.used_by = Some(who.clone());
                invite.text = None;
            }
            let made = NOW + self.clock;
            for offer in self.sent.iter_mut().filter(|offer| offer.invitation == Some(id)) {
                offer.invitation = None;
                offer.audience.push(Audience::Friend { id: who.id, name: who.name.clone() });
                offer.people.push(OfferedTo { who: who.clone(), state: OfferState::Offered, heard: Some(made) });
            }
            events.push(Event::SharingChanged);
            events.push(Event::OffersChanged);
        }
    }

    /// Reads a pasted text and says what it is to the sample world.
    pub(super) fn read_invitation(&self, message: &str) -> Result<InvitationInfo> {
        if message.len() > MAX_INVITATION_MESSAGE {
            return Err(Error::new(ErrorKind::LimitExceeded, "this text is too long to hold an invitation"));
        }
        let lower = message.to_ascii_lowercase();
        let joined: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
        if let Some(own) = self.own_texts.iter().find(|own| joined.contains(own.as_str())) {
            let made = self.invites.iter().find(|invite| invite.text.as_ref() == Some(own));
            return Ok(InvitationInfo {
                from: self.me.display_name.clone(),
                from_device: self.me.id,
                group: made.and_then(|invite| Some(invite.info.group.as_ref()?.1.clone())),
                role: made.map_or(Role::Member, |invite| invite.info.role),
                expires: made.map_or(NOW + DAY, |invite| invite.info.expires),
                is_expired: false,
                standing: InvitationStanding::Own,
            });
        }
        let start = lower
            .find("udm1-")
            .ok_or_else(|| Error::new(ErrorKind::Malformed, "there is no invitation in this text"))?;
        let word = lower[start + 5..].split(|c: char| !c.is_ascii_alphanumeric() && c != '-').next();
        Ok(self.sample_invitation(word.unwrap_or_default()))
    }

    /// `udm1-group`, `udm1-expired`, `udm1-robin` (a friend already),
    /// `udm1-crew` (a group this PC is in) and `udm1-priya` (blocked); anything
    /// else invites as a friend, from Morgan.
    fn sample_invitation(&self, word: &str) -> InvitationInfo {
        let (from, device) = match word {
            _ if word.starts_with("robin") || word.starts_with("crew") => ("Robin", 1),
            _ if word.starts_with("priya") => ("Priya", 4),
            _ => ("Morgan", 7),
        };
        let group = match word {
            _ if word.starts_with("group") => Some("Weekend Builders".to_owned()),
            _ if word.starts_with("crew") => Some("Friday Crew".to_owned()),
            _ => None,
        };
        let from_device = seed::device(device);
        let friend = self.friends.iter().find(|friend| friend.id == from_device);
        let standing = match (friend, &group) {
            (Some(friend), _) if friend.blocked => InvitationStanding::Blocked,
            (Some(_), None) => InvitationStanding::Friend,
            (_, Some(name)) if self.groups.iter().any(|group| group.name == *name) => InvitationStanding::Member,
            _ => InvitationStanding::Acceptable,
        };
        let is_expired = word.starts_with("expired");
        InvitationInfo {
            from: from.into(),
            from_device,
            group,
            role: Role::Member,
            expires: if is_expired { NOW - DAY } else { NOW + DAY },
            is_expired,
            standing,
        }
    }

    pub(super) fn accept(&mut self, invitation: InvitationInfo) -> Result<()> {
        if invitation.is_expired {
            return Err(Error::new(ErrorKind::Unauthorized, "this invitation has expired"));
        }
        self.set_sharing(true);
        let member = |device, name: &str, role, is_me| GroupMember {
            device,
            name: name.into(),
            role,
            presence: Presence::Direct,
            is_me,
        };
        if let Some(name) = invitation.group {
            if !self.groups.iter().any(|group| group.name == name) {
                self.groups.push(GroupInfo {
                    id: id(203),
                    name,
                    my_role: invitation.role,
                    members: vec![
                        member(invitation.from_device, &invitation.from, Role::Owner, false),
                        member(self.me.id, "You", invitation.role, true),
                    ],
                    shared_items: Vec::new(),
                });
            }
        } else if !self.friends.iter().any(|friend| friend.id == invitation.from_device) {
            self.friends.push(Friend {
                id: invitation.from_device,
                name: invitation.from,
                presence: Presence::Direct,
                blocked: false,
                shared_items: 0,
                last_seen: None,
            });
        }
        Ok(())
    }

    /// Why an invitation that was read cannot be accepted.
    pub(super) fn refusal(&self, invitation: &InvitationInfo) -> Result<()> {
        let why = match invitation.standing {
            InvitationStanding::Acceptable => return Ok(()),
            InvitationStanding::Own => "this invitation was made on this computer".into(),
            InvitationStanding::Friend => format!("you and {} are friends already", invitation.from),
            InvitationStanding::Member => {
                format!("you are in {} already", invitation.group.as_deref().ok_or_else(not_found)?)
            }
            InvitationStanding::Blocked => "you have blocked the person who made this invitation".into(),
        };
        Err(Error::new(ErrorKind::NotPossible, why))
    }
}
