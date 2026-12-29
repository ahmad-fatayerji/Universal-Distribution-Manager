//! Which blob is asked of which peer. Pure bookkeeping: no I/O and no clock of
//! its own.
//!
//! Blobs become available for fetching in stretches of the order in which they
//! are needed. A stretch opens once the peers have said what they have of it,
//! and is then handed out rarest first. A download of millions of blobs
//! therefore starts after the first few answers, and what is fetched together
//! is also close together on the holder's disk.
//!
//! Devices that download the same version at the same time share the work
//! without talking about it: from the device ids, each works out the same turns
//! for every group of blobs and begins with the groups where it comes first. It
//! then passes them on to the others. A peer is asked for what nobody else has
//! before anything else, so that whoever has everything, often on a slow line,
//! sends most of it only once.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::time::Duration;

use tokio::time::Instant;
use udm_core::{BlobRef, DeviceId, Hasher};

/// Peers of one download, limited by the width of the holder set.
pub(crate) const MAX_PEERS: usize = 64;
/// Blobs per stretch: about 2 GiB of content at the default chunk size.
const STRETCH: usize = 32 * 1024;
/// Blobs that stay together when ties are broken: a few MiB, so that a hard
/// disk still reads far more than it seeks.
const GROUP: usize = 64;
/// A small download has smaller groups, but this many, or devices would too
/// often begin with the same one.
const GROUPS: usize = 64;
const MIN_GROUP: usize = 8;
/// A batch is late when it runs this long; others may then fetch it as well.
/// Batches are sized to take half a second.
const LATE: Duration = Duration::from_secs(2);

/// Number of batches a blob is part of, or `STORED`.
type State = u8;
const PENDING: State = 0;
const STORED: State = u8::MAX;

/// How much is known about who holds the next stretch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Survey {
    /// Everything is open already, or enough is for now.
    Idle,
    /// No peer has answered yet.
    Unknown,
    /// Some reachable peers have not answered yet.
    Partial,
    Complete,
}

/// A batch handed to a peer. It must be given back with [`Schedule::end`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Taken {
    pub(crate) id: u64,
    pub(crate) blobs: Vec<u32>,
}

struct Batch {
    id: u64,
    peer: usize,
    started: Instant,
    blobs: Vec<u32>,
}

#[derive(Default, Clone)]
struct PeerState {
    /// Position in `order` before which there is nothing left for the peer.
    cursor: usize,
    /// The same for blobs that only this peer has. Those that become so after
    /// it has passed them are found with `cursor`.
    sole_cursor: usize,
    /// Blobs before this index have been asked about in the current round.
    asked: usize,
    /// Blobs covered by answers of the first round.
    answered: usize,
    /// Not reachable at the moment, or not used any more.
    away: bool,
    /// It said that it has something that was still needed.
    useful: bool,
}

pub(crate) struct Schedule {
    blobs: Vec<BlobRef>,
    /// Bit `p`: peer `p` said it has the blob.
    holders: Vec<u64>,
    state: Vec<State>,
    /// Blob indices, rarest first within each open stretch.
    order: Vec<u32>,
    position: Vec<u32>,
    /// Length of the open part of `order`.
    open: usize,
    /// Open blobs that are part of a batch or stored.
    begun: usize,
    /// A peer found nothing to do in the open part.
    hungry: bool,
    me: DeviceId,
    devices: Vec<DeviceId>,
    peers: Vec<PeerState>,
    batches: Vec<Batch>,
    next_id: u64,
    stored: usize,
    stored_bytes: u64,
    stretch: usize,
    group: usize,
    /// Breaks ties.
    random: RandomState,
}

impl Schedule {
    /// `blobs` must be distinct and fewer than `u32::MAX`.
    pub(crate) fn new(blobs: Vec<BlobRef>, me: DeviceId, devices: Vec<DeviceId>) -> Self {
        assert!(devices.len() <= MAX_PEERS, "peers are limited when a download is created");
        let count = blobs.len();
        Self {
            blobs,
            holders: vec![0; count],
            state: vec![PENDING; count],
            order: (0..count as u32).collect(),
            position: (0..count as u32).collect(),
            open: 0,
            begun: 0,
            hungry: false,
            peers: vec![PeerState::default(); devices.len()],
            me,
            devices,
            batches: Vec::new(),
            next_id: 0,
            stored: 0,
            stored_bytes: 0,
            stretch: STRETCH,
            group: (count / GROUPS).clamp(MIN_GROUP, GROUP),
            random: RandomState::new(),
        }
    }

    pub(crate) fn blob(&self, index: u32) -> BlobRef {
        self.blobs[index as usize]
    }

    pub(crate) fn stored_bytes(&self) -> u64 {
        self.stored_bytes
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.stored == self.blobs.len()
    }

    /// The next blobs to ask a peer about: those still needed that it has not
    /// said it has, up to one stretch beyond the open part. The second value is
    /// for [`Schedule::offer`]. Empty when there is nothing to ask for now.
    pub(crate) fn ask(&mut self, peer: usize, count: usize) -> (Vec<u32>, usize) {
        let limit = (self.open + 2 * self.stretch).min(self.blobs.len());
        let from = self.peers[peer].asked.min(limit);
        let mut asked = Vec::new();
        let mut at = from;
        while at < limit && asked.len() < count {
            if self.state[at] != STORED && self.holders[at] & (1 << peer) == 0 {
                asked.push(at as u32);
            }
            at += 1;
        }
        let state = &mut self.peers[peer];
        state.asked = state.asked.max(at);
        if asked.is_empty() {
            state.answered += at - from;
        }
        (asked, at - from)
    }

    /// Starts another round of questions, for a peer that may have gained blobs.
    pub(crate) fn ask_again(&mut self, peer: usize) {
        self.peers[peer].asked = 0;
    }

    /// Records an answer that covers `covered` blobs, those in `asked` with one
    /// bit each. Returns whether the peer has something, if that is news.
    pub(crate) fn offer(&mut self, peer: usize, asked: &[u32], covered: usize, bitmap: &[u8]) -> bool {
        let bit = 1u64 << peer;
        let mut first = usize::MAX;
        for (i, &index) in asked.iter().enumerate() {
            let has = bitmap.get(i / 8).is_some_and(|byte| byte & (1 << (i % 8)) != 0);
            let index = index as usize;
            if has {
                self.holders[index] |= bit;
                first = first.min(self.position[index] as usize);
            } else {
                self.holders[index] &= !bit;
            }
        }
        let state = &mut self.peers[peer];
        state.cursor = state.cursor.min(first);
        state.sole_cursor = state.sole_cursor.min(first);
        state.answered += covered;
        state.away = false;
        first != usize::MAX && !std::mem::replace(&mut state.useful, true)
    }

    /// Nobody waits for the answers of a peer that is away. When it is back it
    /// has to be asked again, since answers may have been lost.
    pub(crate) fn away(&mut self, peer: usize) {
        self.peers[peer].away = true;
        self.ask_again(peer);
    }

    /// Whether another stretch is wanted, and how well its order would be known.
    pub(crate) fn survey(&self) -> Survey {
        let left = self.open - self.begun;
        if self.open == self.blobs.len() || (left > self.stretch / 2 && !self.hungry) {
            return Survey::Idle;
        }
        let end = self.next_open();
        let answered = |p: &PeerState| p.answered >= end;
        if !self.peers.iter().any(answered) {
            Survey::Unknown
        } else if self.peers.iter().all(|p| p.away || answered(p)) {
            Survey::Complete
        } else {
            Survey::Partial
        }
    }

    fn next_open(&self) -> usize {
        (self.open + self.stretch).min(self.blobs.len())
    }

    /// How many of the others that also lack a group come before this device in
    /// fetching it. Everybody who needs the same blobs gets the same turns.
    fn turn(&self, group: usize) -> usize {
        let draw = |device: &DeviceId| {
            let mut hasher = Hasher::with_domain("udm 2026-12 download turns v1");
            hasher.update(self.blobs[group].hash.as_bytes()).update(&device.0).finish()
        };
        let mine = draw(&self.me);
        let lacks = |peer: usize| !self.peers[peer].away && self.holders[group] & (1 << peer) == 0;
        self.devices.iter().enumerate().filter(|(peer, device)| lacks(*peer) && draw(device) < mine).count()
    }

    /// Opens the next stretch, ordered by rarity (a counting sort) and within
    /// that by turn. Blobs that nobody has come last.
    pub(crate) fn open_next(&mut self) {
        let range = self.open..self.next_open();
        let rank = |holders: u64| match holders.count_ones() as usize {
            0 => MAX_PEERS,
            n => n - 1,
        };
        let mut next = [0usize; MAX_PEERS + 2];
        for &holders in &self.holders[range.clone()] {
            next[rank(holders) + 1] += 1;
        }
        next[0] = range.start;
        for i in 1..next.len() {
            next[i] += next[i - 1];
        }
        let mut groups: Vec<usize> = range.clone().step_by(self.group).collect();
        if self.peers.len() > 1 {
            groups.sort_by_cached_key(|&group| (self.turn(group), self.random.hash_one(group)));
        }
        for index in groups.into_iter().flat_map(|group| group..(group + self.group).min(range.end)) {
            let at = &mut next[rank(self.holders[index])];
            self.order[*at] = index as u32;
            self.position[index] = *at as u32;
            // Late data of an earlier attempt may already be here.
            self.begun += usize::from(self.state[index] != PENDING);
            *at += 1;
        }
        self.open = range.end;
        self.hungry = false;
    }

    /// Takes the next batch for a peer: at least one blob if there is any for
    /// it, otherwise at most `count` blobs of `bytes` in total. Blobs that nobody
    /// else has come first. When nothing is left, helps out with batches that
    /// are late.
    pub(crate) fn take(&mut self, peer: usize, count: usize, bytes: u64, now: Instant) -> Option<Taken> {
        let bit = 1u64 << peer;
        let from = self.peers[peer].sole_cursor;
        let (mut blobs, cursor) = self.collect(from, count, bytes, |holders| holders == bit);
        self.peers[peer].sole_cursor = cursor;
        if blobs.is_empty() {
            let from = self.peers[peer].cursor;
            let (shared, cursor) = self.collect(from, count, bytes, |holders| holders & bit != 0);
            self.peers[peer].cursor = cursor;
            blobs = shared;
        }
        if blobs.is_empty() {
            self.hungry = true;
            blobs = self.late(peer, count, bytes, now);
        }
        if blobs.is_empty() {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.batches.push(Batch { id, peer, started: now, blobs: blobs.clone() });
        Some(Taken { id, blobs })
    }

    /// Begins pending blobs with suitable holders, in order from `cursor` on.
    /// Also returns where to go on.
    fn collect(
        &mut self,
        mut cursor: usize,
        count: usize,
        bytes: u64,
        suits: impl Fn(u64) -> bool,
    ) -> (Vec<u32>, usize) {
        let mut blobs = Vec::new();
        let mut room = bytes;
        while blobs.len() < count && cursor < self.open {
            let index = self.order[cursor];
            let i = index as usize;
            if self.state[i] == PENDING && suits(self.holders[i]) {
                let size = u64::from(self.blobs[i].len);
                if size > room && !blobs.is_empty() {
                    break;
                }
                room = room.saturating_sub(size);
                self.state[i] = 1;
                self.begun += 1;
                blobs.push(index);
            }
            cursor += 1;
        }
        (blobs, cursor)
    }

    /// Blobs that another peer is taking too long to deliver and that nobody is
    /// helping with yet.
    fn late(&mut self, peer: usize, count: usize, bytes: u64, now: Instant) -> Vec<u32> {
        let mut blobs = Vec::new();
        let mut room = bytes;
        for batch in &self.batches {
            if batch.peer == peer || now.duration_since(batch.started) < LATE {
                continue;
            }
            for &index in &batch.blobs {
                let i = index as usize;
                let size = u64::from(self.blobs[i].len);
                if self.state[i] != 1 || self.holders[i] & (1 << peer) == 0 {
                    continue;
                }
                if blobs.len() == count || (size > room && !blobs.is_empty()) {
                    return blobs;
                }
                room = room.saturating_sub(size);
                self.state[i] = 2;
                blobs.push(index);
            }
        }
        blobs
    }

    /// Records blobs as stored. Returns true when that completes the download.
    pub(crate) fn complete(&mut self, indices: &[u32]) -> bool {
        for &index in indices {
            let i = index as usize;
            if self.state[i] == STORED {
                continue;
            }
            // Can arrive after its batch was given up.
            self.begun += usize::from(self.state[i] == PENDING && (self.position[i] as usize) < self.open);
            self.state[i] = STORED;
            self.stored += 1;
            self.stored_bytes += u64::from(self.blobs[i].len);
        }
        self.is_complete()
    }

    /// Whether everything in `indices` has arrived, from whomever.
    pub(crate) fn has_all(&self, indices: &[u32]) -> bool {
        indices.iter().all(|&i| self.state[i as usize] == STORED)
    }

    /// Ends a batch, making whatever is not stored available again. Returns
    /// whether that was anything.
    pub(crate) fn end(&mut self, id: u64) -> bool {
        let Some(at) = self.batches.iter().position(|b| b.id == id) else { return false };
        let batch = self.batches.swap_remove(at);
        batch.blobs.iter().fold(false, |any, &index| self.release(index) | any)
    }

    /// The peer turned out not to have some blobs of a batch after all.
    /// `missing` must be in the order of the batch.
    pub(crate) fn lacks(&mut self, id: u64, missing: &[u32]) {
        let Some(batch) = self.batches.iter_mut().find(|b| b.id == id) else { return };
        let peer = batch.peer;
        let mut gone = missing.iter().peekable();
        batch.blobs.retain(|index| gone.next_if_eq(&index).is_none());
        for &index in missing {
            self.holders[index as usize] &= !(1 << peer);
            self.release(index);
        }
    }

    fn release(&mut self, index: u32) -> bool {
        let i = index as usize;
        if self.state[i] == STORED || self.state[i] == PENDING {
            return false;
        }
        self.state[i] -= 1;
        if self.state[i] != PENDING {
            return false;
        }
        self.begun -= 1;
        let at = self.position[i] as usize;
        for peer in &mut self.peers {
            peer.cursor = peer.cursor.min(at);
            peer.sole_cursor = peer.sole_cursor.min(at);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use proptest::prelude::*;
    use udm_core::ContentHash;

    use super::*;

    fn blobs(n: usize) -> Vec<BlobRef> {
        (0..n).map(|i| BlobRef { hash: ContentHash::of(&i.to_le_bytes()), len: 10 }).collect()
    }

    fn schedule(count: usize, peers: usize) -> Schedule {
        Schedule::new(blobs(count), DeviceId([99; 32]), (0..peers as u8).map(|i| DeviceId([i; 32])).collect())
    }

    /// Lets a peer answer all questions; `has` tells what it holds.
    fn answer(schedule: &mut Schedule, peer: usize, has: impl Fn(u32) -> bool) {
        loop {
            let (asked, covered) = schedule.ask(peer, 7);
            if asked.is_empty() {
                break;
            }
            let mut bitmap = vec![0u8; asked.len().div_ceil(8)];
            for (i, _) in asked.iter().enumerate().filter(|(_, index)| has(**index)) {
                bitmap[i / 8] |= 1 << (i % 8);
            }
            schedule.offer(peer, &asked, covered, &bitmap);
        }
    }

    fn take(schedule: &mut Schedule, peer: usize, bytes: u64) -> Vec<u32> {
        schedule.take(peer, 10, bytes, Instant::now()).map_or(Vec::new(), |taken| taken.blobs)
    }

    #[test]
    fn rarest_first_and_in_need_order() {
        let mut schedule = schedule(4, 2);
        assert_eq!(schedule.survey(), Survey::Unknown);
        assert!(take(&mut schedule, 0, 100).is_empty(), "nothing is open yet");
        answer(&mut schedule, 0, |_| true);
        assert_eq!(schedule.survey(), Survey::Partial);
        answer(&mut schedule, 1, |i| i % 2 == 0);
        assert_eq!(schedule.survey(), Survey::Complete);
        schedule.open_next();
        assert_eq!(schedule.survey(), Survey::Idle);
        let rare = schedule.take(0, 10, 25, Instant::now()).unwrap();
        assert_eq!(rare.blobs, [1, 3]);
        assert_eq!(take(&mut schedule, 1, 1), [0]);
        assert_eq!(take(&mut schedule, 0, 100), [2]);
        schedule.lacks(rare.id, &[3]);
        assert!(take(&mut schedule, 0, 100).is_empty());
        schedule.ask_again(0);
        answer(&mut schedule, 0, |_| true);
        assert_eq!(take(&mut schedule, 0, 100), [3]);
    }

    #[test]
    fn a_peer_is_welcomed_once() {
        let mut schedule = schedule(16, 2);
        let mut offer = |peer, bits: u8| {
            let (asked, covered) = schedule.ask(peer, 4);
            schedule.offer(peer, &asked, covered, &[bits])
        };
        assert!(!offer(0, 0), "it has nothing");
        assert!(offer(0, 0b10));
        assert!(!offer(0, 0b1111), "claiming more and more is no news");
        assert!(offer(1, 1), "another one is");
        schedule.away(0);
        let (asked, covered) = schedule.ask(0, 4);
        assert!(!schedule.offer(0, &asked, covered, &[1]), "nor is coming back");
    }

    #[test]
    fn a_peer_that_is_away_is_not_waited_for() {
        let mut schedule = schedule(4, 3);
        answer(&mut schedule, 0, |_| true);
        schedule.away(1);
        assert_eq!(schedule.survey(), Survey::Partial);
        answer(&mut schedule, 2, |_| false);
        assert_eq!(schedule.survey(), Survey::Complete);
    }

    #[test]
    fn a_long_download_opens_in_stretches() {
        let mut schedule = schedule(1000, 2);
        (schedule.stretch, schedule.group) = (GROUP, GROUP);
        answer(&mut schedule, 0, |_| true);
        assert_eq!(schedule.peers[0].asked, 2 * GROUP, "asks one stretch ahead");
        answer(&mut schedule, 1, |i| i == 100 || i == 50);
        schedule.open_next();
        assert_eq!(schedule.survey(), Survey::Idle, "enough is open");
        let first = take(&mut schedule, 0, 10_000);
        assert_eq!(first, (0..10).collect::<Vec<_>>());
        // Peer 1 has nothing else in this stretch: do not let it wait.
        assert_eq!(take(&mut schedule, 1, 10_000), [50]);
        assert!(take(&mut schedule, 1, 10_000).is_empty());
        assert_eq!(schedule.survey(), Survey::Complete);
        schedule.open_next();
        assert_eq!(take(&mut schedule, 1, 10_000), [100]);
    }

    #[test]
    fn devices_start_with_different_parts_but_read_sequentially() {
        let order = |peers| {
            let mut schedule = schedule(100 * GROUP, peers);
            (0..peers).for_each(|peer| answer(&mut schedule, peer, |_| true));
            schedule.open_next();
            schedule.order
        };
        let (one, other) = (order(2), order(2));
        assert_ne!(one, other);
        assert!(one.chunks(GROUP).all(|group| group.is_sorted_by(|a, b| a + 1 == *b)));
        assert!(order(1).is_sorted(), "with a single source there is nobody to help");
    }

    #[test]
    fn what_others_have_gained_meanwhile_is_left_to_them() {
        let mut schedule = schedule(6, 2);
        answer(&mut schedule, 0, |_| true);
        answer(&mut schedule, 1, |_| false);
        schedule.open_next();
        let first = take(&mut schedule, 0, 20);
        // Another receiver now has two of the four that are left.
        let gained: Vec<u32> = (0..6).filter(|i| !first.contains(i)).take(2).collect();
        schedule.ask_again(1);
        answer(&mut schedule, 1, |i| gained.contains(&i));
        let next = take(&mut schedule, 0, 1000);
        assert_eq!(next.len(), 2);
        assert!(next.iter().all(|index| !gained.contains(index)), "only what nobody else has");
        // With nothing else to do it does not stand still.
        assert_eq!(take(&mut schedule, 0, 10), gained[..1]);
        assert_eq!(take(&mut schedule, 1, 1000), gained[1..]);
    }

    /// Three devices fetch the same from a publisher with a slow line. Between
    /// them everything is fast, but they learn late what the others have.
    #[test]
    fn devices_that_need_the_same_share_the_work() {
        const BLOBS: usize = 1200;
        let ids: Vec<_> = (0..4).map(|i| DeviceId([i; 32])).collect(); // the last one publishes
        let others = |me: usize| (0..4).filter(move |&i| i != me);
        let mut all: Vec<_> =
            (0..3).map(|me| Schedule::new(blobs(BLOBS), ids[me], others(me).map(|i| ids[i]).collect())).collect();
        for schedule in &mut all {
            (0..3).for_each(|peer| answer(schedule, peer, |_| peer == 2));
            schedule.open_next();
        }
        let mut sent = 0;
        for round in 1.. {
            for schedule in all.iter_mut().filter(|s| !s.is_complete()) {
                let blobs = take(schedule, 2, 100);
                sent += blobs.len();
                schedule.complete(&blobs);
            }
            if round % 10 == 0 {
                let held: Vec<Vec<bool>> =
                    all.iter().map(|s| (0..BLOBS as u32).map(|i| s.has_all(&[i])).collect()).collect();
                for (me, schedule) in all.iter_mut().enumerate() {
                    for (peer, other) in others(me).take(2).enumerate() {
                        schedule.ask_again(peer);
                        answer(schedule, peer, |i| held[other][i as usize]);
                        while let blobs @ [_, ..] = &take(schedule, peer, 100)[..] {
                            schedule.complete(blobs);
                        }
                    }
                }
            }
            if all.iter().all(Schedule::is_complete) {
                break;
            }
        }
        let copies = sent as f64 / BLOBS as f64;
        assert!(copies < 1.3, "{copies}");
    }

    #[test]
    fn small_downloads_are_mixed_in_small_groups() {
        let mut schedule = schedule(640, 2);
        (0..2).for_each(|peer| answer(&mut schedule, peer, |_| true));
        schedule.open_next();
        let breaks = schedule.order.windows(2).filter(|pair| pair[0] + 1 != pair[1]).count();
        assert!(breaks > 40, "{breaks}");
    }

    #[test]
    fn others_help_with_a_late_batch_once() {
        let mut schedule = schedule(3, 3);
        for peer in 0..3 {
            answer(&mut schedule, peer, |i| peer != 2 || i == 0);
        }
        schedule.open_next();
        let start = Instant::now();
        let slow = schedule.take(0, 10, 1000, start).unwrap();
        assert_eq!(schedule.take(1, 10, 1000, start + LATE / 2), None);
        assert_eq!(schedule.take(0, 10, 1000, start + LATE), None, "not with its own");
        assert!(!schedule.complete(&[1]));
        let help = schedule.take(1, 10, 1000, start + LATE).unwrap();
        assert_eq!(help.blobs, [2, 0], "blob 0 is held by all, 2 by fewer");
        assert_eq!(schedule.take(2, 10, 1000, start + 3 * LATE), None, "two are enough");
        // The helper fails: the blobs are still with the slow peer.
        assert!(!schedule.end(help.id));
        let help = schedule.take(2, 10, 1000, start + 3 * LATE).unwrap();
        assert_eq!(help.blobs, [0]);
        assert!(!schedule.complete(&[0]));
        assert!(schedule.has_all(&[0, 1]));
        assert!(schedule.end(slow.id), "blob 2 is available again");
        assert_eq!(take(&mut schedule, 1, 1000), [2]);
        assert!(schedule.complete(&[2]));
        assert_eq!(schedule.stored_bytes(), 30);
    }

    proptest! {
        /// Whatever goes wrong on the way, every blob that somebody holds
        /// arrives, only holders are asked, and the books balance.
        #[test]
        fn everything_held_arrives(
            holders in prop::collection::vec(0u8..8, 1..80),
            stretch in 1usize..100,
            steps in prop::collection::vec((0usize..3, 0u8..6, 1usize..6), 0..300),
        ) {
            let n = holders.len();
            let mut has = holders.clone();
            let mut schedule = schedule(n, 3);
            schedule.stretch = stretch;
            let mut now = Instant::now();
            let mut stored: HashSet<u32> = HashSet::new();
            let mut running: Vec<(usize, Taken)> = Vec::new();
            let finish = (0..n * 12).map(|i| (i % 3, 0, 5));
            for (peer, what, count) in steps.into_iter().chain(finish) {
                for peer in 0..3 {
                    answer(&mut schedule, peer, |i| has[i as usize] & (1 << peer) != 0);
                }
                while !matches!(schedule.survey(), Survey::Idle | Survey::Unknown) {
                    schedule.open_next();
                }
                now += Duration::from_millis(700);
                if let Some(taken) = schedule.take(peer, count, 1000, now) {
                    for &index in &taken.blobs {
                        prop_assert!(has[index as usize] & (1 << peer) != 0, "asked a peer that lacks it");
                        prop_assert!(!stored.contains(&index), "already stored");
                    }
                    running.push((peer, taken));
                }
                if running.is_empty() || what == 5 {
                    continue;
                }
                let (peer, taken) = running.remove(count % running.len());
                match what {
                    0 | 1 => {
                        schedule.complete(&taken.blobs);
                        stored.extend(&taken.blobs);
                    }
                    2 => {
                        let missing: Vec<u32> = taken.blobs.iter().copied().step_by(2).collect();
                        for &index in &missing {
                            has[index as usize] &= !(1 << peer);
                        }
                        schedule.lacks(taken.id, &missing);
                    }
                    _ => {}
                }
                schedule.end(taken.id);
            }
            for (_, taken) in running {
                schedule.end(taken.id);
            }
            for i in 0..n as u32 {
                prop_assert_eq!(stored.contains(&i), schedule.has_all(&[i]));
                prop_assert!(stored.contains(&i) || has[i as usize] == 0, "{} is held but did not arrive", i);
            }
            prop_assert!(schedule.batches.is_empty());
            prop_assert_eq!(schedule.stored_bytes(), stored.len() as u64 * 10);
            let begun = (0..schedule.open).filter(|&at| schedule.state[schedule.order[at] as usize] != PENDING);
            prop_assert_eq!(begun.count(), schedule.begun);
        }
    }
}
