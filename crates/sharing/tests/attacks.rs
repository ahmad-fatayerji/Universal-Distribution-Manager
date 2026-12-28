//! What insiders with a valid key could try: rewriting history from before
//! something they did not like, and flooding.

mod common;

use common::*;
use udm_core::{CollectionId, ErrorKind};
use udm_sharing::group::{MAX_FORKS_PER_AUTHOR, MAX_PARENTS};
use udm_sharing::{Action, GroupLog, Identity, InviteStatus, Role};

#[test]
fn a_former_owner_cannot_take_the_group_back() {
    let c = cast();
    let heir = c.publisher.device_id();
    let mut log = c.log.clone();
    let handover = log.append(&c.owner, Action::TransferOwnership { to: heir }, NOW).unwrap();
    log.append(&c.publisher, Action::Remove { member: c.owner.device_id() }, NOW).unwrap();
    let again = Action::TransferOwnership { to: c.member.device_id() };
    let rival = forge_ahead_of(&handover, &c.owner, log.id(), c.log.heads(), again);
    let _refused = log.insert(rival);
    assert_eq!(log.state().owner(), Some(heir));
    assert_eq!(log.state().role(c.owner.device_id()), None);
}

/// A rogue admin writes a removal as if they had never heard of the transfer.
#[test]
fn an_admin_cannot_remove_the_new_owner_in_hindsight() {
    let c = cast();
    let heir = c.publisher.device_id();
    let mut log = c.log.clone();
    let share = Action::ShareCollection { collection: CollectionId::new(), name: "Maps".into() };
    log.append(&c.publisher, share, NOW).unwrap();
    log.append(&c.owner, Action::TransferOwnership { to: heir }, NOW).unwrap();
    log.append(&c.publisher, Action::Remove { member: c.member.device_id() }, NOW).unwrap();
    let forged = forge(&c.admin, log.id(), c.log.heads(), NOW, Action::Remove { member: heir });
    let _maybe = log.insert(forged);
    assert_eq!(log.state().owner(), Some(heir));
    assert_eq!(log.state().role(c.member.device_id()), None, "what the new owner did still counts");
}

/// The same against someone who was promoted since.
#[test]
fn an_admin_cannot_remove_a_fellow_admin_in_hindsight() {
    let c = cast();
    let promoted = c.publisher.device_id();
    let mut log = c.log.clone();
    let share = Action::ShareCollection { collection: CollectionId::new(), name: "Maps".into() };
    log.append(&c.publisher, share, NOW).unwrap();
    log.append(&c.owner, Action::SetRole { member: promoted, role: Role::Admin }, NOW).unwrap();
    log.append(&c.publisher, Action::Remove { member: c.member.device_id() }, NOW).unwrap();
    let forged = forge(&c.admin, log.id(), c.log.heads(), NOW, Action::Remove { member: promoted });
    let _maybe = log.insert(forged);
    assert_eq!(log.state().role(promoted), Some(Role::Admin));
    assert_eq!(log.state().role(c.member.device_id()), None, "what the promoted admin did still counts");
}

/// The previous owner secretly makes an accomplice admin in a history from
/// before the transfer, and the accomplice "removes" people there.
#[test]
fn rights_from_a_void_promotion_restrict_nobody() {
    let c = cast();
    let heir = c.admin.device_id();
    let mut log = c.log.clone();
    log.append(&c.owner, Action::TransferOwnership { to: heir }, NOW).unwrap();
    let collection = CollectionId::new();
    log.append(&c.publisher, Action::ShareCollection { collection, name: "Maps".into() }, NOW).unwrap();

    let mut fork = c.log.clone();
    let accomplice = c.member.device_id();
    fork.append(&c.owner, Action::SetRole { member: accomplice, role: Role::Admin }, NOW).unwrap();
    fork.append(&c.member, Action::Remove { member: c.publisher.device_id() }, NOW).unwrap();
    sync(&mut log, &fork);
    assert_eq!(log.state().role(accomplice), Some(Role::Member));
    assert_eq!(log.state().role(c.publisher.device_id()), Some(Role::Publisher));
    assert!(log.state().shares(collection), "the publisher's entry was voided by a void removal");
}

/// An admin uses up an old invitation again, in a history from before its real
/// use, to erase the member who joined with it.
#[test]
fn an_old_invitation_cannot_be_used_to_erase_its_member() {
    let c = cast();
    let mut log = c.log.clone();
    let (invitation, _) = log.invite(&c.owner, Role::Publisher, LATER, Vec::new(), NOW).unwrap();
    let before = log.clone();
    let (guest, sybil) = (Identity::generate(), Identity::generate());
    log.append(&c.publisher, Action::ShareCollection { collection: CollectionId::new(), name: "x".into() }, NOW)
        .unwrap();
    log.admit(&c.owner, &invitation.accept(&guest, NOW).unwrap(), NOW).unwrap();
    let mut fork = before;
    fork.admit(&c.admin, &invitation.accept(&sybil, NOW).unwrap(), NOW).unwrap();
    sync(&mut log, &fork);
    assert_eq!(log.state().role(guest.device_id()), Some(Role::Publisher));
    assert_eq!(log.state().role(sybil.device_id()), None);
}

#[test]
fn handing_the_group_on_withdraws_invitations_only_an_owner_can_give() {
    let c = cast();
    let mut log = c.log.clone();
    let (admin_invite, _) = log.invite(&c.owner, Role::Admin, LATER, Vec::new(), NOW).unwrap();
    let (member_invite, _) = log.invite(&c.owner, Role::Member, LATER, Vec::new(), NOW).unwrap();
    log.append(&c.owner, Action::TransferOwnership { to: c.admin.device_id() }, NOW).unwrap();
    let accomplice = Identity::generate();
    assert!(log.admit(&c.admin, &admin_invite.accept(&accomplice, NOW).unwrap(), NOW).is_err());
    assert!(log.admit(&c.admin, &member_invite.accept(&accomplice, NOW).unwrap(), NOW).is_ok());
}

/// Somebody floods two devices with different entries, so that neither can take
/// all of them. The removal that one device answers with must still reach the
/// other.
#[test]
fn a_flood_cannot_keep_a_removal_from_anyone() {
    let c = cast();
    let rogue = c.publisher.device_id();
    let mut fork_number = 0;
    let mut flood = |count: usize| -> Vec<_> {
        let forged = (0..count).map(|_| {
            fork_number += 1;
            let action = Action::ShareCollection { collection: CollectionId::new(), name: "x".into() };
            forge(&c.publisher, c.log.id(), c.log.heads(), NOW + fork_number, action)
        });
        forged.collect()
    };
    let (mut a, mut b) = (c.log.clone(), c.log.clone());
    for log in [&mut a, &mut b] {
        // The first entry does not ignore an earlier one, all others do.
        let report = log.insert_all(flood(MAX_FORKS_PER_AUTHOR + 50));
        assert_eq!((report.added, report.rejected.len()), (MAX_FORKS_PER_AUTHOR + 1, 49));
        assert!(report.rejected.iter().all(|(_, e)| e.kind() == ErrorKind::LimitExceeded));
    }
    a.append(&c.owner, Action::Remove { member: rogue }, NOW).unwrap();
    assert_eq!(a.state().role(rogue), None);
    assert_eq!(b.state().role(rogue), Some(Role::Publisher));

    let missing: Vec<_> = a.missing_for(&b.summary()).into_iter().cloned().collect();
    let report = b.insert_all(missing);
    assert!(report.rejected.iter().all(|(_, e)| e.kind() == ErrorKind::LimitExceeded), "{:?}", report.rejected);
    assert_eq!(b.state().role(rogue), None, "the removal arrived");
    // Stored entries are never lost to the limits.
    let (reloaded, report) = GroupLog::load(b.entries().cloned().collect(), b.genesis_hash()).unwrap();
    assert!(report.rejected.is_empty());
    assert_eq!((reloaded.state(), reloaded.heads()), (b.state(), b.heads()));
}

/// More branches than one entry can join: this device's own last entry comes
/// first, or it would contradict itself.
#[test]
fn many_branches_are_joined_step_by_step() {
    let owner = Identity::generate();
    let mut log = GroupLog::create(&owner, "Crowd", NOW).unwrap();
    let crowd: Vec<_> = (0..MAX_PARENTS + 20).map(|_| Identity::generate()).collect();
    for who in &crowd {
        add_member(&mut log, &owner, who, Role::Member);
    }
    let before = log.clone();
    for who in &crowd {
        log.insert(forge(who, log.id(), before.heads(), NOW, Action::Leave)).unwrap();
    }
    assert_eq!(log.heads().len(), crowd.len());
    let first = log.append(&owner, Action::Rename { name: "One".into() }, NOW).unwrap();
    assert_eq!(read(&first).parents.len(), MAX_PARENTS);
    let second = log.append(&owner, Action::Rename { name: "Two".into() }, NOW).unwrap();
    assert!(read(&second).parents.contains(&hash(&first)));
    assert_eq!(log.heads(), [hash(&second)]);
    assert_eq!(log.state().name(), "Two");
    assert_eq!(log.state().members().len(), 1);

    // Even when there are more than enough branches of higher rank.
    let mut c = cast();
    let from = c.log.heads();
    for i in 0..2 * MAX_PARENTS as i64 + 5 {
        c.log.insert(forge(&c.owner, c.log.id(), from.clone(), NOW + i, Action::Rename { name: "x".into() })).unwrap();
    }
    let first = c.log.append(&c.admin, Action::Rename { name: "One".into() }, NOW).unwrap();
    let second = c.log.append(&c.admin, Action::Rename { name: "Two".into() }, NOW).unwrap();
    assert!(read(&second).parents.contains(&hash(&first)));
}

#[test]
fn a_false_copy_does_not_hide_the_real_entry() {
    let c = cast();
    let real = forge(&c.owner, c.log.id(), c.log.heads(), NOW, Action::Rename { name: "New".into() });
    let mut false_copy = real.clone();
    false_copy.signature[3] ^= 1;
    for batch in [[false_copy.clone(), real.clone()], [real.clone(), false_copy]] {
        let mut log = c.log.clone();
        let report = log.insert_all(batch.to_vec());
        assert_eq!((report.added, report.rejected.len()), (1, 1));
        assert_eq!(log.state().name(), "New");
    }
}

/// Parents that follow each other are pointless for honest devices and would
/// let one history be written in many ways.
#[test]
fn an_entry_names_each_line_of_history_once() {
    let mut c = cast();
    let before = c.log.heads();
    let newest = c.log.append(&c.owner, Action::Rename { name: "New".into() }, NOW).unwrap();
    let parents = vec![before[0], hash(&newest)];
    let odd = forge(&c.owner, c.log.id(), parents, NOW, Action::Rename { name: "Odd".into() });
    assert_eq!(c.log.insert(odd).unwrap_err().kind(), ErrorKind::Malformed);
}

/// Checking whether an entry was allowed takes work, so a source of forbidden
/// ones is cut off soon.
#[test]
fn a_batch_of_forbidden_entries_is_given_up_on() {
    let c = cast();
    let mut log = c.log.clone();
    let forbidden =
        (0..200).map(|i| forge(&c.member, log.id(), log.heads(), NOW + i, Action::Rename { name: "Mine".into() }));
    let report = log.insert_all(forbidden.collect());
    let looked_at = report.rejected.iter().filter(|(_, e)| e.kind() == ErrorKind::Unauthorized).count();
    assert_eq!((report.added, report.rejected.len(), looked_at), (0, 200, 16));
    assert_eq!(log.state(), c.log.state());
}

/// Someone leaves while offline, is removed for being away, and is invited
/// back. Their old departure arrives late.
#[test]
fn a_late_departure_does_not_end_a_later_membership() {
    let c = cast();
    let who = c.publisher.device_id();
    let mut own_device = c.log.clone();
    own_device.append(&c.publisher, Action::Leave, NOW).unwrap();
    let mut log = c.log.clone();
    log.append(&c.admin, Action::Remove { member: who }, NOW).unwrap();
    add_member(&mut log, &c.admin, &c.publisher, Role::Member);
    sync(&mut log, &own_device);
    assert_eq!(log.state().role(who), Some(Role::Member));
}

/// An invitation used in vain, because of a removal nobody had heard of, does
/// not stay behind as a way in.
#[test]
fn an_invitation_is_spent_even_when_the_admission_fails() {
    let c = cast();
    let who = c.publisher.device_id();
    let mut left = c.log.clone();
    left.append(&c.publisher, Action::Leave, NOW).unwrap();
    let (invitation, _) = left.invite(&c.second_admin, Role::Member, LATER, Vec::new(), NOW).unwrap();
    let acceptance = invitation.accept(&c.publisher, NOW).unwrap();
    left.admit(&c.second_admin, &acceptance, NOW).unwrap();
    assert_eq!(left.state().role(who), Some(Role::Member));
    let mut removed = c.log.clone();
    removed.append(&c.owner, Action::Remove { member: who }, NOW).unwrap();
    sync(&mut removed, &left);
    assert_eq!(removed.state().role(who), None);
    assert_eq!(removed.state().invite(invitation.secret_hash()), Some(InviteStatus::Used { by: who }));
    assert_eq!(removed.admit(&c.owner, &acceptance, NOW).unwrap_err().kind(), ErrorKind::Unauthorized);
}

/// After leaving, a former admin writes entries from before the departure, and
/// then leaves "again" to give them weight.
#[test]
fn a_former_admin_cannot_act_from_before_leaving() {
    let c = cast();
    let mut log = c.log.clone();
    let left = log.append(&c.admin, Action::Leave, NOW).unwrap();
    let before = log.state().clone();
    let mut fork = c.log.clone();
    let sybil = Identity::generate();
    fork.append(&c.admin, Action::Remove { member: c.publisher.device_id() }, NOW).unwrap();
    add_member(&mut fork, &c.admin, &sybil, Role::Publisher);
    let again = forge_ahead_of(&left, &c.admin, fork.id(), fork.heads(), Action::Leave);
    fork.insert(again).unwrap();
    sync(&mut log, &fork);
    assert_eq!(log.state(), &before);
}

/// Two former admins each write as if the other had approved.
#[test]
fn former_admins_cannot_vouch_for_each_other() {
    let c = cast();
    let mut log = c.log.clone();
    let left = log.append(&c.admin, Action::Leave, NOW).unwrap();
    let left_too = log.append(&c.second_admin, Action::Leave, NOW).unwrap();
    let before = log.state().clone();
    let mut fork = c.log.clone();
    fork.append(&c.admin, Action::Remove { member: c.publisher.device_id() }, NOW).unwrap();
    fork.append(&c.second_admin, Action::Remove { member: c.member.device_id() }, NOW).unwrap();
    // Leaving "again" gives weight to everything that came before.
    let first = if hash(&left) < hash(&left_too) { left } else { left_too };
    let again = forge_ahead_of(&first, &c.admin, fork.id(), fork.heads(), Action::Leave);
    fork.insert(again).unwrap();
    sync(&mut log, &fork);
    assert_eq!(log.state(), &before);
}

/// Someone who left and was admitted again repeats the departure with another
/// date. That must not undo the admission, nor free its invitation.
#[test]
fn a_repeated_departure_does_not_undo_a_new_admission() {
    let c = cast();
    let mut log = c.log.clone();
    let left = log.append(&c.admin, Action::Leave, NOW).unwrap();
    add_member(&mut log, &c.second_admin, &c.admin, Role::Member);
    let before = log.state().clone();
    log.insert(forge_ahead_of(&left, &c.admin, log.id(), c.log.heads(), Action::Leave)).unwrap();
    assert_eq!(log.state(), &before);
}

/// What a demoted admin wrote meanwhile ranks like anything else a publisher
/// writes, whatever its hash.
#[test]
fn a_demoted_admin_does_not_outrank_an_admin() {
    let c = cast();
    let collection = CollectionId::new();
    let share = |name: &str| Action::ShareCollection { collection, name: name.into() };
    let mut log = c.log.clone();
    log.append(&c.owner, Action::SetRole { member: c.admin.device_id(), role: Role::Publisher }, NOW).unwrap();
    let mut other = c.log.clone();
    let theirs = other.append(&c.second_admin, share("Theirs"), NOW).unwrap();
    sync(&mut log, &other);
    log.insert(forge_ahead_of(&theirs, &c.admin, log.id(), c.log.heads(), share("Mine"))).unwrap();
    assert_eq!(log.state().collections()[&collection].name, "Theirs");
}

/// The other way round: an admin claims to have left long ago, so that what
/// they did since does not count, but others have built upon it.
#[test]
fn leaving_in_hindsight_does_not_undo_what_others_built_upon() {
    let c = cast();
    let guest = Identity::generate();
    let mut log = c.log.clone();
    add_member(&mut log, &c.admin, &guest, Role::Publisher);
    log.append(&c.owner, Action::SetRole { member: guest.device_id(), role: Role::Admin }, NOW).unwrap();
    log.append(&c.admin, Action::Rename { name: "Not built upon".into() }, NOW).unwrap();
    log.insert(forge(&c.admin, log.id(), c.log.heads(), NOW, Action::Leave)).unwrap();
    assert_eq!(log.state().role(c.admin.device_id()), None);
    assert_eq!(log.state().role(guest.device_id()), Some(Role::Admin));
    assert_eq!(log.state().name(), "Modders");
}

/// Two devices that both moved on exchange the difference, not everything.
#[test]
fn a_summary_finds_common_ground() {
    let c = cast();
    let mut base = c.log.clone();
    for i in 0..100 {
        base.append(&c.owner, Action::Rename { name: format!("n{i}") }, NOW).unwrap();
    }
    let (mut a, mut b) = (base.clone(), base.clone());
    for i in 0..5 {
        a.append(&c.admin, Action::Rename { name: format!("a{i}") }, NOW).unwrap();
        b.append(&c.second_admin, Action::Rename { name: format!("b{i}") }, NOW).unwrap();
    }
    assert!(a.summary().len() < 12);
    let answer = b.missing_for(&a.summary());
    assert!((5..=10).contains(&answer.len()), "{} entries", answer.len());
    sync(&mut a, &b);
    sync(&mut b, &a);
    assert_eq!((a.heads(), a.state()), (b.heads(), b.state()));
}
