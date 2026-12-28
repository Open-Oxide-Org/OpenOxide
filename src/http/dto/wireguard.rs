use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{SwarmAddressSource, WireguardNetwork, WireguardPeer, WireguardPeerKind, WireguardPeerStatus};

#[laravel::input]
#[validate(authenticated)]
pub struct StoreNetwork {
    #[validate(required, max_length(60))]
    pub name: String,
    #[validate(max_length(18))]
    pub cidr: Option<String>,
    pub listen_port: Option<u16>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct UpdateNetwork {
    #[validate(required, max_length(60))]
    pub name: String,
    pub listen_port: Option<u16>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct PreflightNetwork {
    #[validate(required)]
    pub server_id: u64,
    pub listen_port: Option<u16>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct StorePeer {
    pub kind: WireguardPeerKind,
    /// Servers only.
    pub server_id: Option<u64>,
    /// Empty for a server others cannot dial; left out, its public address is used.
    #[validate(max_length(253))]
    pub endpoint_host: Option<String>,
    pub listen_port: Option<u16>,
    /// Devices only.
    #[validate(max_length(60))]
    pub name: Option<String>,
    /// A device that keeps its own private key.
    #[validate(max_length(64))]
    pub public_key: Option<String>,
}

/// A field the request leaves out keeps its value.
#[laravel::input]
#[validate(authenticated)]
pub struct UpdatePeer {
    #[validate(max_length(60))]
    pub name: Option<String>,
    #[validate(max_length(253))]
    pub endpoint_host: Option<String>,
    pub enabled: Option<bool>,
}

#[laravel::query]
pub struct RemovePeer {
    /// `1` forgets a server that cannot be reached.
    pub force: Option<u8>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct StoreSwarmAddress {
    pub source: SwarmAddressSource,
    /// Agrees to recreate a one-node cluster on the new address.
    #[serde(default)]
    pub confirm: bool,
}

#[derive(Debug, Serialize)]
pub struct NetworkView {
    pub id: u64,
    pub name: String,
    pub cidr: String,
    pub listen_port: i32,
    pub mtu: i32,
    pub revision: i32,
}

impl From<&WireguardNetwork> for NetworkView {
    fn from(network: &WireguardNetwork) -> Self {
        Self {
            id: network.id,
            name: network.name.clone(),
            cidr: network.cidr.clone(),
            listen_port: network.listen_port,
            mtu: network.mtu,
            revision: network.revision,
        }
    }
}

/// A peer as a page shows it. It has no field a private key could travel in.
#[derive(Debug, Serialize)]
pub struct PeerView {
    pub id: u64,
    pub kind: WireguardPeerKind,
    pub server_id: Option<u64>,
    pub name: String,
    pub public_key: String,
    pub address: String,
    pub endpoint_host: Option<String>,
    pub listen_port: i32,
    pub enabled: bool,
    pub status: WireguardPeerStatus,
    pub last_error: Option<String>,
    pub last_handshake_at: Option<Timestamp>,
    pub rx_bytes: i64,
    pub tx_bytes: i64,
    /// Whether the panel holds this peer's private key.
    pub holds_key: bool,
    /// A device whose downloaded config no longer matches the servers.
    pub config_outdated: bool,
    /// A server that has not taken the latest change.
    pub behind: bool,
}

impl PeerView {
    pub fn new(network: &WireguardNetwork, peer: &WireguardPeer, server_name: Option<&str>) -> Self {
        let server = peer.kind == WireguardPeerKind::Server;
        Self {
            id: peer.id,
            kind: peer.kind,
            server_id: peer.server_id,
            name: server_name
                .map(str::to_string)
                .or_else(|| peer.name.clone())
                .unwrap_or_default(),
            public_key: peer.public_key.clone(),
            address: peer.address.clone(),
            endpoint_host: peer.endpoint_host.clone(),
            listen_port: peer.listen_port.unwrap_or(network.listen_port),
            enabled: peer.enabled,
            status: peer.status,
            last_error: peer.last_error.clone(),
            last_handshake_at: peer.last_handshake_at,
            rx_bytes: peer.rx_bytes,
            tx_bytes: peer.tx_bytes,
            holds_key: peer.private_key_encrypted.is_some(),
            config_outdated: !server && peer.exported_revision == Some(0),
            behind: server && peer.applied_revision < network.revision,
        }
    }
}

/// A device's configuration, fetched on demand and never put in a page or a URL.
#[derive(Serialize)]
pub struct DeviceConfig {
    pub filename: String,
    pub config: String,
    /// `false` when the device keeps its own key and has to fill it in.
    pub complete: bool,
}

#[derive(Debug, Serialize)]
pub struct ServerNetwork {
    pub network: Option<NetworkView>,
    pub peer: Option<PeerView>,
    pub swarm_address_source: SwarmAddressSource,
    pub can_administer: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Created {
    pub id: u64,
}
