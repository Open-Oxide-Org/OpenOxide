use laravel::auth::policy;
use laravel::crypt::Encrypted;
use laravel::model::{BelongsTo, HasMany, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{Server, User, Workspace, WorkspaceRole, can_use};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum WireguardPeerKind {
    Server,
    Device,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum WireguardPeerStatus {
    /// Waiting for a sync, or for a host that could not be reached.
    #[default]
    Pending,
    Applying,
    Active,
    /// Leaving the mesh; the row goes once every host has dropped it.
    Removing,
    /// The host refused the change. Only an explicit retry tries again.
    Failed,
}

/// Which of a server's addresses its Swarm traffic uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum SwarmAddressSource {
    #[default]
    Public,
    Mesh,
}

#[model]
pub struct WireguardNetwork {
    pub id: u64,
    pub user_id: u64,
    pub workspace_id: Option<u64>,
    pub name: String,
    pub cidr: String,
    #[default]
    pub listen_port: i32,
    #[default]
    pub mtu: i32,
    #[default]
    pub revision: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[has_many]
    pub peers: HasMany<WireguardPeer>,
}

#[model]
pub struct WireguardPeer {
    pub id: u64,
    pub wireguard_network_id: u64,
    pub server_id: Option<u64>,
    pub kind: WireguardPeerKind,
    pub name: Option<String>,
    pub public_key: String,
    #[serde(skip)]
    pub private_key_encrypted: Option<Encrypted<String>>,
    pub address: String,
    pub endpoint_host: Option<String>,
    pub listen_port: Option<i32>,
    #[default]
    pub enabled: bool,
    #[default]
    pub status: WireguardPeerStatus,
    #[default]
    pub applied_revision: i32,
    pub exported_revision: Option<i32>,
    #[default]
    pub firewall_rule_added: bool,
    pub last_error: Option<String>,
    pub last_handshake_at: Option<Timestamp>,
    #[default]
    pub rx_bytes: i64,
    #[default]
    pub tx_bytes: i64,
    pub stats_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub server: BelongsTo<Option<Server>>,
}

pub struct WireguardNetworkPolicy;

#[policy]
impl WireguardNetworkPolicy {
    pub fn view(user: &User, network: &WireguardNetwork) -> bool {
        can_use(user, network.user_id, network.workspace_id)
    }

    /// Changing who is on the private network, and reading a device's key.
    pub async fn manage(user: &User, network: &WireguardNetwork) -> laravel::Result<bool> {
        if !can_use(user, network.user_id, network.workspace_id) {
            return Ok(false);
        }
        let Some(workspace_id) = network.workspace_id else {
            return Ok(true);
        };
        let Some(workspace) = Workspace::find(workspace_id).await? else {
            return Ok(false);
        };
        Ok(workspace.role_of(user.id).await?.is_some_and(WorkspaceRole::can_manage))
    }
}
