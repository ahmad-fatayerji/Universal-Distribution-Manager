//! Releases that are here before anybody offers their content.
//!
//! Members of a group pass on what its publishers signed, so a release often
//! arrives from somebody who does not have the version, while the publisher is
//! away. Telling the user, or installing it, waits until it can be had. This is
//! remembered in `awaited.dat`, because that can take longer than the app runs.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use udm_core::{BuildId, CollectionId, DeviceId, Result};

use super::book::{Book, Stored};
use super::facts;
use crate::{Inner, update, versions};

/// The oldest are given up first.
const MAX_AWAITED: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Arrival {
    pub collection: CollectionId,
    pub build: BuildId,
    pub publisher: DeviceId,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Awaited(Vec<Arrival>);

impl Stored for Awaited {
    const MAGIC: [u8; 8] = *b"UDMAWAIT";
    const WHAT: &'static str = "the releases that nobody has yet";
    // The versions are still listed, and can be installed by hand.
    const DISPENSABLE: bool = true;
}

impl Awaited {
    /// Once, however often it is described anew until somebody has it.
    fn add(&mut self, arrival: Arrival) {
        if !self.0.contains(&arrival) {
            self.0.push(arrival);
        }
        let excess = self.0.len().saturating_sub(MAX_AWAITED);
        self.0.drain(..excess);
    }

    /// False if somebody else was faster.
    fn take(&mut self, arrival: Arrival) -> bool {
        let count = self.0.len();
        self.0.retain(|awaited| *awaited != arrival);
        self.0.len() < count
    }
}

fn awaited(engine: &Inner) -> &Book<Awaited> {
    engine.sharing.awaited.get_or_init(|| Book::new(engine.config.data_dir.join("awaited.dat")))
}

/// Notes a release that is new. Call [`look_again`] after everything that came
/// with it was stored.
pub(super) fn arrived(engine: &Inner, arrival: Arrival) -> Result<()> {
    if is_followed(engine, arrival)? {
        awaited(engine).change_if_different(|awaited| awaited.add(arrival))?;
    }
    Ok(())
}

/// Tells of those that somebody has by now, or installs them. Call after
/// releases arrived or offers changed.
pub(super) fn look_again(engine: &Arc<Inner>) -> Result<()> {
    for arrival in awaited(engine).read(|awaited| awaited.0.clone())? {
        let is_followed = is_followed(engine, arrival)?;
        let ends = !is_followed || is_offered(engine, arrival)?;
        if ends && awaited(engine).change(|awaited| awaited.take(arrival))? && is_followed {
            go_on(engine, arrival)?;
        }
    }
    Ok(())
}

fn go_on(engine: &Arc<Inner>, arrival: Arrival) -> Result<()> {
    if facts(engine)?.may_publish(arrival.publisher, arrival.collection) {
        update::release_arrived(engine, arrival.collection, arrival.build, arrival.publisher)?;
    }
    Ok(())
}

fn is_followed(engine: &Inner, arrival: Arrival) -> Result<bool> {
    let following = engine.db.collection(arrival.collection)?.and_then(|collection| collection.following);
    Ok(following.is_some_and(|following| following.publisher == arrival.publisher))
}

fn is_offered(engine: &Inner, arrival: Arrival) -> Result<bool> {
    Ok(versions::offers(engine, arrival.collection)?.iter().any(|(build, _)| *build == arrival.build))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_taken_once_and_the_oldest_make_room() {
        let arrival = |number: usize| Arrival {
            collection: CollectionId::new(),
            build: BuildId([number as u8; 32]),
            publisher: DeviceId([1; 32]),
        };
        let mut awaited = Awaited::default();
        let all: Vec<Arrival> = (0..MAX_AWAITED + 2).map(arrival).collect();
        all.iter().for_each(|arrival| awaited.add(*arrival));
        assert_eq!(awaited.0, all[2..]);
        assert!(!awaited.take(all[1]) && awaited.take(all[2]) && !awaited.take(all[2]));
        assert_eq!(awaited.0, all[3..]);
    }
}
