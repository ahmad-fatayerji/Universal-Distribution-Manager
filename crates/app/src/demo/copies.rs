//! Safety copies of the sample world. It stores nothing: a copy is a task that
//! takes a while, and afterwards the launcher of its folder updates the folder,
//! once, so that going back can be seen.

use std::collections::{HashMap, HashSet};

use udm_api::{CollectionId, CopyBehind, CopyState, Event, JobKind, JobState, VersionLabel};

use super::jobs::{Effect, Job};
use super::seed::{self, GB, Item, Trouble};
use super::state::State;

/// Seconds that a copy takes, and after it until the launcher updates the folder.
const COPYING: f32 = 12.0;
const UNTIL_UPDATE: f32 = 25.0;

#[derive(Default)]
pub(super) struct Copies {
    /// Switched on.
    on: HashSet<CollectionId>,
    /// The version that is stored whole. Switched off it stays until space is
    /// freed up.
    stored: HashMap<CollectionId, VersionLabel>,
    /// What is in the way of those that are not up to date.
    pub(super) why: HashMap<CollectionId, CopyBehind>,
    /// The folder that its launcher updates next, and in how many seconds.
    update_in: Option<(CollectionId, f32)>,
    /// The folder of which something was just recorded.
    pub(super) is_due: Option<CollectionId>,
}

impl Copies {
    /// Whether something happens by itself after a while.
    pub(super) fn is_waiting(&self) -> bool {
        self.update_in.is_some() || self.is_due.is_some()
    }
}

impl State {
    /// A few copies that are on and could not be made, each for its own reason.
    pub(super) fn seed_copies_in_the_way(&mut self) {
        let free = seed::DISK_FREE;
        let in_the_way = [
            ("Nebula", CopyBehind::NotEnoughSpace { needed: 1_240 * GB, free }),
            ("studio-reference", CopyBehind::FileInUse),
            ("Final_Final", CopyBehind::NotConnected),
        ];
        for (name, why) in in_the_way {
            if let Some(item) = self.items.iter().find(|item| item.info.name.starts_with(name)) {
                let id = item.info.id;
                self.copies.on.insert(id);
                self.copies.why.insert(id, why);
            }
        }
    }

    pub(super) fn copy_state(&self, item: &Item) -> CopyState {
        let id = item.info.id;
        if !self.keeps_copy(item) {
            return CopyState::Off;
        }
        let complete = self.copies.stored.get(&id).cloned();
        let changed = (item.trouble == Trouble::Changed).then_some(CopyBehind::FolderChanged);
        let why = self.copies.why.get(&id).copied().or(changed);
        if why.is_none() && self.has_copy(item) {
            return complete.map_or(CopyState::Off, CopyState::Complete);
        }
        // The latest comes first.
        let job = self.jobs.iter().find(|job| is_about_copy(job, id));
        let why = why.unwrap_or(match job.map(|job| &job.info.state) {
            Some(JobState::Running(live) | JobState::Paused(live)) => {
                let total_bytes = item.info.size;
                let done_bytes = (total_bytes as f64 * f64::from(live.overall.unwrap_or(0.0))) as u64;
                return CopyState::Making { done_bytes, total_bytes, complete };
            }
            Some(JobState::Failed(_)) => CopyBehind::Failed,
            _ => CopyBehind::NotMade,
        });
        CopyState::Behind { complete, why }
    }

    /// Whether a copy is wanted. The version one leaves is then kept as well.
    pub(super) fn keeps_copy(&self, item: &Item) -> bool {
        self.copies.on.contains(&item.info.id)
    }

    /// How much of the drive the copy of an item takes, finished or not.
    pub(super) fn copy_bytes(&self, item: &Item) -> u64 {
        match self.copy_state(item) {
            _ if self.copies.stored.contains_key(&item.info.id) => item.info.size,
            CopyState::Making { done_bytes, .. } => done_bytes,
            _ => 0,
        }
    }

    /// What is kept of earlier versions, and of the copy once it is finished.
    pub(super) fn history_bytes(&self, item: &Item) -> u64 {
        let copy = if self.copies.stored.contains_key(&item.info.id) { item.info.size } else { 0 };
        item.info.history_bytes.max(copy)
    }

    /// Items whose copy was switched off and is still there.
    pub(super) fn left_copies(&self, only: Option<CollectionId>) -> impl Iterator<Item = &Item> {
        let is_left = |id| self.copies.stored.contains_key(&id) && !self.copies.on.contains(&id);
        self.items.iter().filter(move |item| only.is_none_or(|id| id == item.info.id) && is_left(item.info.id))
    }

    pub(super) fn remove_left_copies(&mut self, only: Option<CollectionId>) {
        let Copies { on, stored, .. } = &mut self.copies;
        stored.retain(|id, _| on.contains(id) || only.is_some_and(|only| only != *id));
    }

    /// What making the copy would add.
    pub(super) fn copy_needs(&self, item: &Item) -> u64 {
        if self.has_copy(item) { 0 } else { item.info.size }
    }

    /// Whether the recorded version is stored whole.
    pub(super) fn has_copy(&self, item: &Item) -> bool {
        let stored = self.copies.stored.get(&item.info.id);
        stored.is_some_and(|stored| item.info.version.as_ref().is_some_and(|version| version.build == stored.build))
    }

    pub(super) fn keep_copy(&mut self, id: CollectionId, keep: bool, events: &mut Vec<Event>) {
        if keep {
            self.copies.on.insert(id);
            return self.go_on_copying(id, events);
        }
        self.copies.on.remove(&id);
        self.copies.why.remove(&id);
        if let Some(job) = self.jobs.iter_mut().find(|job| is_about_copy(job, id) && job.info.state.is_active()) {
            job.cancel(events);
        }
    }

    /// Copies the recorded version, if that is wanted and nothing is in the way.
    fn go_on_copying(&mut self, id: CollectionId, events: &mut Vec<Event>) {
        let Ok(at) = self.index(id) else { return };
        let item = &self.items[at];
        let wanted = self.keeps_copy(item) && !self.has_copy(item);
        let begun = self.jobs.iter().any(|job| is_about_copy(job, id) && job.info.state.is_active());
        if !wanted || begun || item.trouble != Trouble::None {
            return;
        }
        let (name, size) = (item.info.name.clone(), item.info.size);
        self.copies.why.remove(&id);
        self.start(JobKind::KeepCopy, Some(id), name, COPYING, size, Effect::KeepCopy(id), events);
    }

    /// The task that makes a copy is done.
    pub(super) fn copied(&mut self, id: CollectionId) {
        let Ok(at) = self.index(id) else { return };
        let item = &self.items[at].info;
        let (version, has_launcher) = (item.version.clone(), item.origin.is_some());
        let Some(version) = version.filter(|_| self.copies.on.contains(&id)) else { return };
        let first = self.copies.stored.insert(id, version).is_none();
        if first && has_launcher {
            self.copies.update_in = Some((id, UNTIL_UPDATE));
        }
    }

    /// Time passes: what was recorded is copied, and the launcher updates a folder
    /// whose copy was made.
    pub(super) fn go_on_with_copies(&mut self, seconds: f32, events: &mut Vec<Event>) {
        if let Some(id) = self.copies.is_due.take() {
            self.go_on_copying(id, events);
        }
        let Some((id, left)) = &mut self.copies.update_in else { return };
        *left -= seconds;
        if *left > 0.0 {
            return;
        }
        let id = *id;
        self.copies.update_in = None;
        if let Ok(item) = self.item_mut(id)
            && item.trouble == Trouble::None
        {
            (item.trouble, item.wrote) = (Trouble::Changed, None);
            events.push(Event::ItemChanged(id));
            events.push(Event::LibraryChanged);
        }
    }
}

fn is_about_copy(job: &Job, id: CollectionId) -> bool {
    job.info.kind == JobKind::KeepCopy && job.info.collection == Some(id)
}
