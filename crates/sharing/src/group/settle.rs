//! From a set of entries to the state they form: the order in which concurrent
//! entries count, and what removals leave of them. The rules are explained in
//! the module documentation of [`super`].

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use udm_core::DeviceId;

use super::bits::Bits;
use super::entry::Checked;
use super::state::{GroupState, Priority, Step};
use super::{Action, Role};

/// An accepted entry and its place in the graph. Entries are numbered in the
/// order accepted, so an entry's ancestors always have smaller numbers.
#[derive(Clone)]
pub(super) struct Node {
    pub checked: Checked,
    /// The entries it names, in ascending order.
    pub parents: Vec<u32>,
    /// Every entry this one follows, directly or not.
    pub ancestors: Bits,
    /// Every entry that neither follows this one nor is followed by it.
    pub concurrent: Bits,
    pub priority: Priority,
    /// The entry that gave the author the role this one was written with.
    pub grant: u32,
    /// What it does to concurrent entries.
    pub restricts: Option<Restriction>,
}

/// How an entry limits entries that its author did not know of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Restriction {
    /// The author handed the group on and has no say in any other future.
    HandedOn,
    /// The author left. What others already built upon stays.
    Left,
    /// The member keeps no more than this role, or nothing.
    Limits(DeviceId, Option<Role>),
}

/// How entries with the same author's role are ordered, and how an entry
/// restricts others. `held` is the role a member has before it.
pub(super) fn weigh(action: &Action, held: impl Fn(DeviceId) -> Option<Role>) -> (u8, Option<Restriction>) {
    match action {
        // An owner cannot leave, so these two never compete.
        Action::TransferOwnership { .. } => (3, Some(Restriction::HandedOn)),
        Action::Leave => (3, Some(Restriction::Left)),
        Action::Remove { member } => (2, Some(Restriction::Limits(*member, None))),
        Action::RevokeInvite { .. } | Action::WithdrawCollection { .. } => (2, None),
        Action::SetRole { member, role } if held(*member) > Some(*role) => {
            (1, Some(Restriction::Limits(*member, Some(*role))))
        }
        _ => (0, None),
    }
}

/// The state formed by `set`, which holds all ancestors of its entries, given
/// the `state` formed by `done`, which is a part of it that everything else in
/// it follows.
pub(super) fn settle(nodes: &[Node], set: &Bits, done: &Bits, mut state: GroupState) -> GroupState {
    let mut tangle = Vec::new();
    let mut reach = 0;
    for at in set.clone().without(done).iter() {
        tangle.push(at);
        reach = reach.max(nodes[at as usize].concurrent.last_common(set).unwrap_or(0));
        // Once nothing further on is concurrent with anything so far, all of it
        // follows, and this much can be sorted out on its own.
        if reach <= at {
            untangle(nodes, &tangle, &mut state);
            tangle.clear();
        }
    }
    state
}

/// Applies entries that everything else precedes or follows as a whole.
fn untangle(nodes: &[Node], tangle: &[u32], state: &mut GroupState) {
    // An entry that concurrent changes made impossible has no effect.
    let mut apply = |at: u32, priority: Priority, ceiling: Option<Role>| {
        let Node { checked, ancestors, .. } = &nodes[at as usize];
        let _no_effect = state.apply(&Step { checked, ancestors, index: at, priority, ceiling, accepting: false });
    };
    if let [at] = *tangle {
        return apply(at, nodes[at as usize].priority, Some(Role::Owner));
    }
    let ceilings = Ceilings::of(nodes, tangle);
    // An entry whose author was demoted concurrently ranks by what is left of
    // the author's role. Where a void entry goes does not matter.
    let rank = |at: u32| {
        let (_, weight, hash) = nodes[at as usize].priority;
        (ceilings.standing(at).unwrap_or(Role::Member), weight, hash)
    };
    for (priority, at) in strongest_first(tangle, |at| &nodes[at as usize].parents, rank) {
        apply(at, priority, ceilings.left(at));
    }
}

/// The strongest entry, after its own history in the same manner, then the
/// strongest of what is left, and so on.
fn strongest_first<'a, R: Ord>(
    tangle: &[u32],
    parents: impl Fn(u32) -> &'a [u32],
    rank: impl Fn(u32) -> R,
) -> Vec<(R, u32)> {
    let Some((&first, &last)) = tangle.first().zip(tangle.last()) else { return Vec::new() };
    let within = |at: u32| parents(at).iter().copied().filter(|&parent| parent >= first);
    let mut followers = vec![0u32; (last - first + 1) as usize];
    tangle.iter().flat_map(|&at| within(at)).for_each(|parent| followers[(parent - first) as usize] += 1);

    // Found from the end: of the entries that nothing left follows, the weakest
    // goes last.
    let unfollowed = tangle.iter().copied().filter(|&at| followers[(at - first) as usize] == 0);
    let mut weakest: BinaryHeap<_> = unfollowed.map(|at| Reverse((rank(at), at))).collect();
    let mut order = Vec::with_capacity(tangle.len());
    while let Some(Reverse((of, at))) = weakest.pop() {
        order.push((of, at));
        for parent in within(at) {
            let left = &mut followers[(parent - first) as usize];
            *left -= 1;
            if *left == 0 {
                weakest.push(Reverse((rank(parent), parent)));
            }
        }
    }
    order.reverse();
    order
}

/// The most authority each entry of a tangle may be applied with, given what
/// concurrent entries take away. `None` voids it.
struct Ceilings<'a> {
    nodes: &'a [Node],
    tangle: &'a [u32],
    first: u32,
    /// Indexed from the first entry of the tangle.
    left: Vec<Option<Role>>,
    /// The entries of the tangle by author, once anything is restricted at all.
    by_author: HashMap<DeviceId, Vec<u32>>,
}

impl<'a> Ceilings<'a> {
    fn of(nodes: &'a [Node], tangle: &'a [u32]) -> Self {
        let (first, last) = (tangle[0], tangle[tangle.len() - 1]);
        let left = vec![Some(Role::Owner); (last - first + 1) as usize];
        let mut ceilings = Self { nodes, tangle, first, left, by_author: HashMap::new() };
        let mut restrictive: Vec<_> =
            tangle.iter().filter_map(|&at| nodes[at as usize].restricts.map(|how| (at, how))).collect();
        if restrictive.is_empty() {
            return ceilings;
        }
        for &at in tangle {
            ceilings.by_author.entry(ceilings.author(at)).or_default().push(at);
        }
        let gone = ceilings.left_in_vain(&restrictive);
        // The strongest first, so that what is itself void restricts nobody.
        restrictive.sort_unstable_by_key(|&(at, _)| Reverse(nodes[at as usize].priority));
        for (at, how) in restrictive {
            match how {
                Restriction::HandedOn => ceilings.lower(at, ceilings.author(at), None, |_, _| true),
                Restriction::Left => ceilings.leave(at, &gone),
                Restriction::Limits(member, role) => ceilings.limit(at, member, role),
            }
        }
        ceilings
    }

    fn author(&self, at: u32) -> DeviceId {
        self.nodes[at as usize].checked.entry.author
    }

    fn left(&self, at: u32) -> Option<Role> {
        self.left[(at - self.first) as usize]
    }

    /// What is left of the role an entry was written with.
    fn standing(&self, at: u32) -> Option<Role> {
        self.left(at).min(Some(self.nodes[at as usize].priority.0))
    }

    /// What `author` wrote without knowing of `at`, and without its author
    /// knowing of that.
    fn unaware(&self, author: DeviceId, at: u32) -> impl Iterator<Item = u32> {
        let concurrent = &self.nodes[at as usize].concurrent;
        let theirs = self.by_author.get(&author).map_or(&[][..], Vec::as_slice);
        theirs.iter().copied().filter(|&other| concurrent.contains(other))
    }

    /// Lowers the ceiling of every entry by `author` that is concurrent with
    /// `at` and that `applies` to. Departures are exempt.
    fn lower(&mut self, at: u32, author: DeviceId, to: Option<Role>, applies: impl Fn(&Self, u32) -> bool) {
        let departure = |other: u32| self.nodes[other as usize].restricts == Some(Restriction::Left);
        let affected: Vec<u32> = self
            .unaware(author, at)
            .filter(|&other| self.left(other) > to && !departure(other) && applies(self, other))
            .collect();
        for other in affected {
            self.left[(other - self.first) as usize] = to;
        }
    }

    fn limit(&mut self, at: u32, member: DeviceId, role: Option<Role>) {
        // Acting against others takes an admin, and one whose promotion counts.
        // Only owners promote to admin, and only a transfer voids what an owner
        // did, so that was settled before.
        let Node { grant, priority: (own, ..), .. } = self.nodes[at as usize];
        let void_grant = grant >= self.first && self.left(grant).is_none();
        if void_grant || self.standing(at) < Some(Role::Admin) {
            return;
        }
        // An admin has no say over what a fellow admin or the owner did, even if
        // they claim to remember them as less.
        self.lower(at, member, role, |this, other| this.standing(other) < Some(own));
    }

    /// Entries whose authors left without knowing of them.
    fn left_in_vain(&self, restrictive: &[(u32, Restriction)]) -> Bits {
        let mut gone = Bits::default();
        for &(at, _) in restrictive.iter().filter(|(_, how)| *how == Restriction::Left) {
            self.unaware(self.author(at), at).for_each(|other| gone.insert(other));
        }
        gone
    }

    fn leave(&mut self, at: u32, gone: &Bits) {
        let author = self.author(at);
        if self.unaware(author, at).next().is_none() {
            return;
        }
        // Somebody may leave, and then act as if they had not. Or act, and then
        // claim to have left long ago, to undo what they did. So it counts only
        // as far as others of the same standing or above have built upon it.
        // Those who left in the same manner do not vouch for each other.
        let mut built_upon =
            [Role::Member, Role::Publisher, Role::Admin, Role::Owner].map(|role| (role, Bits::default()));
        let concurrent = &self.nodes[at as usize].concurrent;
        // From the end, where few entries cover the history of most others.
        for &other in self.tangle.iter().rev() {
            if !concurrent.contains(other) || gone.contains(other) || self.author(other) == author {
                continue;
            }
            for (role, before) in &mut built_upon {
                if Some(*role) <= self.standing(other) && !before.contains(other) {
                    before.union(&self.nodes[other as usize].ancestors);
                }
            }
        }
        self.lower(at, author, None, |this, other| {
            built_upon.iter().all(|(role, before)| Some(*role) != this.standing(other) || !before.contains(other))
        });
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Word for word what the documentation says, and slow.
    fn by_definition(of: &mut Vec<u32>, parents: &[Vec<u32>], rank: &[u32], order: &mut Vec<u32>) {
        while let Some(&strongest) = of.iter().max_by_key(|&&at| rank[at as usize]) {
            let mut history = Vec::new();
            let mut stack = vec![strongest];
            while let Some(at) = stack.pop() {
                for &parent in parents[at as usize].iter().filter(|parent| of.contains(parent)) {
                    if !history.contains(&parent) {
                        history.push(parent);
                        stack.push(parent);
                    }
                }
            }
            of.retain(|at| *at != strongest && !history.contains(at));
            by_definition(&mut history, parents, rank, order);
            order.push(strongest);
        }
    }

    proptest! {
        #[test]
        fn the_order_is_the_documented_one(
            links in proptest::collection::vec(proptest::collection::vec(any::<prop::sample::Index>(), 0..4), 1..14),
            rank in Just((0..14u32).collect::<Vec<_>>()).prop_shuffle(),
        ) {
            let parents: Vec<Vec<u32>> = links
                .iter()
                .enumerate()
                .map(|(at, links)| {
                    let mut parents: Vec<u32> =
                        links.iter().filter(|_| at > 0).map(|link| link.index(at) as u32).collect();
                    parents.sort_unstable();
                    parents.dedup();
                    parents
                })
                .collect();
            let all: Vec<u32> = (0..links.len() as u32).collect();
            let mut expected = Vec::new();
            by_definition(&mut all.clone(), &parents, &rank, &mut expected);
            let order = strongest_first(&all, |at| &parents[at as usize], |at| rank[at as usize]);
            prop_assert_eq!(order.into_iter().map(|(_, at)| at).collect::<Vec<_>>(), expected);
        }
    }
}
