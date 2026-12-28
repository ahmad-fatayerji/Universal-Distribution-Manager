//! Authenticated peer connections and multi-source transfers.
//!
//! A [`Node`] owns an iroh (QUIC) endpoint and its own tokio runtime. Its
//! methods block and may be called from any thread, but not from inside an
//! asynchronous task. Every decision and every byte served comes from the
//! engine's [`Host`]; without one that says yes, a peer gets nothing.
//!
//! Guarantees:
//! - peers are authenticated by their device key, and each request is
//!   authorised when it is served;
//! - a hash is never a permission: content is served only for a collection the
//!   asker may download, from that collection's own source;
//! - every message has a size limit that is checked before memory is allocated,
//!   and every received blob and manifest is verified before it is used.
//!
//! Local network discovery is not offered: iroh 1.x keeps it in a separate
//! crate. Peers are found through stored address hints ([`Node::add_address`]),
//! and through relays and public lookup when [`Settings`] enables them.

mod address;
mod client;
mod download;
mod drive;
mod host;
mod node;
mod peers;
mod rate;
mod receive;
mod schedule;
mod server;
mod settings;
#[cfg(test)]
mod tests;
mod wire;

pub use download::{DownloadStatus, LandingStore, PauseToken, RemoteBlobs};
pub use host::{BuildOffer, CollectionOffer, Event, Host};
pub use node::{ConnectionState, Node, Traffic};
pub use settings::{Relays, Settings, is_relay_address};
pub use wire::MAX_SYNC_BYTES;
