//! How a node connects and how much it may use.

use std::net::SocketAddr;
use std::time::Duration;

use iroh::RelayUrl;

/// Which relay servers help when two devices cannot reach each other directly.
/// Relays only ever see encrypted traffic.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Relays {
    /// Direct connections only.
    Disabled,
    /// The public relays that iroh ships with.
    #[default]
    Default,
    /// A self-hosted relay, as a URL.
    Custom(String),
}

/// Settings of a [`crate::Node`]. [`Settings::default`] suits a desktop
/// computer on a home network.
#[derive(Debug, Clone)]
pub struct Settings {
    pub relays: Relays,
    /// Publish which relay this device uses to iroh's public lookup service and
    /// find others there, so that a device id alone is enough to connect. IP
    /// addresses are not published, so this is of no use without relays. Off,
    /// only stored address hints are used and nothing is published.
    pub public_discovery: bool,
    /// Announce this device on the local network (mDNS) and find others there,
    /// so that a device id alone is enough to connect to one nearby. Nothing of
    /// it leaves the network.
    pub local_discovery: bool,
    /// Local address to listen on. `None`: all interfaces, any port.
    pub bind: Option<SocketAddr>,
    /// Port to listen on if it is free and `bind` names none; 0 for any. With
    /// the one a device had before ([`crate::Node::port`]), the addresses others
    /// remember of it are still good after a restart. Without public discovery
    /// that is all they have to go by.
    pub port: u16,
    /// Bytes per second of content sent, across all peers.
    pub upload_limit: Option<u64>,
    /// Bytes per second of content received, across all peers.
    pub download_limit: Option<u64>,
    pub connect_timeout: Duration,
    /// A request that makes no progress for this long is abandoned.
    pub request_timeout: Duration,
    /// A download that receives nothing for this long fails with
    /// `MissingData`. Time spent paused, storing what arrived or asleep does not
    /// count, and it begins anew when a peer turns up that has something.
    pub stall_timeout: Duration,
    /// Downloaded but not yet stored content, across the peers of one download.
    pub max_in_flight_bytes: u64,
    /// Most parallel batch requests to one directly connected peer.
    pub streams_per_peer: usize,
    /// Connections a download may spread over, divided among its peers with at
    /// least one each. A connection is encrypted and sent by a single task, so
    /// links faster than a gigabit need more than one. The additional ones are
    /// opened only for peers that turn out to be fast, and closed afterwards.
    pub download_connections: usize,
    /// Parallel file reads while serving others. Use 1 when the content is on a
    /// hard disk: reads then stay sequential over several MiB at a time. Solid
    /// state drives benefit from more.
    pub upload_readers: usize,
    /// Invalid messages or data from a device before it is refused for a while.
    pub ban_after: u32,
    pub ban_duration: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            relays: Relays::Default,
            public_discovery: true,
            local_discovery: false,
            bind: None,
            port: 0,
            upload_limit: None,
            download_limit: None,
            connect_timeout: Duration::from_secs(15),
            request_timeout: Duration::from_secs(30),
            stall_timeout: Duration::from_secs(120),
            max_in_flight_bytes: 128 * 1024 * 1024,
            streams_per_peer: 8,
            download_connections: 4,
            upload_readers: 4,
            ban_after: 3,
            ban_duration: Duration::from_secs(10 * 60),
        }
    }
}

/// Whether a relay typed by the user can be used as [`Relays::Custom`].
pub fn is_relay_address(text: &str) -> bool {
    let web = |url: &RelayUrl| matches!(url.scheme(), "http" | "https") && url.host_str().is_some();
    text.parse::<RelayUrl>().is_ok_and(|url| web(&url))
}

#[cfg(test)]
mod relay_tests {
    use super::is_relay_address;

    #[test]
    fn only_web_addresses_are_relays() {
        assert!(is_relay_address("https://relay.example.org"));
        assert!(is_relay_address("http://127.0.0.1:3340/"));
        for wrong in ["", "relay", "relay.example.org", "ftp://relay.example", "https://", "a b"] {
            assert!(!is_relay_address(wrong), "{wrong}");
        }
    }
}
