//! Address hints: the opaque bytes that travel in invitations and tell a peer
//! where to try. The device id, not the address, is what gets authenticated.

use std::net::SocketAddr;

use iroh::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};
use serde::{Deserialize, Serialize};
use udm_core::{Error, ErrorKind, Result};

const VERSION: u8 = 1;
const MAX_BYTES: usize = 2048;
const MAX_ADDRESSES: usize = 16;
const MAX_RELAYS: usize = 4;

#[derive(Serialize, Deserialize)]
struct Hints {
    direct: Vec<SocketAddr>,
    relays: Vec<String>,
}

pub(crate) fn encode(
    direct: impl IntoIterator<Item = SocketAddr>,
    relays: impl IntoIterator<Item = String>,
) -> Vec<u8> {
    let mut hints = Hints { direct: Vec::new(), relays: relays.into_iter().take(MAX_RELAYS).collect() };
    for address in direct {
        if hints.direct.len() < MAX_ADDRESSES && !hints.direct.contains(&address) {
            hints.direct.push(address);
        }
    }
    postcard::to_extend(&hints, vec![VERSION]).expect("encoding into a vector cannot fail")
}

pub(crate) fn decode(id: EndpointId, bytes: &[u8]) -> Result<EndpointAddr> {
    let bad = || Error::malformed("the connection details could not be read");
    let (&version, body) = bytes.split_first().ok_or_else(bad)?;
    if bytes.len() > MAX_BYTES {
        return Err(Error::new(ErrorKind::LimitExceeded, "the connection details are too long"));
    }
    if version != VERSION {
        return Err(Error::new(ErrorKind::Unsupported, "the connection details come from a newer version"));
    }
    let (hints, rest) = postcard::take_from_bytes::<Hints>(body).map_err(|_| bad())?;
    if !rest.is_empty() || hints.direct.len() > MAX_ADDRESSES || hints.relays.len() > MAX_RELAYS {
        return Err(bad());
    }
    let relays = hints
        .relays
        .iter()
        .map(|url| url.parse::<RelayUrl>().map(TransportAddr::Relay).map_err(|_| bad()))
        .collect::<Result<Vec<_>>>()?;
    Ok(EndpointAddr::from_parts(id, hints.direct.into_iter().map(TransportAddr::Ip).chain(relays)))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn id() -> EndpointId {
        iroh::SecretKey::from_bytes(&[7; 32]).public()
    }

    #[test]
    fn round_trips() {
        let direct: SocketAddr = "127.0.0.1:4000".parse().unwrap();
        let bytes = encode([direct, direct], ["https://relay.example.org./".to_owned()]);
        let address = decode(id(), &bytes).unwrap();
        assert_eq!(address.ip_addrs().copied().collect::<Vec<_>>(), [direct]);
        assert_eq!(address.relay_urls().count(), 1);
    }

    proptest! {
        #[test]
        fn hostile_hints_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..3000)) {
            let _ = decode(id(), &bytes);
        }
    }
}
