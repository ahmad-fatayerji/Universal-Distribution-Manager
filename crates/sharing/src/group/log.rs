//! The hash-linked log: accepting entries and exchanging them with other
//! members.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use udm_core::release::SignedBytes;
use udm_core::{ContentHash, DeviceId, Error, ErrorKind, GroupId, Result};

use super::bits::Bits;
use super::entry::Checked;
use super::settle::{Node, Restriction, settle, weigh};
use super::state::Step;
use super::{Action, Entry, GroupState, InviteStatus, Role};
use crate::Identity;
use crate::invite::{Acceptance, Invitation, InviteScope};

/// Most entries one group may ever have.
pub const MAX_ENTRIES: usize = 10_000;
/// The last of them are the owner's alone, so that a flood cannot keep the
/// owner from removing whoever caused it.
pub const RESERVED_FOR_OWNER: usize = 1_000;
/// Most entries accepted from one admin or owner.
pub const MAX_ENTRIES_PER_AUTHOR: usize = 4_000;
/// The same for everyone else, who can do much less.
pub const MAX_ENTRIES_PER_PUBLISHER: usize = 1_000;
/// How many entries of one author may ignore an earlier one of their own. That
/// takes two devices with one identity, or bad intentions.
pub const MAX_FORKS_PER_AUTHOR: usize = 256;
/// Most parents one entry may name.
pub const MAX_PARENTS: usize = 64;
/// States remembered, so that extending a branch or forking from the same
/// place again is cheap.
const REMEMBERED_STATES: usize = 8;
/// Members only pass on what they accepted, and everyone accepts by the same
/// rules. Whoever sends this many impermissible entries is not worth more work.
const MAX_IMPERMISSIBLE: usize = 16;

/// Whether an entry was new.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inserted {
    Added,
    Known,
}

/// What became of a batch of entries.
#[derive(Debug, Default)]
pub struct InsertReport {
    /// How many are new. They are the last ones of [`GroupLog::entries`].
    pub added: usize,
    pub known: usize,
    /// Entries that were not accepted, with the hash of their content.
    ///
    /// `MissingData`: something before them is missing. `LimitExceeded`: the
    /// author or the group made too many. `Conflict`: a second transfer by an
    /// owner who had already handed the group on. Everything else means that
    /// whoever sent the batch does not follow the rules.
    pub rejected: Vec<(ContentHash, Error)>,
}

#[derive(Clone, Copy, Default)]
struct Made {
    entries: usize,
    forks: usize,
    last: Option<u32>,
}

/// Everything about an entry that follows from its place in the log.
struct Verdict {
    parents: Vec<u32>,
    ancestors: Bits,
    concurrent: Bits,
    is_fork: bool,
    role: Role,
    grant: u32,
    weight: u8,
    restricts: Option<Restriction>,
    /// After the entry.
    state: GroupState,
}

/// The accepted entries of one group and the state they produce.
///
/// Every entry held has a valid signature, all its ancestors, and an author who
/// was allowed to make it. A clone is an independent copy that needs no
/// re-checking, for trying a change out.
#[derive(Clone)]
pub struct GroupLog {
    id: GroupId,
    nodes: Vec<Node>,
    index: HashMap<ContentHash, u32>,
    /// Entries without a follower.
    heads: BTreeSet<u32>,
    /// The founder and everyone an accepted entry admits. Anyone else is turned
    /// away without rebuilding the state their entry refers to.
    authors: HashMap<DeviceId, Made>,
    /// States formed by some entries and everything before them, the most
    /// recently used last. Always holds the one formed by the heads.
    remembered: Vec<(Vec<u32>, GroupState)>,
}

impl GroupLog {
    /// Founds a group with this device as its owner.
    pub fn create(identity: &Identity, name: &str, now_unix: i64) -> Result<Self> {
        let entry = Entry {
            group: GroupId::new(),
            parents: Vec::new(),
            author: identity.device_id(),
            at_unix: now_unix,
            action: Action::Genesis { name: name.to_owned() },
        };
        Self::found(Checked::open(Checked::sign(identity, &entry)?)?)
    }

    /// Builds a log from stored entries, or from what a member sent after an
    /// invitation was accepted. `genesis` is the hash of the founding entry, as
    /// stored with the group or named by the invitation
    /// ([`InviteScope::Group`]): without it anyone could pass off a group of
    /// their own under a known identifier.
    ///
    /// Every entry is verified again. The per-author limits do not apply, since
    /// entries once accepted must not be lost.
    pub fn load(mut entries: Vec<SignedBytes>, genesis: ContentHash) -> Result<(Self, InsertReport)> {
        let found = entries.iter().position(|entry| ContentHash::of(&entry.payload) == genesis);
        let founding = found.map(|at| entries.swap_remove(at)).ok_or_else(missing_history)?;
        let mut log = Self::found(Checked::open(founding)?)?;
        let report = log.insert_batch(entries, true);
        Ok((log, report))
    }

    fn found(checked: Checked) -> Result<Self> {
        let Action::Genesis { name } = &checked.entry.action else {
            return Err(Error::malformed("a group must begin with its founding entry"));
        };
        let (id, owner, hash) = (checked.entry.group, checked.entry.author, checked.hash);
        let state = GroupState::new(id, owner, name.clone());
        let node = Node {
            checked,
            parents: Vec::new(),
            ancestors: Bits::default(),
            concurrent: Bits::default(),
            priority: (Role::Owner, 0, Reverse(hash)),
            grant: 0,
            restricts: None,
        };
        Ok(Self {
            id,
            nodes: vec![node],
            index: HashMap::from([(hash, 0)]),
            heads: BTreeSet::from([0]),
            authors: HashMap::from([(owner, Made { entries: 1, forks: 0, last: Some(0) })]),
            remembered: vec![(vec![0], state)],
        })
    }

    pub fn id(&self) -> GroupId {
        self.id
    }

    /// Identifies the group beyond doubt. Store it with the log.
    pub fn genesis_hash(&self) -> ContentHash {
        self.nodes[0].checked.hash
    }

    /// Who belongs, with which role, and what is shared.
    pub fn state(&self) -> &GroupState {
        self.recall(&self.heads).expect("every change to the log ends with refresh")
    }

    /// All entries in the order accepted, ancestors first, beginning with the
    /// founding one. New entries only ever appear at the end, so a store can
    /// append them by position.
    pub fn entries(&self) -> impl ExactSizeIterator<Item = &SignedBytes> {
        self.nodes.iter().map(|node| &node.checked.signed)
    }

    /// Hashes of the entries nothing follows yet, sorted. Two logs with equal
    /// heads hold the same entries.
    pub fn heads(&self) -> Vec<ContentHash> {
        let mut heads: Vec<_> = self.heads.iter().map(|&at| self.nodes[at as usize].checked.hash).collect();
        heads.sort_unstable();
        heads
    }

    pub fn contains(&self, hash: ContentHash) -> bool {
        self.index.contains_key(&hash)
    }

    /// What to send a member to ask for news: the heads, and older entries at
    /// growing distances, so that the other side finds common ground even if it
    /// has never seen these heads.
    pub fn summary(&self) -> Vec<ContentHash> {
        let mut known: BTreeSet<u32> = self.heads.clone();
        known.insert(0);
        let last = self.nodes.len() as u32 - 1;
        known.extend((0..u32::BITS).map_while(|step| last.checked_sub(1 << step)));
        known.into_iter().map(|at| self.nodes[at as usize].checked.hash).collect()
    }

    /// The answer to a [`GroupLog::summary`]: entries that member lacks,
    /// ancestors first. May include a few they have; never leaves one out.
    pub fn missing_for(&self, summary: &[ContentHash]) -> Vec<&SignedBytes> {
        let mut theirs = Bits::default();
        for &at in summary.iter().filter_map(|hash| self.index.get(hash)) {
            if !theirs.contains(at) {
                theirs.union(&self.nodes[at as usize].ancestors);
                theirs.insert(at);
            }
        }
        let missing = Bits::below(self.nodes.len() as u32).without(&theirs);
        missing.iter().map(|at| &self.nodes[at as usize].checked.signed).collect()
    }

    /// Accepts one entry. Fails with `MissingData` when an entry before it is
    /// not here yet, and with `Unauthorized` when its author was not allowed to
    /// make it. A failure changes nothing.
    pub fn insert(&mut self, signed: SignedBytes) -> Result<Inserted> {
        if self.index.contains_key(&ContentHash::of(&signed.payload)) {
            return Ok(Inserted::Known);
        }
        let checked = Checked::open(signed)?;
        let verdict = self.judge(&checked, false);
        let result = verdict.map(|verdict| self.link(checked, verdict));
        self.refresh();
        result.map(|()| Inserted::Added)
    }

    /// Accepts a batch from one source, in any order.
    pub fn insert_all(&mut self, entries: Vec<SignedBytes>) -> InsertReport {
        self.insert_batch(entries, false)
    }

    fn insert_batch(&mut self, entries: Vec<SignedBytes>, unlimited: bool) -> InsertReport {
        let mut report = InsertReport::default();
        let given = entries.len();
        let hashed = entries.into_iter().map(|signed| (ContentHash::of(&signed.payload), signed));
        let mut unknown: Vec<_> = hashed.filter(|(hash, _)| !self.index.contains_key(hash)).collect();
        report.known = given - unknown.len();
        let excess = unknown.split_off(unknown.len().min(MAX_ENTRIES));
        report.rejected.extend(excess.into_iter().map(|(hash, _)| (hash, history_full())));

        // Copies are only told apart after checking: one of them may carry a
        // false signature.
        let mut pending: HashMap<ContentHash, Checked> = HashMap::with_capacity(unknown.len());
        for (hash, result) in Checked::open_all(unknown) {
            match result {
                Ok(checked) => report.known += usize::from(pending.insert(hash, checked).is_some()),
                Err(e) => report.rejected.push((hash, e)),
            }
        }

        let mut impermissible = 0;
        self.place(&mut pending, &mut report, &mut impermissible, |_| unlimited);
        self.refresh();
        if !pending.is_empty() && !unlimited {
            let vouched = self.vouched(&pending);
            if !vouched.is_empty() {
                self.place(&mut pending, &mut report, &mut impermissible, |hash| vouched.contains(hash));
                self.refresh();
            }
        }

        let mut left: Vec<_> = pending.into_iter().collect();
        left.sort_unstable_by_key(|(hash, _)| *hash);
        report.rejected.extend(left.into_iter().map(|(hash, checked)| {
            let complete = checked.entry.parents.iter().all(|parent| self.index.contains_key(parent));
            let reason = match complete {
                false => missing_history(),
                true if impermissible >= MAX_IMPERMISSIBLE => {
                    Error::new(ErrorKind::LimitExceeded, "not looked at after too many impermissible entries")
                }
                true => too_many_changes(),
            };
            (hash, reason)
        }));
        report
    }

    /// Moves entries from `pending` into the log, ancestors first. Leaves those
    /// that lack a parent or exceed a limit.
    fn place(
        &mut self,
        pending: &mut HashMap<ContentHash, Checked>,
        report: &mut InsertReport,
        impermissible: &mut usize,
        exempt: impl Fn(&ContentHash) -> bool,
    ) {
        // Sorted, so that limits are reached at the same entry every time.
        let mut hashes: Vec<ContentHash> = pending.keys().copied().collect();
        hashes.sort_unstable();
        let mut waiting: HashMap<ContentHash, usize> = HashMap::new();
        let mut followers: HashMap<ContentHash, Vec<ContentHash>> = HashMap::new();
        let mut ready = VecDeque::new();
        for hash in hashes {
            let mut missing = 0;
            for parent in pending[&hash].entry.parents.iter().filter(|parent| !self.index.contains_key(parent)) {
                missing += 1;
                followers.entry(*parent).or_default().push(hash);
            }
            if missing == 0 {
                ready.push_back(hash);
            } else {
                waiting.insert(hash, missing);
            }
        }
        while let Some(hash) = ready.pop_front()
            && *impermissible < MAX_IMPERMISSIBLE
        {
            let Some(checked) = pending.remove(&hash) else { continue };
            match self.judge(&checked, exempt(&hash)) {
                Ok(verdict) => self.link(checked, verdict),
                Err(e) if e.kind() == ErrorKind::LimitExceeded => {
                    pending.insert(hash, checked);
                    continue;
                }
                Err(e) => {
                    *impermissible += usize::from(e.kind() != ErrorKind::Conflict);
                    report.rejected.push((hash, e));
                    continue;
                }
            }
            report.added += 1;
            for follower in followers.remove(&hash).unwrap_or_default() {
                if let Some(missing) = waiting.get_mut(&follower) {
                    *missing -= 1;
                    if *missing == 0 {
                        ready.push_back(follower);
                    }
                }
            }
        }
    }

    /// Entries of `pending` that something by an admin or the owner, other than
    /// their own author, builds on. They are needed to understand it, whatever
    /// the limits say: otherwise a member could flood different devices with
    /// different entries, and the removal that answers one flood would never be
    /// accepted by those who saw another.
    fn vouched(&self, pending: &HashMap<ContentHash, Checked>) -> HashSet<ContentHash> {
        let state = self.state();
        let mut by_leader: HashMap<DeviceId, Vec<&Checked>> = HashMap::new();
        for checked in pending.values().filter(|checked| state.role(checked.entry.author) >= Some(Role::Admin)) {
            by_leader.entry(checked.entry.author).or_default().push(checked);
        }
        let mut vouched = HashSet::new();
        for (leader, mut stack) in by_leader {
            let mut seen = HashSet::new();
            while let Some(checked) = stack.pop() {
                for parent in &checked.entry.parents {
                    let Some(before) = pending.get(parent).filter(|_| seen.insert(*parent)) else { continue };
                    if before.entry.author != leader {
                        vouched.insert(*parent);
                    }
                    stack.push(before);
                }
            }
        }
        vouched
    }

    /// Signs a change as this device, following everything known, and adds it.
    /// Store the entry before sending it to anyone.
    pub fn append(&mut self, identity: &Identity, action: Action, now_unix: i64) -> Result<SignedBytes> {
        let author = identity.device_id();
        let mut heads: Vec<u32> = self.heads.iter().copied().collect();
        if heads.len() > MAX_PARENTS {
            // What this device did itself comes first, then what weighs most.
            // The rest is picked up by the next change.
            let own = self.authors.get(&author).and_then(|made| made.last);
            heads.sort_by_cached_key(|&at| {
                let node = &self.nodes[at as usize];
                let after_own = own.is_some_and(|own| own == at || node.ancestors.contains(own));
                Reverse((after_own, node.priority))
            });
            heads.truncate(MAX_PARENTS);
        }
        let mut parents: Vec<_> = heads.into_iter().map(|at| self.nodes[at as usize].checked.hash).collect();
        parents.sort_unstable();
        let entry = Entry { group: self.id, parents, author, at_unix: now_unix, action };
        let signed = Checked::sign(identity, &entry)?;
        self.insert(signed.clone())?;
        Ok(signed)
    }

    /// Records an invitation in the log and returns it for the user to send.
    /// Only the hash of its secret is logged.
    pub fn invite(
        &mut self,
        identity: &Identity,
        role: Role,
        expires_unix: i64,
        hints: Vec<Vec<u8>>,
        now_unix: i64,
    ) -> Result<(Invitation, SignedBytes)> {
        let scope = InviteScope::Group {
            group: self.id,
            genesis: self.genesis_hash(),
            name: self.state().name().to_owned(),
            role,
        };
        let invitation = Invitation::create(identity, scope, expires_unix, hints, now_unix)?;
        let action = Action::CreateInvite { secret: invitation.secret_hash(), role, expires_unix };
        let entry = self.append(identity, action, now_unix)?;
        Ok((invitation, entry))
    }

    /// Adds the device that sent `acceptance`, after checking that it knows the
    /// secret of an open, unexpired invitation. `None` if it already belongs
    /// because of this very invitation, so that a lost reply is harmless.
    ///
    /// A block list is the caller's to check first; the log knows nothing of it.
    pub fn admit(
        &mut self,
        identity: &Identity,
        acceptance: &Acceptance,
        now_unix: i64,
    ) -> Result<Option<SignedBytes>> {
        let refused = |message: &str| Err(Error::new(ErrorKind::Unauthorized, message));
        let proof = acceptance.verify()?;
        if proof.group != Some(self.id) {
            return refused("this invitation is for something else");
        }
        match self.state().invite(proof.invite) {
            Some(InviteStatus::Open { expires_unix, .. }) if now_unix <= expires_unix => {}
            Some(InviteStatus::Open { .. }) => return refused("this invitation has expired"),
            Some(InviteStatus::Used { by }) if by == proof.member && self.state().role(by).is_some() => {
                return Ok(None);
            }
            _ => return refused("this invitation was already used or withdrawn"),
        }
        self.append(identity, Action::Join { proof: acceptance.join.clone() }, now_unix).map(Some)
    }

    /// Checks an entry against the state its ancestors form, changing nothing
    /// but the remembered states. [`GroupLog::link`] or
    /// [`GroupLog::refresh`] must follow.
    fn judge(&mut self, checked: &Checked, exempt: bool) -> Result<Verdict> {
        let entry = &checked.entry;
        let refused = |message: &str| Err(Error::new(ErrorKind::Unauthorized, message));
        if entry.group != self.id {
            return Err(Error::malformed("a group entry belongs to another group"));
        }
        if entry.parents.is_empty() {
            return refused("a group cannot be founded twice");
        }
        let mut parents = Vec::with_capacity(entry.parents.len());
        for parent in &entry.parents {
            parents.push(*self.index.get(parent).ok_or_else(missing_history)?);
        }
        parents.sort_unstable();
        let Some(&made) = self.authors.get(&entry.author) else {
            return refused("only members can change a group");
        };

        let mut ancestors = Bits::default();
        parents.iter().for_each(|&parent| ancestors.union(&self.nodes[parent as usize].ancestors));
        if parents.iter().any(|&parent| ancestors.contains(parent)) {
            return Err(Error::malformed("a group entry names an entry twice as coming before it"));
        }
        parents.iter().for_each(|&parent| ancestors.insert(parent));
        let concurrent = Bits::below(self.nodes.len() as u32).without(&ancestors);

        let handing_on = matches!(entry.action, Action::TransferOwnership { .. });
        let mut is_fork = false;
        for other in concurrent.iter().map(|at| &self.nodes[at as usize].checked.entry) {
            if other.author == entry.author {
                is_fork = true;
                if handing_on && matches!(other.action, Action::TransferOwnership { .. }) {
                    let message = "the previous owner had already handed this group to someone else";
                    return Err(Error::new(ErrorKind::Conflict, message));
                }
            }
        }
        if self.nodes.len() >= MAX_ENTRIES {
            return Err(history_full());
        }
        if is_fork && made.forks >= MAX_FORKS_PER_AUTHOR && !exempt {
            return Err(too_many_changes());
        }

        let mut state = self.take_state(&parents, &ancestors);
        let role = state.role(entry.author);
        let grant = state.grant(entry.author);
        let (weight, restricts) = weigh(&entry.action, |member| state.role(member));
        let role = role.unwrap_or(Role::Member);
        let applied = if exempt || self.has_room(made, role, &entry.action) {
            state.apply(&Step {
                checked,
                ancestors: &ancestors,
                index: self.nodes.len() as u32,
                priority: (role, weight, Reverse(checked.hash)),
                ceiling: Some(Role::Owner),
                accepting: true,
            })
        } else {
            Err(too_many_changes())
        };
        if let Err(e) = applied {
            self.remember(parents, state);
            return Err(e);
        }
        Ok(Verdict { parents, ancestors, concurrent, is_fork, role, grant, weight, restricts, state })
    }

    fn has_room(&self, made: Made, role: Role, action: &Action) -> bool {
        let (total, own) = match role {
            Role::Owner => (MAX_ENTRIES, MAX_ENTRIES_PER_AUTHOR),
            Role::Admin => (MAX_ENTRIES - RESERVED_FOR_OWNER, MAX_ENTRIES_PER_AUTHOR),
            _ => (MAX_ENTRIES - RESERVED_FOR_OWNER, MAX_ENTRIES_PER_PUBLISHER),
        };
        // Leaving is always possible; the limit on forks still bounds it.
        self.nodes.len() < total && (made.entries < own || *action == Action::Leave)
    }

    /// Adds an entry that [`GroupLog::judge`] has just accepted. Callers end
    /// with [`GroupLog::refresh`].
    fn link(&mut self, checked: Checked, verdict: Verdict) {
        let Verdict { parents, ancestors, concurrent, is_fork, role, grant, weight, restricts, state } = verdict;
        let index = self.nodes.len() as u32;
        for parent in &parents {
            self.heads.remove(parent);
        }
        self.heads.insert(index);
        for other in concurrent.iter() {
            self.nodes[other as usize].concurrent.insert(index);
        }
        self.index.insert(checked.hash, index);
        if let Some(join) = &checked.join {
            self.authors.entry(join.member).or_default();
        }
        let made = self.authors.entry(checked.entry.author).or_default();
        made.entries += 1;
        made.forks += usize::from(is_fork);
        made.last = Some(index);
        let priority = (role, weight, Reverse(checked.hash));
        self.nodes.push(Node { checked, parents, ancestors, concurrent, priority, grant, restricts });
        self.remember(vec![index], state);
    }

    fn recall(&self, frontier: &BTreeSet<u32>) -> Option<&GroupState> {
        self.remembered.iter().find(|(of, _)| of.iter().eq(frontier)).map(|(_, state)| state)
    }

    fn remember(&mut self, frontier: Vec<u32>, state: GroupState) {
        self.remembered.retain(|(of, _)| *of != frontier);
        if self.remembered.len() >= REMEMBERED_STATES {
            self.remembered.remove(0);
        }
        self.remembered.push((frontier, state));
    }

    /// The state formed by `parents` and what came before them.
    fn take_state(&mut self, parents: &[u32], ancestors: &Bits) -> GroupState {
        let known = self.remembered.iter().position(|(of, _)| of == parents).map(|at| self.remembered.remove(at).1);
        let state = known.unwrap_or_else(|| self.evaluate(ancestors));
        // Usually the new entry continues from heads, and its own state is the
        // one needed next. Anything else is a place where somebody forked, and
        // others may do the same.
        if !parents.iter().all(|parent| self.heads.contains(parent)) {
            self.remember(parents.to_vec(), state.clone());
        }
        state
    }

    /// Makes sure that the state [`GroupLog::state`] returns is there.
    fn refresh(&mut self) {
        if self.recall(&self.heads).is_none() {
            let state = self.evaluate(&Bits::below(self.nodes.len() as u32));
            self.remember(self.heads.iter().copied().collect(), state);
        }
    }

    /// The state formed by a set of entries that holds all their ancestors,
    /// starting from the largest remembered part that the rest follows.
    fn evaluate(&self, set: &Bits) -> GroupState {
        let parts = self.remembered.iter().filter_map(|(frontier, state)| {
            let mut part = Bits::default();
            for &at in frontier {
                part.union(&self.nodes[at as usize].ancestors);
                part.insert(at);
            }
            let is_followed = |&at: &u32| !self.nodes[at as usize].concurrent.reaches(set, &part);
            let usable = part.is_subset(set) && frontier.iter().all(is_followed);
            usable.then_some((part, state))
        });
        if let Some((part, state)) = parts.max_by_key(|(part, _)| part.len()) {
            return settle(&self.nodes, set, &part, state.clone());
        }
        let founding = &self.nodes[0].checked.entry;
        let Action::Genesis { name } = &founding.action else { unreachable!("a log begins with its founding entry") };
        let state = GroupState::new(self.id, founding.author, name.clone());
        settle(&self.nodes, set, &Bits::below(1), state)
    }
}

impl std::fmt::Debug for GroupLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroupLog").field("id", &self.id).field("entries", &self.nodes.len()).finish_non_exhaustive()
    }
}

fn missing_history() -> Error {
    Error::new(ErrorKind::MissingData, "earlier group history is missing")
}

fn history_full() -> Error {
    Error::new(ErrorKind::LimitExceeded, "this group's history is full")
}

fn too_many_changes() -> Error {
    Error::new(ErrorKind::LimitExceeded, "too many changes were made to this group")
}
