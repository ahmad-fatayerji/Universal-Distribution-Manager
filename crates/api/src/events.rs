use futures::channel::mpsc;

use crate::*;

pub type EventReceiver = mpsc::UnboundedReceiver<Event>;

/// Hints that something changed. Re-read the affected data; events carry only
/// what is needed to decide what to re-read, except for job progress.
#[derive(Debug, Clone)]
pub enum Event {
    LibraryChanged,
    ItemChanged(CollectionId),
    /// At most about ten per second and job while running.
    JobChanged(Box<JobInfo>),
    /// Finished jobs are no longer in the list.
    JobsRemoved(Vec<JobId>),
    SharingChanged,
    /// A followed publisher shared something new.
    VersionOffered {
        collection: CollectionId,
        name: String,
        version: VersionLabel,
        from: String,
    },
    /// Offers made or received, what became of one, or what friends have
    /// installed changed: re-read what is shown of [`Backend::offers`],
    /// [`Backend::incoming_offers`] and [`Backend::friend_versions`]. The
    /// progress of people who are getting a version arrives this way too. At
    /// most twice a second.
    OffersChanged,
    /// Somebody offered a version to this PC that is not installed. Not sent for
    /// every offer of somebody who makes a great many.
    OfferReceived {
        offer: OfferId,
        from: String,
        name: String,
    },
    StorageChanged,
    SettingsChanged,
    AppUpdateChanged,
}

/// Fan-out helper for [`Backend`] implementations.
#[derive(Default)]
pub struct EventHub(std::sync::Mutex<Vec<mpsc::UnboundedSender<Event>>>);

impl EventHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&self) -> EventReceiver {
        let (sender, receiver) = mpsc::unbounded();
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(sender);
        receiver
    }

    pub fn emit(&self, event: Event) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|s| s.unbounded_send(event.clone()).is_ok());
    }
}
