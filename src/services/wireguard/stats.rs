//! Handshakes and byte counters, read as separate `wg show` fields so no key is ever printed.

use std::collections::HashMap;

use os::OsCli;
use os::wireguard::{WireGuardHandshake, WireGuardTransfer};

use crate::models::Server;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::inspection;
use crate::services::wireguard::plan::INTERFACE;

/// What one server's tunnel reports about the others.
#[derive(Clone, Debug, Default)]
pub struct HostStats {
    pub public_key: String,
    pub handshakes: Vec<WireGuardHandshake>,
    pub transfers: Vec<WireGuardTransfer>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerStats {
    pub last_handshake: Option<i64>,
    /// Bytes since the tunnel started, from the peer's own point of view.
    pub received: u64,
    pub sent: u64,
}

pub async fn read(server: &Server, public_key: &str) -> Result<HostStats, String> {
    let executor = ServerExecutor::new(server)?.script_executor().await?;
    let cli = OsCli::new(&executor);
    let interface = cli.wireguard().interface(INTERFACE);
    let handshakes = interface
        .parsed_handshakes()
        .await
        .map_err(|error| inspection::failure(&error))?;
    let transfers = interface
        .transfers()
        .await
        .map_err(|error| inspection::failure(&error))?;
    Ok(HostStats {
        public_key: public_key.to_string(),
        handshakes,
        transfers,
    })
}

/// Totals by public key. A server's counters are its own; a device has none, so its are what the
/// servers report about it, with the directions swapped.
pub fn combine(hosts: &[HostStats]) -> HashMap<String, PeerStats> {
    let mut peers: HashMap<String, PeerStats> = HashMap::new();
    for host in hosts {
        for handshake in &host.handshakes {
            // A handshake is news about both ends.
            for key in [&handshake.public_key, &host.public_key] {
                let entry = peers.entry(key.clone()).or_default();
                entry.last_handshake = entry.last_handshake.max(handshake.timestamp);
            }
        }
    }
    for host in hosts {
        for transfer in &host.transfers {
            let own = peers.entry(host.public_key.clone()).or_default();
            own.received += transfer.received;
            own.sent += transfer.sent;
            if !hosts.iter().any(|other| other.public_key == transfer.public_key) {
                let device = peers.entry(transfer.public_key.clone()).or_default();
                device.received += transfer.sent;
                device.sent += transfer.received;
            }
        }
    }
    peers
}
