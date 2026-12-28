//! The state of a group and the rules by which one entry changes it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use udm_core::{CollectionId, ContentHash, DeviceId, Error, ErrorKind, GroupId, Result};

use super::bits::Bits;
use super::entry::Checked;
use super::{Action, Role};

pub const MAX_MEMBERS: usize = 1_000;
pub const MAX_COLLECTIONS: usize = 1_000;

/// A collection shared with a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedCollection {
    pub name: String,
    pub shared_by: DeviceId,
}

/// What became of an invitation recorded in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteStatus {
    Open {
        role: Role,
        expires_unix: i64,
        by: DeviceId,
    },
    Used {
        by: DeviceId,
    },
    /// Withdrawn, or its creator may no longer give this role.
    Revoked,
}

/// What an entry changes, for settling concurrent changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Subject {
    Name,
    /// Whether and with which role a device belongs.
    Member(DeviceId),
    /// The admission that began a device's current membership.
    Admission(DeviceId),
    Collection(CollectionId),
}

/// Position in the fixed order of concurrent entries; greater goes first: the
/// author's role where the entry was written, its weight, the smaller hash.
pub(super) type Priority = (Role, u8, Reverse<ContentHash>);

/// An entry about to be applied.
pub(super) struct Step<'a> {
    pub checked: &'a Checked,
    /// Every entry it follows.
    pub ancestors: &'a Bits,
    /// Its own local number.
    pub index: u32,
    pub priority: Priority,
    /// What concurrent removals and demotions leave the author; `None` voids
    /// the entry.
    pub ceiling: Option<Role>,
    /// The entry is being judged in the state its author saw, rather than among
    /// concurrent ones that its author could not know of.
    pub accepting: bool,
}

/// Members, invitations and shared collections of one group. Equal when they
/// say the same, however a device came to know it.
#[derive(Debug, Clone)]
pub struct GroupState {
    id: GroupId,
    name: String,
    members: BTreeMap<DeviceId, Role>,
    collections: BTreeMap<CollectionId, SharedCollection>,
    invites: BTreeMap<ContentHash, InviteStatus>,
    /// The entry that last changed each subject, by its local number.
    written: HashMap<Subject, (u32, Priority)>,
}

impl PartialEq for GroupState {
    fn eq(&self, other: &Self) -> bool {
        (self.id, &self.name, &self.members, &self.collections, &self.invites)
            == (other.id, &other.name, &other.members, &other.collections, &other.invites)
    }
}

impl Eq for GroupState {}

impl GroupState {
    pub(super) fn new(id: GroupId, owner: DeviceId, name: String) -> Self {
        Self {
            id,
            name,
            members: BTreeMap::from([(owner, Role::Owner)]),
            collections: BTreeMap::new(),
            invites: BTreeMap::new(),
            written: HashMap::new(),
        }
    }

    pub fn id(&self) -> GroupId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// `None` for a device that is not a member.
    pub fn role(&self, device: DeviceId) -> Option<Role> {
        self.members.get(&device).copied()
    }

    /// Every group has exactly one.
    pub fn owner(&self) -> Option<DeviceId> {
        self.members.iter().find(|(_, role)| **role == Role::Owner).map(|(device, _)| *device)
    }

    pub fn members(&self) -> &BTreeMap<DeviceId, Role> {
        &self.members
    }

    pub fn collections(&self) -> &BTreeMap<CollectionId, SharedCollection> {
        &self.collections
    }

    pub fn shares(&self, collection: CollectionId) -> bool {
        self.collections.contains_key(&collection)
    }

    /// Looked up by the hash of the invitation secret.
    pub fn invite(&self, secret: ContentHash) -> Option<InviteStatus> {
        self.invites.get(&secret).copied()
    }

    /// The entry that gave `member` their role; the founding one for the
    /// founder.
    pub(super) fn grant(&self, member: DeviceId) -> u32 {
        self.written.get(&Subject::Member(member)).map_or(0, |(index, _)| *index)
    }

    /// Checks one entry and, only if every check passes, applies it.
    pub(super) fn apply(&mut self, step: &Step) -> Result<()> {
        let author = step.checked.entry.author;
        let held = self.role(author).ok_or_else(|| denied("only members can change a group"))?;
        let own = step
            .ceiling
            .map(|ceiling| held.min(ceiling))
            .ok_or_else(|| denied("a concurrent change withdrew the author's rights"))?;
        let need = |allowed: bool| if allowed { Ok(()) } else { Err(denied("your role does not allow this")) };
        match &step.checked.entry.action {
            Action::Genesis { .. } => return Err(denied("a group can only be founded once")),
            Action::Rename { name } => {
                need(own >= Role::Admin)?;
                self.claim(step, &[Subject::Name])?;
                self.name.clone_from(name);
            }
            Action::CreateInvite { secret, role, expires_unix } => {
                need(own >= Role::Admin && *role < own)?;
                if self.invites.contains_key(secret) {
                    return Err(Error::malformed("this invitation exists already"));
                }
                let open = InviteStatus::Open { role: *role, expires_unix: *expires_unix, by: author };
                self.invites.insert(*secret, open);
            }
            Action::RevokeInvite { secret } => {
                let Some(InviteStatus::Open { role, .. }) = self.invite(*secret) else {
                    return Err(denied("this invitation is no longer open"));
                };
                need(own >= Role::Admin && role < own)?;
                self.invites.insert(*secret, InviteStatus::Revoked);
            }
            Action::Join { .. } => self.join(step, own)?,
            Action::SetRole { member, role } => {
                // `current < own` also keeps everyone from changing themselves.
                let current = self.member(*member)?;
                need(own >= Role::Admin && current < own && *role < own)?;
                if current == *role {
                    return Err(Error::malformed("the member already has this role"));
                }
                self.claim(step, &[Subject::Member(*member)])?;
                self.set_role(*member, Some(*role));
            }
            Action::Remove { member } => {
                let current = self.member(*member)?;
                need(own >= Role::Admin && current < own)?;
                self.record(step, Subject::Member(*member));
                self.set_role(*member, None);
            }
            Action::Leave => {
                // The role actually held: ownership may have arrived meanwhile.
                if held == Role::Owner {
                    return Err(denied("the owner must hand the group on before leaving"));
                }
                // Whoever was admitted again since did not leave again.
                let admitted = self.written.get(&Subject::Admission(author));
                if admitted.is_some_and(|(index, _)| !step.ancestors.contains(*index)) {
                    return Err(denied("this departure ended an earlier membership"));
                }
                // Not recorded: it must not get in the way of a later admission.
                self.set_role(author, None);
            }
            Action::TransferOwnership { to } => {
                need(own == Role::Owner)?;
                self.member(*to)?;
                self.claim(step, &[Subject::Member(*to), Subject::Member(author)])?;
                self.set_role(*to, Some(Role::Owner));
                self.set_role(author, Some(Role::Admin));
            }
            Action::ShareCollection { collection, name } => {
                need(own >= Role::Publisher)?;
                match self.collections.get(collection) {
                    Some(shared) => need(shared.shared_by == author || own >= Role::Admin)?,
                    None if self.collections.len() >= MAX_COLLECTIONS => {
                        return Err(Error::new(ErrorKind::LimitExceeded, "this group shares too many collections"));
                    }
                    None => {}
                }
                self.claim(step, &[Subject::Collection(*collection)])?;
                self.collections.insert(*collection, SharedCollection { name: name.clone(), shared_by: author });
            }
            Action::WithdrawCollection { collection } => {
                let shared = self.collections.get(collection).ok_or_else(|| denied("this collection is not shared"))?;
                need(own >= Role::Admin || (own >= Role::Publisher && shared.shared_by == author))?;
                self.record(step, Subject::Collection(*collection));
                self.collections.remove(collection);
            }
        }
        Ok(())
    }

    fn join(&mut self, step: &Step, own: Role) -> Result<()> {
        let proof = step.checked.join.as_ref().ok_or_else(|| Error::internal("join without acceptance"))?;
        let Some(InviteStatus::Open { role, expires_unix, .. }) = self.invite(proof.invite) else {
            return Err(denied("this invitation was already used or withdrawn"));
        };
        if own < Role::Admin || role >= own {
            return Err(denied("your role does not allow this"));
        }
        if step.checked.entry.at_unix > expires_unix || proof.accepted_unix > expires_unix {
            return Err(denied("this invitation has expired"));
        }
        let admitted = if self.members.contains_key(&proof.member) {
            Err(denied("this device is already a member"))
        } else if self.members.len() >= MAX_MEMBERS {
            Err(Error::new(ErrorKind::LimitExceeded, "this group is full"))
        } else {
            self.claim(step, &[Subject::Member(proof.member)])
        };
        if admitted.is_ok() {
            self.record(step, Subject::Admission(proof.member));
            self.members.insert(proof.member, role);
        } else if step.accepting {
            return admitted;
        }
        // Spent even if a concurrent change keeps the device out: it must not
        // become a way back in later.
        self.invites.insert(proof.invite, InviteStatus::Used { by: proof.member });
        Ok(())
    }

    fn member(&self, device: DeviceId) -> Result<Role> {
        self.role(device).ok_or_else(|| denied("this device is not a member"))
    }

    /// Records a permissive change unless a concurrent change that ranks higher
    /// got there first.
    fn claim(&mut self, step: &Step, subjects: &[Subject]) -> Result<()> {
        let beaten = subjects.iter().any(|subject| {
            self.written
                .get(subject)
                .is_some_and(|&(index, priority)| priority > step.priority && !step.ancestors.contains(index))
        });
        if beaten {
            return Err(Error::new(ErrorKind::Conflict, "a concurrent change takes precedence"));
        }
        for &subject in subjects {
            self.record(step, subject);
        }
        Ok(())
    }

    fn record(&mut self, step: &Step, subject: Subject) {
        self.written.insert(subject, (step.index, step.priority));
    }

    /// Changes or removes a member and withdraws the invitations they can no
    /// longer stand behind.
    fn set_role(&mut self, member: DeviceId, role: Option<Role>) {
        let before = match role {
            Some(role) => self.members.insert(member, role),
            None => self.members.remove(&member),
        };
        if before < Some(Role::Admin) || role >= before {
            return;
        }
        for status in self.invites.values_mut() {
            if let InviteStatus::Open { role: invited, by, .. } = *status
                && by == member
                && role.is_none_or(|own| own < Role::Admin || invited >= own)
            {
                *status = InviteStatus::Revoked;
            }
        }
    }
}

fn denied(message: &str) -> Error {
    Error::new(ErrorKind::Unauthorized, message)
}
