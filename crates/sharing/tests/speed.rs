//! Timings for the hot paths. Run in release mode:
//! `cargo test -p udm-sharing --release --test speed -- --ignored --nocapture`

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use common::*;
use udm_core::CollectionId;
use udm_sharing::{Access, Action, GroupLog, Identity, Invitation, InviteScope, Role};

#[test]
#[ignore = "measurement, not a check"]
fn large_group() {
    let owner = Identity::generate();
    let admins: Vec<Identity> = (0..3).map(|_| Identity::generate()).collect();
    let mut log = GroupLog::create(&owner, "Big", NOW).unwrap();
    for admin in &admins {
        add_member(&mut log, &owner, admin, Role::Admin);
    }
    let people: Vec<Identity> = (0..500).map(|_| Identity::generate()).collect();
    for who in &people {
        add_member(&mut log, &owner, who, Role::Member);
    }
    let start = Instant::now();
    let chain = 8_990 - log.entries().len() - 3 * 400;
    for i in 0..chain {
        log.append(&admins[i % 3], Action::Rename { name: format!("n{i}") }, NOW).unwrap();
    }
    println!("append {chain} entries: {:?} each", start.elapsed() / chain as u32);

    // Three long branches.
    let mut branches: Vec<GroupLog> = (0..3).map(|_| log.clone()).collect();
    for (branch, admin) in branches.iter_mut().zip(&admins) {
        for i in 0..400 {
            branch.append(admin, Action::Rename { name: format!("b{i}") }, NOW).unwrap();
        }
    }
    for branch in &branches {
        let missing = branch.missing_for(&log.heads()).into_iter().cloned().collect();
        let start = Instant::now();
        let report = log.insert_all(missing);
        println!("merge a branch of {}: {:?}", report.added, start.elapsed());
    }

    let entries: Vec<_> = log.entries().cloned().collect();
    let start = Instant::now();
    let (mut loaded, report) = GroupLog::load(entries.clone(), log.genesis_hash()).unwrap();
    assert!(report.rejected.is_empty());
    println!("load {} entries, three heads: {:?}", report.added + 1, start.elapsed());

    let start = Instant::now();
    let single = entries[..2000].to_vec();
    let (mut one_by_one, _) = GroupLog::load(vec![single[0].clone()], log.genesis_hash()).unwrap();
    for entry in &single[1..] {
        one_by_one.insert(entry.clone()).unwrap();
    }
    println!("load 2000 one at a time (one core): {:?}", start.elapsed());

    let collection = CollectionId::new();
    loaded.append(&owner, Action::ShareCollection { collection, name: "c".into() }, NOW).unwrap();
    let (own, friends, blocked) = (BTreeSet::new(), BTreeMap::new(), BTreeSet::new());
    let accepted = BTreeSet::from([(loaded.id(), collection)]);
    let groups = [loaded.state()];
    let access = Access {
        me: owner.device_id(),
        own: &own,
        groups: &groups,
        accepted: &accepted,
        friends: &friends,
        blocked: &blocked,
    };
    let start = Instant::now();
    let allowed = (0..1_000_000).filter(|i| access.may_download(people[i % 500].device_id(), collection)).count();
    println!("may_download incl. deriving the device id: {:?} each", start.elapsed() / allowed as u32);

    let invitation = Invitation::create(&owner, InviteScope::Friend, NOW + 1, Vec::new(), NOW).unwrap();
    let text = invitation.to_text();
    let start = Instant::now();
    for _ in 0..10_000 {
        Invitation::parse(&text).unwrap();
    }
    println!("parse an invitation of {} characters: {:?}", text.len(), start.elapsed() / 10_000);
}

fn rename(i: usize) -> Action {
    Action::Rename { name: format!("n{}", i % 9) }
}

/// The floor for everything above: one entry costs its author a signature and
/// everybody else a verification.
#[test]
#[ignore = "measurement, not a check"]
fn signatures() {
    let c = cast();
    let entry = forge(&c.owner, c.log.id(), c.log.heads(), NOW, rename(1));
    let start = Instant::now();
    for _ in 0..20_000 {
        std::hint::black_box(c.owner.sign("udm group entry v1", entry.payload.clone()));
    }
    println!("sign: {:?} each", start.elapsed() / 20_000);
    let start = Instant::now();
    for _ in 0..20_000 {
        udm_sharing::verify_signature("udm group entry v1", &entry).unwrap();
    }
    println!("verify: {:?} each", start.elapsed() / 20_000);
}

/// Members who act at the same time and hear of each other a little later.
#[test]
#[ignore = "measurement, not a check"]
fn busy_group() {
    let c = cast();
    let mut log = c.log.clone();
    let people = [&c.owner, &c.admin, &c.second_admin];
    let mut last = 0;
    while log.entries().len() < 8_990 {
        let round = log.clone();
        let made = round.entries().len();
        for (i, who) in people.into_iter().enumerate() {
            log.insert(forge(who, log.id(), round.heads(), NOW, rename(made + i))).unwrap();
        }
        let start = Instant::now();
        log.append(people[made % 3], rename(1), NOW).unwrap();
        last = start.elapsed().as_micros();
    }
    let entries: Vec<_> = log.entries().cloned().collect();
    let start = Instant::now();
    let (_, report) = GroupLog::load(entries, log.genesis_hash()).unwrap();
    println!("busy group: load {} entries: {:?}; last merge {last} us", report.added + 1, start.elapsed());
    assert!(report.rejected.is_empty());
}

/// The most expensive histories insiders could write.
#[test]
#[ignore = "measurement, not a check"]
fn hostile_histories() {
    let c = cast();
    let mut log = c.log.clone();
    let made = log.entries().len();
    for i in made..3_990 {
        log.append(&c.owner, rename(i), NOW).unwrap();
    }
    let admins = [&c.admin, &c.second_admin];

    // Every entry a branch of its own from the same point, or from old ones.
    let heads = log.heads();
    let from_one: Vec<_> =
        (0..3_000).map(|i| forge(admins[i % 2], log.id(), heads.clone(), NOW + i as i64, rename(i))).collect();
    let old: Vec<_> = log.entries().skip(500).map(hash).collect();
    let from_old: Vec<_> =
        (0..3_000).map(|i| forge(admins[i % 2], log.id(), vec![old[i]], NOW + i as i64, rename(i))).collect();
    for (what, forks) in [("one point", from_one), ("3000 points", from_old)] {
        let mut receiver = log.clone();
        let start = Instant::now();
        let report = receiver.insert_all(forks.clone());
        println!("forks from {what}: {} of 3000 accepted in {:?}", report.added, start.elapsed());
        let all = log.entries().cloned().chain(forks).collect();
        let start = Instant::now();
        let (_, report) = GroupLog::load(all, log.genesis_hash()).unwrap();
        println!("forks from {what}: load all {}: {:?}", report.added + 1, start.elapsed());
    }

    // Two who join their branches at every step, so that nothing ever settles.
    let mut parents = c.log.heads();
    let mut ladder: Vec<_> = c.log.entries().cloned().collect();
    for i in 0..3_900 {
        let demote = Action::SetRole { member: c.publisher.device_id(), role: [Role::Member, Role::Publisher][i % 2] };
        let step = [
            forge(&c.admin, log.id(), parents.clone(), NOW, demote),
            forge(&c.second_admin, log.id(), parents, NOW, rename(i)),
        ];
        parents = step.iter().map(hash).collect();
        ladder.extend(step);
    }
    let start = Instant::now();
    let (_, report) = GroupLog::load(ladder, log.genesis_hash()).unwrap();
    println!("ladder: {} accepted, {} refused: {:?}", report.added, report.rejected.len(), start.elapsed());

    // The same, but each hears of the other a step late.
    let mut lagged: Vec<_> = c.log.entries().cloned().collect();
    let mut tips = [[c.log.heads()[0]; 2]; 2];
    for i in 0..3_900 {
        let made = [(&c.admin, 0), (&c.second_admin, 1)].map(|(who, own)| {
            let mut parents = vec![tips[1][own], tips[0][1 - own]];
            parents.truncate(if i < 2 { 1 } else { 2 });
            forge(who, log.id(), parents, NOW, rename(i))
        });
        tips = [tips[1], [hash(&made[0]), hash(&made[1])]];
        lagged.extend(made);
    }
    let start = Instant::now();
    let (_, report) = GroupLog::load(lagged, log.genesis_hash()).unwrap();
    println!("lagged ladder: {} accepted, {} refused: {:?}", report.added, report.rejected.len(), start.elapsed());

    // Two who never hear of each other, one of them taking rights away.
    let mut lines: Vec<_> = c.log.entries().cloned().collect();
    let mut tips = [c.log.heads(), c.log.heads()];
    for i in 0..3_900 {
        let demote = Action::SetRole { member: c.publisher.device_id(), role: [Role::Member, Role::Publisher][i % 2] };
        for (tip, (who, action)) in tips.iter_mut().zip([(&c.admin, demote), (&c.second_admin, rename(i))]) {
            lines.push(forge(who, log.id(), tip.clone(), NOW, action));
            *tip = vec![hash(&lines[lines.len() - 1])];
        }
    }
    let start = Instant::now();
    let (_, report) = GroupLog::load(lines, log.genesis_hash()).unwrap();
    println!("two lines: {} accepted, {} refused: {:?}", report.added, report.rejected.len(), start.elapsed());

    // Both together: two long lines, then steps that each hear of the other a
    // step late, so that every one of them has to sort out all of it again.
    let mut both: Vec<_> = c.log.entries().cloned().collect();
    let mut tips = [c.log.heads()[0]; 2];
    let mut before = tips;
    for i in 0..3_900 {
        let demote = Action::SetRole { member: c.publisher.device_id(), role: [Role::Member, Role::Publisher][i % 2] };
        let made = [(&c.admin, 0, demote), (&c.second_admin, 1, rename(i))].map(|(who, own, action)| {
            let mut parents = vec![tips[own]];
            if i > 3_500 {
                parents.push(before[1 - own]);
                parents.sort_unstable();
            }
            forge(who, log.id(), parents, NOW, action)
        });
        before = tips;
        tips = [hash(&made[0]), hash(&made[1])];
        both.extend(made);
    }
    let start = Instant::now();
    let (_, report) = GroupLog::load(both, log.genesis_hash()).unwrap();
    println!("lines, then ladder: {} accepted, {} refused: {:?}", report.added, report.rejected.len(), start.elapsed());

    // Former admins who leave again and again, long after the fact.
    let mut gone: Vec<_> = c.log.entries().cloned().collect();
    let mut tips = [c.log.heads(), c.log.heads()];
    for i in 0..3_000 {
        for (tip, who) in tips.iter_mut().zip(admins) {
            gone.push(forge(who, log.id(), tip.clone(), NOW, rename(i)));
            *tip = vec![hash(&gone[gone.len() - 1])];
        }
    }
    for i in 0..250 {
        gone.extend(admins.map(|who| forge(who, log.id(), c.log.heads(), NOW + i, Action::Leave)));
    }
    let start = Instant::now();
    let (_, report) = GroupLog::load(gone, log.genesis_hash()).unwrap();
    println!("departures: {} accepted, {} refused: {:?}", report.added, report.rejected.len(), start.elapsed());
}
