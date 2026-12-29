//! Safety copies of the sample world. It stores nothing: a copy is a task that
//! takes a while, and afterwards the launcher of its folder updates the folder,
//! so that going back can be seen.

use std::collections::{HashMap, HashSet};

use udm_api::{CollectionId, CopyBehind, CopyState, Event, JobKind, JobState};

use super::jobs::Effect;
use super::seed::{self, GB, Item, Trouble};
use super::state::State;

/// Seconds that a copy takes, and after it until the launcher updates the folder.
const COPYING: f32 = 12.0;
const UNTIL_UPDATE: f32 = 25.0;

#[derive(Default)]
pub(super) struct Copies {
    /// Switched on.
    on: HashSet<CollectionId>,
    /// All of the recorded version is stored.
    stored: HashSet<CollectionId>,
    /// Switched off, and still stored until space is freed up.
    left: HashSet<CollectionId>,
    /// What is in the way of those that are not up to date.
    pub(super) why: HashMap<CollectionId, CopyBehind>,
    /// The folder that its launcher updates next, and in how many seconds.
    pub(super) update_in: Option<(CollectionId, f32)>,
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
            let Some(id) = self.items.iter().find(|item| item.info.name.starts_with(name)).map(|item| item.info.id)
            else {
                continue;
            };
            self.copies.on.insert(id);
            self.copies.why.insert(id, why);
        }
    }

    pub(super) fn copy_state(&self, item: &Item) -> CopyState {
        let id = item.info.id;
        if !self.copies.on.contains(&id) {
            return CopyState::Off;
        }
        let complete = item.info.version.clone().filter(|_| self.copies.stored.contains(&id));
        if let Some(job) = self.copy_job(id)
            && let JobState::Running(live) | JobState::Paused(live) = &job.info.state
        {
            let total_bytes = item.info.size;
            let done_bytes = (total_bytes as f64 * f64::from(live.overall.unwrap_or(0.0))) as u64;
            return CopyState::Making { done_bytes, total_bytes, complete };
        }
        let changed = item.trouble == Trouble::Changed;
        let why = self.copies.why.get(&id).copied().or(changed.then_some(CopyBehind::FolderChanged));
        match (why, complete) {
            (Some(why), complete) => CopyState::Behind { complete, why },
            (None, Some(version)) => CopyState::Complete(version),
            (None, None) => CopyState::Behind { complete: None, why: CopyBehind::NotMade },
        }
    }

    fn copy_job(&self, id: CollectionId) -> Option<&super::jobs::Job> {
        self.jobs.iter().find(|job| {
            job.info.kind == JobKind::KeepCopy && job.info.collection == Some(id) && job.info.state.is_active()
        })
    }

    /// How much of the drive the copy of an item takes, finished or not.
    pub(super) fn copy_bytes(&self, item: &Item) -> u64 {
        let id = item.info.id;
        match self.copy_state(item) {
            _ if self.copies.stored.contains(&id) || self.copies.left.contains(&id) => item.info.size,
            CopyState::Making { done_bytes, .. } => done_bytes,
            _ => 0,
        }
    }

    /// Items whose copy was switched off and is still there.
    pub(super) fn left_copies(&self, only: Option<CollectionId>) -> impl Iterator<Item = &Item> {
        self.items
            .iter()
            .filter(move |item| only.is_none_or(|id| id == item.info.id) && self.copies.left.contains(&item.info.id))
    }

    pub(super) fn remove_left_copies(&mut self, only: Option<CollectionId>) {
        self.copies.left.retain(|id| only.is_some_and(|only| only != *id));
    }

    /// What making the copy would add.
    pub(super) fn copy_needs(&self, item: &Item) -> u64 {
        let id = item.info.id;
        let stored = self.copies.stored.contains(&id) || self.copies.left.contains(&id);
        if stored { 0 } else { item.info.size }
    }

    pub(super) fn has_copy(&self, id: CollectionId) -> bool {
        self.copies.stored.contains(&id)
    }

    pub(super) fn keep_copy(&mut self, id: CollectionId, keep: bool, events: &mut Vec<Event>) {
        if keep {
            self.copies.on.insert(id);
            let stored = self.copies.left.remove(&id);
            if stored {
                self.copies.stored.insert(id);
            }
            let Ok(at) = self.index(id) else { return };
            let item = &self.items[at];
            let (name, size, idle) = (item.info.name.clone(), item.info.size, item.trouble == Trouble::None);
            if idle && !self.copies.stored.contains(&id) && self.copy_job(id).is_none() {
                self.start(JobKind::KeepCopy, Some(id), name, COPYING, size, Effect::KeepCopy(id), events);
            }
        } else {
            self.copies.on.remove(&id);
            if self.copies.stored.remove(&id) {
                self.copies.left.insert(id);
            }
            if let Some(job) = self.jobs.iter_mut().find(|job| {
                job.info.kind == JobKind::KeepCopy && job.info.collection == Some(id) && job.info.state.is_active()
            }) {
                job.cancel(events);
            }
        }
    }

    /// The task that makes a copy is done.
    pub(super) fn copied(&mut self, id: CollectionId) {
        if !self.copies.on.contains(&id) {
            return;
        }
        self.copies.stored.insert(id);
        self.copies.why.remove(&id);
        let updated_by_launcher = self
            .index(id)
            .is_ok_and(|at| self.items[at].info.origin.is_some() && self.items[at].trouble == Trouble::None);
        if updated_by_launcher {
            self.copies.update_in = Some((id, UNTIL_UPDATE));
        }
    }

    /// Time passes: the launcher updates a folder whose copy was made.
    pub(super) fn launcher_works(&mut self, seconds: f32, events: &mut Vec<Event>) {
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
            item.trouble = Trouble::Changed;
            events.push(Event::ItemChanged(id));
            events.push(Event::LibraryChanged);
        }
    }
}
