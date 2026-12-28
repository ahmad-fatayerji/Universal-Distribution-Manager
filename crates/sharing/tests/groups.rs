//! Group rules: permissions, concurrency, hostile entries and convergence.

mod common;

use common::*;
use udm_core::release::SignedBytes;
use udm_core::{CollectionId, ContentHash, ErrorKind, GroupId};
use udm_sharing::group::{
    MAX_COLLECTIONS, MAX_ENTRIES, MAX_ENTRIES_PER_AUTHOR, MAX_ENTRIES_PER_PUBLISHER, MAX_MEMBERS, MAX_PARENTS,
    RESERVED_FOR_OWNER,
};
use udm_sharing::{Action, GroupLog, Identity, InsertReport, Inserted, InviteStatus, Role};

fn load(entries: Vec<SignedBytes>) -> GroupLog {
    let genesis = hash(&entries[0]);
    let (log, report) = GroupLog::load(entries, genesis).unwrap();
    assert!(report.rejected.is_empty(), "{:?}", report.rejected);
    log
}

#[test]
fn members_join_with_the_invited_role_and_the_log_reloads() {
    let c = cast();
    let state = c.log.state();
    assert_eq!(state.name(), "Modders");
    assert_eq!(state.owner(), Some(c.owner.device_id()));
    assert_eq!(state.role(c.admin.device_id()), Some(Role::Admin));
    assert_eq!(state.role(c.publisher.device_id()), Some(Role::Publisher));
    assert_eq!(state.role(c.member.device_id()), Some(Role::Member));
    assert_eq!(state.role(Identity::generate().device_id()), None);
    let reloaded = load(c.log.entries().cloned().collect());
    assert_eq!(reloaded.state(), state);
    assert_eq!(reloaded.genesis_hash(), c.log.genesis_hash());
}

/// Every role tries everything it must not do.
#[test]
fn nobody_can_exceed_their_role() {
    let c = cast();
    let collection = CollectionId::new();
    let secret = ContentHash::of(b"secret");
    let stranger = Identity::generate();
    let [owner, admin, peer, publisher, member] =
        [&c.owner, &c.admin, &c.second_admin, &c.publisher, &c.member].map(Identity::device_id);
    let invite = |role| Action::CreateInvite { secret, role, expires_unix: LATER };
    let set = |member, role| Action::SetRole { member, role };
    let attempts: Vec<(&Identity, Action)> = vec![
        (&c.member, Action::Rename { name: "Mine".into() }),
        (&c.member, invite(Role::Member)),
        (&c.member, set(member, Role::Publisher)),
        (&c.member, Action::Remove { member: publisher }),
        (&c.member, Action::ShareCollection { collection, name: "x".into() }),
        (&c.publisher, invite(Role::Member)),
        (&c.publisher, set(member, Role::Publisher)),
        (&c.publisher, Action::Remove { member }),
        (&c.admin, invite(Role::Admin)),
        (&c.admin, invite(Role::Owner)),
        (&c.admin, set(member, Role::Admin)),
        (&c.admin, set(admin, Role::Owner)),
        (&c.admin, set(peer, Role::Member)),
        (&c.admin, set(owner, Role::Member)),
        (&c.admin, Action::Remove { member: peer }),
        (&c.admin, Action::Remove { member: owner }),
        (&c.admin, Action::Remove { member: admin }),
        (&c.admin, Action::TransferOwnership { to: admin }),
        (&c.owner, set(owner, Role::Member)),
        (&c.owner, set(admin, Role::Owner)),
        (&c.owner, Action::Leave),
        (&c.owner, Action::Remove { member: owner }),
        (&c.owner, Action::TransferOwnership { to: stranger.device_id() }),
        (&c.owner, Action::Genesis { name: "again".into() }),
        (&stranger, Action::Rename { name: "Mine".into() }),
        (&stranger, Action::Leave),
    ];
    let mut log = c.log.clone();
    let before = log.state().clone();
    for (who, action) in attempts {
        let shown = format!("{action:?}");
        let error = log.append(who, action, NOW).unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::Unauthorized | ErrorKind::Malformed), "{shown}: {error}");
    }
    assert_eq!(log.state(), &before);
    assert_eq!(log.entries().len(), c.log.entries().len());
}

#[test]
fn forged_altered_and_foreign_entries_are_refused() {
    let c = cast();
    let mut log = c.log.clone();
    let good = forge(&c.owner, log.id(), log.heads(), NOW, Action::Rename { name: "New".into() });

    for at in 0..good.payload.len() {
        let mut bad = good.clone();
        bad.payload[at] ^= 0x40;
        assert!(log.insert(bad).is_err(), "payload byte {at}");
    }
    for at in 0..64 {
        let mut bad = good.clone();
        bad.signature[at] ^= 1;
        assert!(log.insert(bad).is_err(), "signature byte {at}");
    }
    // Signed by someone other than the author it names.
    let mut bad = good.clone();
    bad.signer = c.admin.device_id();
    assert!(log.insert(bad).is_err());
    let mut bad = c.admin.sign("udm group entry v1", good.payload.clone());
    assert!(log.insert(bad.clone()).is_err());
    // Another purpose's signature.
    bad = c.owner.sign("udm release record v1", good.payload.clone());
    assert!(log.insert(bad).is_err());

    let elsewhere = forge(&c.owner, GroupId::new(), log.heads(), NOW, Action::Rename { name: "x".into() });
    assert!(log.insert(elsewhere).is_err());
    let second_genesis = forge(&c.owner, log.id(), Vec::new(), NOW, Action::Genesis { name: "x".into() });
    assert!(log.insert(second_genesis).is_err());
    let orphan = forge(&c.owner, log.id(), vec![ContentHash::of(b"?")], NOW, Action::Rename { name: "x".into() });
    assert_eq!(log.insert(orphan).unwrap_err().kind(), ErrorKind::MissingData);
    let too_many = (0..=MAX_PARENTS as u64).map(|i| ContentHash::of(&i.to_le_bytes())).collect();
    let wide = forge(&c.owner, log.id(), too_many, NOW, Action::Leave);
    assert_eq!(log.insert(wide).unwrap_err().kind(), ErrorKind::Malformed);
    assert!(GroupLog::load(vec![good.clone()], hash(&good)).is_err());

    assert_eq!(log.entries().len(), c.log.entries().len());
    assert_eq!(log.insert(good.clone()).unwrap(), Inserted::Added);
    assert_eq!(log.insert(good).unwrap(), Inserted::Known);
    assert_eq!(log.state().name(), "New");
}

#[test]
fn invitations_work_once_and_expire() {
    let mut c = cast();
    let (first, second) = (Identity::generate(), Identity::generate());
    let (invitation, _) = c.log.invite(&c.admin, Role::Member, LATER, Vec::new(), NOW).unwrap();
    let acceptance = invitation.accept(&first, NOW).unwrap();
    let too_late = invitation.accept(&second, NOW).unwrap();

    // The log never contains the secret, only its hash.
    assert!(matches!(c.log.state().invite(invitation.secret_hash()), Some(InviteStatus::Open { .. })));
    assert_eq!(c.log.admit(&c.admin, &acceptance, LATER + 1).unwrap_err().kind(), ErrorKind::Unauthorized);
    assert!(c.log.admit(&c.publisher, &acceptance, NOW).is_err());
    assert!(c.log.admit(&c.second_admin, &acceptance, NOW).unwrap().is_some());
    let entries = c.log.entries().len();
    assert!(c.log.admit(&c.admin, &acceptance, NOW).unwrap().is_none(), "already in, for a lost reply");
    assert_eq!(c.log.entries().len(), entries);
    assert!(c.log.admit(&c.admin, &too_late, NOW).is_err(), "second use");
    assert!(invitation.accept(&second, LATER + 1).is_err());

    // Leaving does not make the old acceptance usable again.
    c.log.append(&first, Action::Leave, NOW).unwrap();
    assert!(c.log.admit(&c.admin, &acceptance, NOW).is_err(), "replayed after leaving");
    let replay = forge(&c.admin, c.log.id(), c.log.heads(), NOW, join_of(&c.log, first.device_id()));
    assert_eq!(c.log.insert(replay).unwrap_err().kind(), ErrorKind::Unauthorized);

    // An expired join is refused even when an admin signs it.
    let (invitation, _) = c.log.invite(&c.admin, Role::Member, LATER, Vec::new(), NOW).unwrap();
    let acceptance = invitation.accept(&second, NOW).unwrap();
    let mut scratch = c.log.clone();
    scratch.admit(&c.admin, &acceptance, NOW).unwrap();
    let join = join_of(&scratch, second.device_id());
    let expired = forge(&c.admin, c.log.id(), c.log.heads(), LATER + 1, join);
    assert_eq!(c.log.insert(expired).unwrap_err().kind(), ErrorKind::Unauthorized);

    // Withdrawn invitations are dead, as are those of a removed admin.
    c.log.append(&c.owner, Action::RevokeInvite { secret: invitation.secret_hash() }, NOW).unwrap();
    assert!(c.log.admit(&c.admin, &acceptance, NOW).is_err());
    let (orphaned, _) = c.log.invite(&c.admin, Role::Member, LATER, Vec::new(), NOW).unwrap();
    c.log.append(&c.owner, Action::Remove { member: c.admin.device_id() }, NOW).unwrap();
    assert!(c.log.admit(&c.owner, &orphaned.accept(&second, NOW).unwrap(), NOW).is_err());
}

#[test]
fn a_removed_members_entries_are_ignored_before_and_after() {
    let c = cast();
    let mut owner_view = c.log.clone();
    let mut admin_view = c.log.clone();
    owner_view.append(&c.owner, Action::Remove { member: c.admin.device_id() }, NOW).unwrap();

    // The removed admin, not knowing or not caring, keeps acting.
    admin_view.append(&c.admin, Action::Rename { name: "Taken over".into() }, NOW).unwrap();
    admin_view.append(&c.admin, Action::Remove { member: c.publisher.device_id() }, NOW).unwrap();
    admin_view.append(&c.admin, Action::SetRole { member: c.member.device_id(), role: Role::Publisher }, NOW).unwrap();
    let sybil = Identity::generate();
    add_member(&mut admin_view, &c.admin, &sybil, Role::Publisher);
    sync(&mut owner_view, &admin_view);

    let state = owner_view.state();
    assert_eq!(state.name(), "Modders");
    assert_eq!(state.role(c.admin.device_id()), None);
    assert_eq!(state.role(c.publisher.device_id()), Some(Role::Publisher));
    assert_eq!(state.role(c.member.device_id()), Some(Role::Member));
    assert_eq!(state.role(sybil.device_id()), None);

    // Entries made knowing about the removal are not even accepted.
    let after = forge(&c.admin, owner_view.id(), owner_view.heads(), NOW, Action::Rename { name: "Again".into() });
    assert_eq!(owner_view.insert(after).unwrap_err().kind(), ErrorKind::Unauthorized);

    // The same holds on the removed admin's own device once it syncs.
    sync(&mut admin_view, &owner_view);
    assert_eq!(admin_view.state(), owner_view.state());
}

/// An admin being removed removes someone whose entry the remover had already
/// seen: an ordering that makes entries wait for each other.
#[test]
fn removal_wins_through_a_causal_tangle() {
    let c = cast();
    let mut base = c.log.clone();
    let mut publisher_view = base.clone();
    publisher_view.append(&c.publisher, Action::Leave, NOW).unwrap();
    let mut owner_view = publisher_view.clone();
    owner_view.append(&c.owner, Action::Remove { member: c.admin.device_id() }, NOW).unwrap();
    base.append(&c.admin, Action::Remove { member: c.publisher.device_id() }, NOW).unwrap();
    base.append(&c.admin, Action::Rename { name: "Taken over".into() }, NOW).unwrap();
    sync(&mut owner_view, &base);
    assert_eq!(owner_view.state().name(), "Modders");
    assert_eq!(owner_view.state().role(c.admin.device_id()), None);
    assert_eq!(owner_view.state().role(c.publisher.device_id()), None, "they left by themselves");
}

#[test]
fn a_demoted_member_keeps_only_what_the_new_role_allows() {
    let c = cast();
    let mut owner_view = c.log.clone();
    let mut admin_view = c.log.clone();
    owner_view.append(&c.owner, Action::SetRole { member: c.admin.device_id(), role: Role::Publisher }, NOW).unwrap();
    let collection = CollectionId::new();
    admin_view.append(&c.admin, Action::Remove { member: c.member.device_id() }, NOW).unwrap();
    admin_view.append(&c.admin, Action::ShareCollection { collection, name: "Maps".into() }, NOW).unwrap();
    sync(&mut owner_view, &admin_view);
    assert_eq!(owner_view.state().role(c.member.device_id()), Some(Role::Member));
    assert!(owner_view.state().shares(collection), "publishers may share");
}

#[test]
fn concurrent_changes_to_one_thing_are_settled_by_rank_and_caution() {
    let c = cast();
    let target = c.member.device_id();
    // The owner outranks an admin.
    let mut a = c.log.clone();
    let mut b = c.log.clone();
    a.append(&c.owner, Action::Rename { name: "Owner's".into() }, NOW).unwrap();
    b.append(&c.admin, Action::Rename { name: "Admin's".into() }, NOW).unwrap();
    sync(&mut a, &b);
    assert_eq!(a.state().name(), "Owner's");

    // At equal rank a removal beats a promotion, however they hash.
    for _ in 0..8 {
        let mut a = c.log.clone();
        let mut b = c.log.clone();
        a.append(&c.admin, Action::Remove { member: target }, NOW).unwrap();
        b.append(&c.second_admin, Action::SetRole { member: target, role: Role::Publisher }, NOW).unwrap();
        sync(&mut a, &b);
        assert_eq!(a.state().role(target), None);
    }

    // Two admins admitting different devices with one invitation: one gets in,
    // and everyone agrees which.
    let mut base = c.log.clone();
    let (invitation, _) = base.invite(&c.owner, Role::Member, LATER, Vec::new(), NOW).unwrap();
    let (x, y) = (Identity::generate(), Identity::generate());
    let mut a = base.clone();
    let mut b = base.clone();
    a.admit(&c.admin, &invitation.accept(&x, NOW).unwrap(), NOW).unwrap();
    b.admit(&c.second_admin, &invitation.accept(&y, NOW).unwrap(), NOW).unwrap();
    sync(&mut a, &b);
    sync(&mut b, &a);
    assert_eq!(a.state(), b.state());
    assert_eq!([&x, &y].iter().filter(|d| a.state().role(d.device_id()).is_some()).count(), 1);
}

#[test]
fn ownership_moves_and_the_previous_owner_cannot_take_it_back() {
    let c = cast();
    let heir = c.publisher.device_id();
    let mut now_view = c.log.clone();
    now_view.append(&c.owner, Action::TransferOwnership { to: heir }, NOW).unwrap();
    assert_eq!(now_view.state().owner(), Some(heir));
    assert_eq!(now_view.state().role(c.owner.device_id()), Some(Role::Admin));

    // A history written as if the transfer had never happened.
    let mut old = c.log.clone();
    old.append(&c.owner, Action::Remove { member: heir }, NOW).unwrap();
    old.append(&c.owner, Action::Rename { name: "Still mine".into() }, NOW).unwrap();
    sync(&mut now_view, &old);
    assert_eq!(now_view.state().owner(), Some(heir));
    assert_eq!(now_view.state().name(), "Modders");

    now_view.append(&c.owner, Action::Leave, NOW).unwrap();
    assert_eq!(now_view.state().role(c.owner.device_id()), None);
}

#[test]
fn a_new_owner_cannot_slip_away_through_a_concurrent_demotion() {
    let c = cast();
    let heir = c.publisher.device_id();
    let mut owner_view = c.log.clone();
    let mut heir_view = c.log.clone();
    owner_view.append(&c.owner, Action::SetRole { member: heir, role: Role::Member }, NOW).unwrap();
    owner_view.append(&c.owner, Action::TransferOwnership { to: heir }, NOW).unwrap();
    heir_view.append(&c.publisher, Action::Leave, NOW).unwrap();
    sync(&mut owner_view, &heir_view);
    assert_eq!(owner_view.state().owner(), Some(heir));
}

#[test]
fn a_revocation_voids_a_concurrent_join() {
    let c = cast();
    let mut base = c.log.clone();
    let (invitation, _) = base.invite(&c.admin, Role::Member, LATER, Vec::new(), NOW).unwrap();
    let guest = Identity::generate();
    let mut a = base.clone();
    let mut b = base.clone();
    a.admit(&c.second_admin, &invitation.accept(&guest, NOW).unwrap(), NOW).unwrap();
    b.append(&c.admin, Action::RevokeInvite { secret: invitation.secret_hash() }, NOW).unwrap();
    sync(&mut a, &b);
    assert_eq!(a.state().role(guest.device_id()), None);
    assert_eq!(a.state().invite(invitation.secret_hash()), Some(InviteStatus::Revoked));
}

/// Nobody can tell which of two transfers is older, so each device stands by
/// the one it knows, and says so.
#[test]
fn a_second_transfer_by_the_same_owner_is_refused_by_all_who_know_the_first() {
    let c = cast();
    let (mut a, mut b) = (c.log.clone(), c.log.clone());
    a.append(&c.owner, Action::TransferOwnership { to: c.admin.device_id() }, NOW).unwrap();
    b.append(&c.owner, Action::TransferOwnership { to: c.publisher.device_id() }, NOW).unwrap();
    b.append(&c.publisher, Action::Rename { name: "Elsewhere".into() }, NOW).unwrap();
    let (before_a, before_b) = (a.state().clone(), b.state().clone());
    let from_a: Vec<_> = a.missing_for(&b.summary()).into_iter().cloned().collect();
    let from_b: Vec<_> = b.missing_for(&a.summary()).into_iter().cloned().collect();
    let kinds = |report: InsertReport| report.rejected.into_iter().map(|(_, e)| e.kind()).collect::<Vec<_>>();
    assert_eq!(kinds(a.insert_all(from_b)), [ErrorKind::Conflict, ErrorKind::MissingData]);
    assert_eq!(kinds(b.insert_all(from_a)), [ErrorKind::Conflict]);
    assert_eq!((a.state(), b.state()), (&before_a, &before_b));
}

#[test]
fn collections_are_shared_and_withdrawn_by_those_allowed() {
    let mut c = cast();
    let collection = CollectionId::new();
    let share = |name: &str| Action::ShareCollection { collection, name: name.into() };
    let withdraw = Action::WithdrawCollection { collection };
    c.log.append(&c.publisher, share("Maps"), NOW).unwrap();
    assert!(c.log.append(&c.member, withdraw.clone(), NOW).is_err());
    c.log.append(&c.admin, share("Maps v2"), NOW).unwrap();
    assert!(c.log.append(&c.publisher, withdraw.clone(), NOW).is_err(), "now the admin's");
    c.log.append(&c.owner, withdraw, NOW).unwrap();
    assert!(!c.log.state().shares(collection));
}

#[test]
fn sync_sends_what_is_missing_and_order_of_arrival_is_irrelevant() {
    let c = cast();
    let mut behind = c.log.clone();
    let mut ahead = c.log.clone();
    ahead.append(&c.owner, Action::Rename { name: "A".into() }, NOW).unwrap();
    ahead.append(&c.owner, Action::Rename { name: "B".into() }, NOW).unwrap();
    assert_eq!(ahead.missing_for(&behind.heads()).len(), 2);
    assert_eq!(behind.missing_for(&ahead.heads()).len(), behind.entries().len(), "unknown heads");
    assert!(ahead.missing_for(&ahead.heads()).is_empty());

    let mut reversed: Vec<_> = ahead.missing_for(&behind.heads()).into_iter().cloned().collect();
    reversed.reverse();
    assert_eq!(behind.insert(reversed[0].clone()).unwrap_err().kind(), ErrorKind::MissingData);
    let report = behind.insert_all(reversed.clone());
    assert_eq!((report.added, report.known, report.rejected.len()), (2, 0, 0));
    assert_eq!(behind.insert_all(reversed).known, 2);
    assert_eq!(behind.state().name(), "B");
    assert_eq!(behind.heads(), ahead.heads());
}

#[test]
#[ignore = "signs and checks 10,000 entries; run in release mode"]
fn a_group_is_bounded_and_the_owner_has_the_last_word() {
    let Cast { owner, admin, second_admin, publisher, mut log, .. } = cast();
    let rename = |i: usize| Action::Rename { name: format!("n{i}") };
    let collection = CollectionId::new();
    let share = |i: usize| Action::ShareCollection { collection, name: format!("n{i}") };
    let refused = |log: &mut GroupLog, who: &Identity, action: Action| {
        let before = log.state().clone();
        assert_eq!(log.append(who, action, NOW).unwrap_err().kind(), ErrorKind::LimitExceeded);
        assert_eq!(log.state(), &before);
    };

    // One author alone.
    for i in 0..MAX_ENTRIES_PER_PUBLISHER {
        log.append(&publisher, share(i), NOW).unwrap();
    }
    refused(&mut log, &publisher, share(0));
    for i in 0..MAX_ENTRIES_PER_AUTHOR {
        log.append(&admin, rename(i), NOW).unwrap();
    }
    refused(&mut log, &admin, rename(0));
    // Leaving is always possible.
    log.clone().append(&admin, Action::Leave, NOW).unwrap();

    // Everyone together, up to what is kept for the owner.
    let made = log.entries().len();
    for i in made..MAX_ENTRIES - RESERVED_FOR_OWNER {
        log.append(&second_admin, rename(i), NOW).unwrap();
    }
    refused(&mut log, &second_admin, rename(0));
    log.append(&owner, Action::Remove { member: second_admin.device_id() }, NOW).unwrap();
    let made = log.entries().len();
    for i in made..MAX_ENTRIES {
        log.append(&owner, rename(i), NOW).unwrap();
    }
    refused(&mut log, &owner, rename(0));

    // All of it survives being stored.
    let stored: Vec<_> = log.entries().cloned().collect();
    let (loaded, report) = GroupLog::load(stored, log.genesis_hash()).unwrap();
    assert_eq!((report.added, report.rejected.len()), (MAX_ENTRIES - 1, 0));
    assert_eq!(loaded.state(), log.state());
}

#[test]
#[ignore = "signs and checks thousands of entries; run in release mode"]
fn members_and_collections_are_bounded() {
    let Cast { owner, admin, mut log, .. } = cast();
    let admit_one = |log: &mut GroupLog| {
        let (invitation, _) = log.invite(&owner, Role::Member, LATER, Vec::new(), NOW).unwrap();
        let acceptance = invitation.accept(&Identity::generate(), NOW).unwrap();
        log.admit(&owner, &acceptance, NOW)
    };
    for _ in log.state().members().len()..MAX_MEMBERS {
        admit_one(&mut log).unwrap();
    }
    assert_eq!(admit_one(&mut log).unwrap_err().kind(), ErrorKind::LimitExceeded);
    assert_eq!(log.state().members().len(), MAX_MEMBERS);

    let share = |collection| Action::ShareCollection { collection, name: "Project".into() };
    let first = CollectionId::new();
    log.append(&admin, share(first), NOW).unwrap();
    for _ in 1..MAX_COLLECTIONS {
        log.append(&admin, share(CollectionId::new()), NOW).unwrap();
    }
    assert_eq!(log.append(&admin, share(CollectionId::new()), NOW).unwrap_err().kind(), ErrorKind::LimitExceeded);
    // Withdrawing one makes room.
    log.append(&admin, Action::WithdrawCollection { collection: first }, NOW).unwrap();
    log.append(&admin, share(CollectionId::new()), NOW).unwrap();
}
