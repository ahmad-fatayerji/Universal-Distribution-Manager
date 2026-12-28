//! Random groups, and what insiders gain by writing history afterwards.

mod common;

use std::sync::OnceLock;

use common::*;
use proptest::prelude::*;
use udm_core::release::SignedBytes;
use udm_core::{CollectionId, DeviceId, ErrorKind};
use udm_sharing::{Action, GroupLog, GroupState, Identity, Invitation, Role};

/// What somebody tries on their own copy of the log.
#[derive(Debug, Clone)]
struct Move {
    who: usize,
    target: usize,
    what: u8,
    /// Another copy to learn from first.
    hear: Option<usize>,
}

const PEOPLE: usize = 8;

fn moves(max: usize) -> impl Strategy<Value = Vec<Move>> {
    // The owner and admins get more turns, as most changes are theirs.
    let who = prop_oneof![3 => 0..3usize, 2 => 0..PEOPLE];
    let one = (who, 0..PEOPLE, 0..16u8, proptest::option::weighted(0.4, 0..PEOPLE))
        .prop_map(|(who, target, what, hear)| Move { who, target, what, hear });
    proptest::collection::vec(one, 1..max)
}

/// Five members with every role and three guests who may be invited.
struct World {
    people: &'static [Identity],
    base: GroupLog,
    invitations: Vec<Invitation>,
}

impl World {
    fn new() -> Self {
        // Founding a group takes many signatures, so all cases begin with one.
        static BASE: OnceLock<(Vec<Identity>, GroupLog)> = OnceLock::new();
        let (people, base) = BASE.get_or_init(|| {
            let Cast { owner, admin, second_admin, publisher, member, log } = cast();
            let mut people = vec![owner, admin, second_admin, publisher, member];
            people.resize_with(PEOPLE, Identity::generate);
            (people, log)
        });
        Self { people, base: base.clone(), invitations: Vec::new() }
    }

    fn id(&self, of: usize) -> DeviceId {
        self.people[of].device_id()
    }

    /// Refused attempts are part of the exercise.
    fn act(&mut self, log: &mut GroupLog, who: usize, m: &Move, step: usize) {
        let me = &self.people[who];
        let member = self.id(m.target);
        let collection = CollectionId(udm_core::GroupId(Default::default()).0);
        let action = match m.what {
            0 | 1 => Action::Remove { member },
            2 => Action::SetRole { member, role: Role::Member },
            3 => Action::SetRole { member, role: Role::Publisher },
            4 | 5 => Action::SetRole { member, role: Role::Admin },
            6 => Action::TransferOwnership { to: member },
            7 => Action::Leave,
            8 => Action::ShareCollection { collection, name: format!("c{step}") },
            9 => Action::WithdrawCollection { collection },
            10 => Action::Rename { name: format!("n{step}") },
            11 | 12 => {
                let role = [Role::Member, Role::Publisher, Role::Admin][m.target % 3];
                if let Ok((invitation, _)) = log.invite(me, role, LATER, Vec::new(), NOW) {
                    self.invitations.push(invitation);
                }
                return;
            }
            _ => {
                let Some(invitation) = self.invitations.iter().rev().nth(m.target % 3) else { return };
                if m.what == 13 {
                    Action::RevokeInvite { secret: invitation.secret_hash() }
                } else if let Ok(acceptance) = invitation.accept(&self.people[m.target], NOW) {
                    let _refused = log.admit(me, &acceptance, NOW);
                    return;
                } else {
                    return;
                }
            }
        };
        let _refused = log.append(me, action, NOW);
    }

    /// Everybody acts on their own copy. Returns every copy that ever was.
    fn live(&mut self, moves: &[Move]) -> (Vec<GroupLog>, GroupLog) {
        let mut views = vec![self.base.clone(); PEOPLE];
        let mut past = vec![self.base.clone()];
        for (step, m) in moves.iter().enumerate() {
            let mut view = views[m.who].clone();
            if let Some(from) = m.hear {
                sync(&mut view, &views[from]);
            }
            self.act(&mut view, m.who, m, step);
            past.push(view.clone());
            views[m.who] = view;
        }
        let mut all = self.base.clone();
        views.iter().for_each(|view| sync(&mut all, view));
        (past, all)
    }

    /// One insider goes back to `from` and carries on as if nothing since had
    /// happened. Returns what they wrote.
    fn rewrite(&mut self, from: &GroupLog, rogue: usize, moves: &[Move]) -> Vec<SignedBytes> {
        let mut fork = from.clone();
        for (step, m) in moves.iter().enumerate() {
            self.act(&mut fork, rogue, m, 1_000 + step);
        }
        fork.entries().skip(from.entries().len()).cloned().collect()
    }
}

fn config() -> ProptestConfig {
    ProptestConfig {
        // Debug builds verify signatures slowly. For a thorough run use
        // PROPTEST_CASES=5000 and --release.
        cases: std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(12),
        failure_persistence: None,
        max_shrink_iters: 2_000,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config())]

    /// Whatever order entries arrive in, and however often somebody forked, all
    /// devices with the same entries hold the same state, and a group always
    /// has one owner.
    #[test]
    fn logs_converge(
        honest in moves(30),
        forked in moves(12),
        rogue in 0..PEOPLE,
        from in any::<prop::sample::Index>(),
        seed in any::<u64>(),
    ) {
        let mut world = World::new();
        let (past, mut log) = world.live(&honest);
        let written = world.rewrite(from.get(&past), rogue, &forked);
        for (_, error) in log.insert_all(written).rejected {
            // A second transfer, and what follows it.
            prop_assert!(matches!(error.kind(), ErrorKind::Conflict | ErrorKind::MissingData), "{}", error);
        }
        prop_assert_eq!(log.state().members().values().filter(|role| **role == Role::Owner).count(), 1);

        let mut entries: Vec<SignedBytes> = log.entries().cloned().collect();
        entries.sort_by_key(|e| udm_core::Hasher::new().update(&seed.to_le_bytes()).update(&e.payload).finish());
        let (at_once, report) = GroupLog::load(entries.clone(), log.genesis_hash()).unwrap();
        prop_assert!(report.rejected.is_empty());
        prop_assert_eq!(at_once.state(), log.state());
        prop_assert_eq!(at_once.heads(), log.heads());

        // One at a time, retrying what came too early.
        let genesis = log.entries().next().unwrap().clone();
        let (mut one_by_one, _) = GroupLog::load(vec![genesis], log.genesis_hash()).unwrap();
        while !entries.is_empty() {
            let before = entries.len();
            entries.retain(|e| match one_by_one.insert(e.clone()) {
                Ok(_) => false,
                Err(error) => {
                    assert_eq!(error.kind(), ErrorKind::MissingData, "{error}");
                    true
                }
            });
            prop_assert!(entries.len() < before);
        }
        prop_assert_eq!(one_by_one.state(), log.state());
    }

    /// The owner removes an admin while everyone else carries on, hearing each
    /// other or not: nothing the admin did meanwhile survives.
    #[test]
    fn a_removal_voids_everything_the_member_does_meanwhile(others in moves(24)) {
        let mut world = World::new();
        // The owner stays out until then, so that nobody is removed by accident.
        let others: Vec<Move> = others.into_iter().map(|m| Move { who: m.who.max(1), ..m }).collect();
        let (_, meanwhile) = world.live(&others);
        let admin = world.id(1);
        let mut log = world.base.clone();
        log.append(&world.people[0], Action::Remove { member: admin }, NOW).unwrap();
        let mut without = log.clone();
        sync(&mut log, &meanwhile);
        prop_assert_eq!(log.state().role(admin), None);
        prop_assert!(log.state().collections().values().all(|shared| shared.shared_by != admin));

        // The same as if the admin had never written any of it.
        let theirs = |entry: &&SignedBytes| read(entry).author != admin;
        let kept: Vec<_> = meanwhile.entries().skip(world.base.entries().len()).filter(theirs).cloned().collect();
        let report = without.insert_all(kept);
        if report.rejected.is_empty() {
            prop_assert_eq!(log.state(), without.state());
        }
    }

    /// Writing history afterwards gives nobody more than they could do today.
    /// Once the owner has built upon the true history it is out of reach.
    #[test]
    fn hindsight_gives_no_power(
        honest in moves(30),
        forked in moves(12),
        rogue in 0..PEOPLE,
        from in any::<prop::sample::Index>(),
        settled in any::<bool>(),
    ) {
        let mut world = World::new();
        let (past, mut log) = world.live(&honest);
        let me = world.id(rogue);
        if log.state().owner() == Some(me) {
            return Ok(());
        }
        if settled {
            let owner = world.people.iter().find(|p| log.state().owner() == Some(p.device_id())).unwrap();
            log.append(owner, Action::Rename { name: "Settled".into() }, NOW).unwrap();
        }
        let before = log.state().clone();
        let written = world.rewrite(from.get(&past), rogue, &forked);
        log.insert_all(written);
        let after = log.state();
        let others = |state: &GroupState, least: Role| -> Vec<(DeviceId, Role)> {
            let kept = state.members().iter().filter(|(id, role)| **id != me && **role >= least);
            kept.map(|(id, role)| (*id, *role)).collect()
        };
        prop_assert_eq!(others(&before, Role::Admin), others(after, Role::Admin));
        prop_assert!(after.role(me) <= before.role(me), "{:?} -> {:?}", before.role(me), after.role(me));
        match before.role(me) {
            None if settled => prop_assert_eq!(&before, after),
            Some(Role::Member | Role::Publisher) if settled => {
                prop_assert_eq!(others(&before, Role::Member), others(after, Role::Member));
                prop_assert_eq!(before.name(), after.name());
                for invitation in &world.invitations {
                    let secret = invitation.secret_hash();
                    prop_assert_eq!(before.invite(secret), after.invite(secret));
                }
            }
            _ => {}
        }
    }
}
