//! People and groups: who they are, what they may do, and the invitations by
//! which they get to know this device.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use udm_api::{
    Event, Friend, GroupInfo, GroupMember, Invitation, InvitationInfo, InvitationStanding, JobKind, JobOutcome, Role,
};
use udm_core::{ContentHash, DeviceId, Error, ErrorKind, GroupId, InvitationId, JobId, Result};
use udm_sharing::{Acceptance, Action, InviteScope, IssuedInvite, Pairing};
use udm_storage::{Device, SharedWith};

use super::ledger::To;
use super::worker::Task;
use super::{
    book, devices, enable, exchange, existing_identity, facts, groups, identity, issued, node, offers, partings,
    refresh, wire,
};
use crate::jobs::{self, JobContext, JobSpec};
use crate::{Inner, now_unix};

const INVITATION_DAYS: i64 = 7;
const _: () = assert!(udm_api::MAX_INVITATION_MESSAGE == udm_sharing::invite::MAX_MESSAGE_BYTES);
/// Invitations for friends that are remembered at once.
const MAX_INVITES: usize = 200;

/// Parts of an invitation's hints, by their first byte.
const HINT_NAME: u8 = 1;
const HINT_ADDRESS: u8 = 2;
const HINT_PART: usize = 256;
const MAX_HINTS: usize = 8;

pub(super) fn role_in(role: Role) -> udm_sharing::Role {
    match role {
        Role::Member => udm_sharing::Role::Member,
        Role::Publisher => udm_sharing::Role::Publisher,
        Role::Admin => udm_sharing::Role::Admin,
        Role::Owner => udm_sharing::Role::Owner,
    }
}

fn role_out(role: udm_sharing::Role) -> Role {
    match role {
        udm_sharing::Role::Member => Role::Member,
        udm_sharing::Role::Publisher => Role::Publisher,
        udm_sharing::Role::Admin => Role::Admin,
        udm_sharing::Role::Owner => Role::Owner,
    }
}

/// Changes what is stored about a device, in one step: several threads learn
/// about devices, and none may undo a block that was just set. An unknown device
/// is added.
pub(super) fn change_device(engine: &Inner, id: DeviceId, change: impl FnOnce(&mut Device)) -> Result<()> {
    engine.db.batch(|| {
        let known = engine.db.device(id)?;
        let mut device = known.clone().unwrap_or(Device {
            id,
            name: "Unknown device".into(),
            friend: false,
            blocked: false,
            last_seen: None,
        });
        change(&mut device);
        if known.as_ref() != Some(&device) {
            engine.db.save_device(&device)?;
        }
        Ok(())
    })
}

/// Saves what a device calls itself, and makes it a friend if `friend`.
/// Never takes away a block or a friendship.
pub(super) fn remember_device(engine: &Inner, id: DeviceId, name: Option<&str>, friend: bool) -> Result<()> {
    change_device(engine, id, |device| {
        if let Some(name) = name.and_then(wire::clean_name) {
            device.name = name;
        }
        device.friend |= friend;
    })
}

pub(super) fn friends(engine: &Inner) -> Result<Vec<Friend>> {
    let offered = book(engine).read(|records| records.offered.clone())?;
    let listed = devices(engine)?.into_iter().filter(|device| device.friend || device.blocked);
    listed
        .map(|device| {
            let theirs = offered.get(&device.id).into_iter().flatten().copied();
            let ours = engine.db.collections_shared_with(SharedWith::Friend(device.id))?;
            let shared: BTreeSet<_> = theirs.chain(ours).collect();
            Ok(Friend {
                presence: node::presence(engine, device.id),
                id: device.id,
                name: device.name,
                blocked: device.blocked,
                shared_items: shared.len() as u32,
                last_seen: device.last_seen,
            })
        })
        .collect()
}

pub(super) fn groups_info(engine: &Inner) -> Result<Vec<GroupInfo>> {
    let me = facts(engine)?.me;
    let names: HashMap<DeviceId, String> = devices(engine)?.into_iter().map(|d| (d.id, d.name)).collect();
    let my_name = super::display_name(engine)?;
    let mut found: Vec<GroupInfo> = groups::states(engine)?
        .into_iter()
        .filter_map(|state| {
            let my_role = role_out(state.role(me)?);
            let members = state.members().iter().map(|(device, role)| GroupMember {
                device: *device,
                name: match names.get(device) {
                    _ if *device == me => my_name.clone(),
                    Some(name) => name.clone(),
                    None => "Unknown device".into(),
                },
                role: role_out(*role),
                presence: node::presence(engine, *device),
                is_me: *device == me,
            });
            Some(GroupInfo {
                id: state.id(),
                name: state.name().to_owned(),
                my_role,
                members: members.collect(),
                shared_items: state.collections().values().map(|shared| shared.name.clone()).collect(),
            })
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.0.cmp(&b.id.0)));
    Ok(found)
}

/// The group, if this device belongs to it.
pub(super) fn mine(engine: &Inner, group: GroupId) -> Result<udm_sharing::GroupState> {
    let me = facts(engine)?.me;
    let found = groups::states(engine)?.into_iter().find(|state| state.id() == group && state.role(me).is_some());
    found.ok_or_else(|| Error::new(ErrorKind::NotFound, "you are not in this group"))
}

pub(super) fn create_group(engine: &Arc<Inner>, name: &str) -> Result<GroupId> {
    let name =
        wire::clean_name(name).ok_or_else(|| Error::new(ErrorKind::NotPossible, "enter a name for the group"))?;
    let identity = identity(engine)?;
    enable(engine)?;
    let group = groups::create(engine, &identity, &name)?;
    refresh(engine)?;
    engine.emit(Event::SharingChanged);
    Ok(group)
}

/// Tells the members of a group that there is something to fetch.
pub(super) fn tell_members(engine: &Inner, group: GroupId) -> Result<()> {
    let me = facts(engine)?.me;
    for member in mine(engine, group)?.members().keys().filter(|member| **member != me) {
        engine.sharing.queue.push(Task::News(*member));
    }
    Ok(())
}

/// Appends a change of this device and lets everybody concerned know.
fn change_group(engine: &Inner, group: GroupId, action: Action) -> Result<()> {
    mine(engine, group)?;
    let identity = identity(engine)?;
    groups::append(engine, &identity, group, action)?;
    refresh(engine)?;
    tell_members(engine, group)?;
    engine.emit(Event::SharingChanged);
    Ok(())
}

/// Takes an invitation into a group back, in the group's history.
pub(super) fn revoke(engine: &Inner, group: GroupId, secret: ContentHash) -> Result<()> {
    change_group(engine, group, Action::RevokeInvite { secret })
}

pub(super) fn set_role(engine: &Inner, group: GroupId, device: DeviceId, role: Role) -> Result<()> {
    // There is one owner, who becomes an administrator by this.
    let action = match role {
        Role::Owner => Action::TransferOwnership { to: device },
        role => Action::SetRole { member: device, role: role_in(role) },
    };
    change_group(engine, group, action)
}

pub(super) fn remove_member(engine: &Inner, group: GroupId, device: DeviceId) -> Result<()> {
    change_group(engine, group, Action::Remove { member: device })?;
    partings::note(engine, group, &BTreeSet::from([device]))
}

pub(super) fn leave_group(engine: &Inner, group: GroupId) -> Result<()> {
    let state = mine(engine, group)?;
    let identity = identity(engine)?;
    // Whoever is alone in it is its owner, with nobody to hand it on to.
    if state.members().keys().all(|member| *member == identity.device_id()) {
        return delete_group(engine, group);
    }
    groups::append(engine, &identity, group, Action::Leave)?;
    let mut others: BTreeSet<DeviceId> = state.members().keys().copied().collect();
    others.remove(&identity.device_id());
    partings::note(engine, group, &others)?;
    // Nothing is shared with the group from here on.
    refresh(engine)?;
    engine.emit(Event::SharingChanged);
    Ok(())
}

/// Ends a group that nobody else is in: its history, what was arranged with it
/// and the invitations into it.
fn delete_group(engine: &Inner, group: GroupId) -> Result<()> {
    engine.db.batch(|| {
        for collection in engine.db.collections_shared_with(SharedWith::Group(group))? {
            engine.db.stop_sharing_with(collection, SharedWith::Group(group))?;
        }
        Ok(())
    })?;
    offers::retain(engine, |_, to| to != To::Group(group))?;
    groups::remove(engine, group)?;
    book(engine).change(|records| {
        records.trusted_groups.retain(|(known, _)| *known != group);
        records.partings.retain(|(_, known), _| *known != group);
    })?;
    refresh(engine)?;
    engine.emit(Event::SharingChanged);
    Ok(())
}

/// Forgets everything that was arranged with a person and what they offered.
pub(super) fn remove_friend(engine: &Inner, id: DeviceId) -> Result<()> {
    if engine.db.device(id)?.is_none() {
        return Err(Error::new(ErrorKind::NotFound, "this person is not known here"));
    }
    let befriending = engine.sharing.befriending.lock();
    // First of all, or it could make them a friend again, see `Pairing::Repeated`.
    book(engine).change(|records| records.invites.retain(|invite| invite.used_by != Some(id)))?;
    engine.db.batch(|| {
        change_device(engine, id, |device| device.friend = false)?;
        for collection in engine.db.collections_shared_with(SharedWith::Friend(id))? {
            engine.db.stop_sharing_with(collection, SharedWith::Friend(id))?;
        }
        Ok(())
    })?;
    drop(befriending);
    offers::retain(engine, |_, to| to != To::Friend(id))?;
    refresh(engine)?;
    // Someone who is still in a group with us stays connected.
    let gone = !facts(engine)?.is_known(id);
    book(engine).change(|records| {
        records.trusted_friends.retain(|(device, _)| *device != id);
        if gone {
            records.hints.remove(&id);
            records.heard.retain(|(device, _), _| *device != id);
        }
    })?;
    if gone {
        node::disconnect(engine, id);
    }
    engine.emit(Event::SharingChanged);
    Ok(())
}

pub(super) fn set_blocked(engine: &Inner, id: DeviceId, blocked: bool) -> Result<()> {
    if id == facts(engine)?.me {
        return Err(Error::new(ErrorKind::NotPossible, "this is your own device"));
    }
    change_device(engine, id, |device| device.blocked = blocked)?;
    refresh(engine)?;
    if blocked {
        node::disconnect(engine, id);
    } else {
        engine.sharing.queue.soon(id);
        engine.sharing.queue.push(Task::Call(id));
    }
    for collection in book(engine).read(|records| records.offered.get(&id).cloned().unwrap_or_default())? {
        engine.emit(Event::ItemChanged(collection));
    }
    engine.emit(Event::SharingChanged);
    Ok(())
}

/// The name, marked as such, then where to find the inviter in pieces.
fn hints(name: &str, address: &[u8]) -> Vec<Vec<u8>> {
    let part = |tag: u8, bytes: &[u8]| [&[tag], bytes].concat();
    let mut hints = vec![part(HINT_NAME, name.as_bytes())];
    let pieces: Vec<_> = address.chunks(HINT_PART - 1).collect();
    // An address cut short would be useless, so it goes whole or not at all.
    if pieces.len() < MAX_HINTS {
        hints.extend(pieces.into_iter().map(|piece| part(HINT_ADDRESS, piece)));
    }
    hints
}

/// A name, which is only the inviter's claim, and the address hints.
fn read_hints(hints: &[Vec<u8>]) -> (Option<String>, Vec<u8>) {
    let tagged = |wanted: u8| hints.iter().filter_map(move |h| h.split_first().filter(|(tag, _)| **tag == wanted));
    let name = tagged(HINT_NAME).next().and_then(|(_, name)| wire::clean_name(&String::from_utf8_lossy(name)));
    let address = tagged(HINT_ADDRESS).flat_map(|(_, piece)| piece.iter().copied()).collect();
    (name, address)
}

pub(super) fn create_invitation(engine: &Arc<Inner>, group: Option<GroupId>, role: Role) -> Result<Invitation> {
    let identity = identity(engine)?;
    enable(engine)?;
    let running = node::start(engine)?;
    let hints = hints(&super::display_name(engine)?, &running.node.address_hints());
    let now = now_unix();
    let expires = now + INVITATION_DAYS * 86_400;
    let invitation = match group {
        Some(group) => {
            mine(engine, group)?;
            let invitation = groups::invite(engine, &identity, group, role_in(role), expires, hints)?;
            refresh(engine)?;
            invitation
        }
        None => {
            let invitation = udm_sharing::Invitation::create(&identity, InviteScope::Friend, expires, hints, now)?;
            book(engine).change(|records| {
                records.invites.retain(|invite| invite.expires_unix >= now);
                // The oldest give way.
                let excess = (records.invites.len() + 1).saturating_sub(MAX_INVITES);
                records.invites.drain(..excess);
                records.invites.push(invitation.record());
            })?;
            invitation
        }
    };
    let id = InvitationId(invitation.secret_hash().0);
    let made = Invitation { id, text: invitation.to_text(), expires };
    issued::keep(engine, &identity, &made, group, if group.is_some() { role } else { Role::Member })?;
    engine.emit(Event::SharingChanged);
    Ok(made)
}

/// What an invitation is to this device, and what this device calls the sender
/// or the group. Changes nothing, not even by making a key.
fn standing(engine: &Inner, invitation: &udm_sharing::Invitation) -> Result<Standing> {
    let inviter = invitation.inviter();
    let device = engine.db.device(inviter)?;
    let me = existing_identity(engine)?.map(|identity| identity.device_id());
    let group = match invitation.scope() {
        InviteScope::Friend => None,
        InviteScope::Group { group, .. } => {
            let member = |state: &udm_sharing::GroupState| me.is_some_and(|me| state.role(me).is_some());
            let states = groups::states(engine)?;
            states.iter().find(|state| state.id() == *group && member(state)).map(|state| state.name().to_owned())
        }
    };
    let friendship = matches!(invitation.scope(), InviteScope::Friend);
    let standing = match &device {
        _ if me == Some(inviter) => InvitationStanding::Own,
        Some(device) if device.blocked => InvitationStanding::Blocked,
        Some(device) if device.friend && friendship => InvitationStanding::Friend,
        _ if group.is_some() => InvitationStanding::Member,
        _ => InvitationStanding::Acceptable,
    };
    let known = device.filter(|device| device.friend || device.blocked).map(|device| device.name);
    Ok(Standing { standing, known, group })
}

struct Standing {
    standing: InvitationStanding,
    /// The name of a friend or a blocked person.
    known: Option<String>,
    /// The name of the group, if this device is in it.
    group: Option<String>,
}

impl Standing {
    /// Why it cannot be accepted.
    fn refusal(&self) -> Option<String> {
        Some(match self.standing {
            InvitationStanding::Acceptable => return None,
            InvitationStanding::Own => "this invitation was made on this computer".into(),
            InvitationStanding::Friend => {
                format!("you and {} are friends already", self.known.as_deref().unwrap_or("this person"))
            }
            InvitationStanding::Member => {
                format!("you are in {} already", self.group.as_deref().unwrap_or("this group"))
            }
            InvitationStanding::Blocked => "you have blocked the person who made this invitation".into(),
        })
    }
}

pub(super) fn inspect_invitation(engine: &Inner, text: &str) -> Result<InvitationInfo> {
    let invitation = udm_sharing::Invitation::find(text)?;
    let standing = standing(engine, &invitation)?;
    let (name, _) = read_hints(invitation.hints());
    let (group, role) = match invitation.scope() {
        InviteScope::Friend => (None, Role::Member),
        InviteScope::Group { name, role, .. } => (wire::clean_name(name), role_out(*role)),
    };
    Ok(InvitationInfo {
        from: standing.known.or(name).unwrap_or_else(|| "Unknown device".into()),
        from_device: invitation.inviter(),
        group: standing.group.or(group),
        standing: standing.standing,
        role,
        expires: invitation.expires_unix(),
        is_expired: invitation.expires_unix() < now_unix(),
    })
}

pub(super) fn accept_invitation(engine: &Arc<Inner>, text: &str) -> Result<JobId> {
    let invitation = udm_sharing::Invitation::find(text)?;
    let refuse = |message: &str| Err(Error::new(ErrorKind::NotPossible, message));
    if invitation.expires_unix() < now_unix() {
        return refuse("this invitation has expired; ask for a new one");
    }
    // Before anything is made or switched on for it.
    if let Some(why) = standing(engine, &invitation)?.refusal() {
        return refuse(&why);
    }
    let identity = identity(engine)?;
    enable(engine)?;
    let (name, _) = read_hints(invitation.hints());
    let subject = match invitation.scope() {
        InviteScope::Group { name: group, .. } => wire::clean_name(group),
        InviteScope::Friend => name,
    };
    let spec = JobSpec::new(JobKind::Invitation, subject.unwrap_or_else(|| "Invitation".into()));
    // The invitation alone, not whatever was pasted around it.
    let text = invitation.to_text();
    let spec = spec.retry(move |engine| accept_invitation(engine, &text));
    Ok(jobs::start(engine, spec, move |engine, job| {
        accept(engine, &identity, &invitation, job)?;
        Ok(JobOutcome::Done)
    }))
}

/// Presents the invitation, waiting a while for the other device to appear.
fn present(
    engine: &Arc<Inner>,
    inviter: DeviceId,
    address: &[u8],
    message: &[u8],
    job: &JobContext,
) -> Result<Vec<u8>> {
    let running = node::start(engine)?;
    if !address.is_empty() {
        running.node.add_address(inviter, address)?;
    }
    // Several attempts, each of which may take as long as connecting does.
    let patience = node::network_settings(engine, &engine.settings()?).connect_timeout * 4;
    let until = Instant::now() + patience;
    loop {
        job.checkpoint()?;
        match running.node.accept_invitation(inviter, message.to_vec()) {
            Err(error) if error.kind() == ErrorKind::Network && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(500));
            }
            Err(error) if error.kind() == ErrorKind::Network => {
                let message = "the other computer did not answer; ask them to open the app, then try again";
                return Err(Error::new(ErrorKind::Network, message));
            }
            // They do not say why.
            Err(error) if error.kind() == ErrorKind::Unauthorized => {
                let message = "the other computer does not take this invitation; it may have been used or taken back, \
                               so ask for a new one";
                return Err(Error::new(ErrorKind::Unauthorized, message));
            }
            result => return result,
        }
    }
}

fn accept(
    engine: &Arc<Inner>,
    identity: &udm_sharing::Identity,
    invitation: &udm_sharing::Invitation,
    job: &JobContext,
) -> Result<()> {
    let inviter = invitation.inviter();
    let (claimed, address) = read_hints(invitation.hints());
    let running = node::start(engine)?;
    let join = wire::Join {
        name: super::display_name(engine)?,
        hints: running.node.address_hints(),
        acceptance: invitation.accept(identity, now_unix())?.to_bytes()?,
    };
    let reply = present(engine, inviter, &address, &wire::encode(&join)?, job)?;
    let joined = wire::joined(&reply)?;
    let friend = matches!(invitation.scope(), InviteScope::Friend);
    remember_device(engine, inviter, wire::clean_name(&joined.name).or(claimed).as_deref(), friend)?;
    if !address.is_empty() {
        book(engine).change(|records| _ = records.hints.insert(inviter, address))?;
    }
    if let InviteScope::Group { group, genesis, .. } = invitation.scope() {
        partings::withdraw(engine, *group, None)?;
        groups::join(engine, *group, *genesis, joined.entries)?;
        refresh(engine)?;
        exchange::catch_up(engine, &running, inviter, *group, &job.ctx)?;
    }
    refresh(engine)?;
    engine.sharing.queue.push(Task::Refresh(inviter));
    engine.emit(Event::SharingChanged);
    Ok(())
}

/// Makes the sender of `acceptance` a friend if it is for an invitation for one
/// that is still open, or that the same device used before: the answer may have
/// been lost, or this app was closed before it got here. Whoever was removed
/// since is not made a friend by it, because `remove_friend` forgets it.
pub(super) fn befriend(
    engine: &Inner,
    me: &udm_sharing::Identity,
    acceptance: &Acceptance,
    name: &str,
) -> Result<bool> {
    let _turn = engine.sharing.befriending.lock();
    let now = now_unix();
    let redeem = |invites: &mut Vec<IssuedInvite>| {
        invites.iter_mut().find_map(|invite| invite.redeem(acceptance, me.device_id(), now).ok())
    };
    // Tried first: a stranger who makes one up must not have anything written.
    let mut invites = book(engine).read(|records| records.invites.clone())?;
    if redeem(&mut invites).is_none() {
        return Ok(false);
    }
    let used = book(engine).change(|records| redeem(&mut records.invites))?;
    let Some(Pairing::New(device) | Pairing::Repeated(device)) = used else { return Ok(false) };
    remember_device(engine, device, Some(name), true)?;
    Ok(true)
}

/// The inviter's side: checks what an invitee presents and lets them in.
pub(super) fn admit(engine: &Inner, device: DeviceId, message: &[u8]) -> Result<Vec<u8>> {
    let refused = |text: &str| Error::new(ErrorKind::Unauthorized, text);
    let join = wire::join(message)?;
    let acceptance = Acceptance::from_bytes(&join.acceptance)?;
    let current = facts(engine)?;
    // The acceptance must be the one of the device that is connected.
    if acceptance.device()? != device || current.blocked.contains(&device) {
        return Err(refused("this invitation cannot be accepted"));
    }
    let identity = identity(engine)?;
    let entries = match befriend(engine, &identity, &acceptance, &join.name)? {
        true => Vec::new(),
        false => {
            let group = groups::admit(engine, &identity, &acceptance)?;
            partings::withdraw(engine, group, Some(device))?;
            remember_device(engine, device, Some(&join.name), false)?;
            let entries = groups::from_start(engine, group)?;
            refresh(engine)?;
            tell_members(engine, group)?;
            entries
        }
    };
    book(engine).change(|records| _ = records.hints.insert(device, join.hints.clone()))?;
    refresh(engine)?;
    node::add_address(engine, device, &join.hints);
    engine.emit(Event::SharingChanged);
    // The other device asks for everything once it has this answer, and is asked
    // in return.
    wire::encode(&wire::Joined { name: super::display_name(engine)?, entries })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invitation_carries_a_name_and_a_whole_address_or_none() {
        let address = vec![7; 600];
        let parts = hints("Alex", &address);
        assert!(parts.iter().all(|part| part.len() <= HINT_PART) && parts.len() <= MAX_HINTS);
        assert_eq!(read_hints(&parts), (Some("Alex".into()), address));
        assert_eq!(read_hints(&hints("Alex", &[7; 4000])), (Some("Alex".into()), Vec::new()));
        assert_eq!(read_hints(&[vec![9, 9]]), (None, Vec::new()));
    }
}
