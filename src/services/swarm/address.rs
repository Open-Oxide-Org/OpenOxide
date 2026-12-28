//! Which address a server's Swarm traffic uses: its public one, or its one on the private mesh.
//! It is only ever the mesh because someone chose it.

use laravel::model::update;

use crate::models::{Server, SwarmAddressSource, WireguardPeer, WireguardPeerStatus};
use crate::services::swarm::advertise_addr;

async fn peer_of(server_id: u64) -> Result<Option<WireguardPeer>, String> {
    WireguardPeer::query()
        .filter(WireguardPeer::server_id.eq(Some(server_id)))
        .first()
        .await
        .map_err(|error| error.to_string())
}

/// The server's mesh address, while its tunnel is up.
pub async fn mesh_address(server: &Server) -> Result<String, String> {
    peer_of(server.id)
        .await?
        .filter(|peer| peer.status == WireguardPeerStatus::Active)
        .map(|peer| peer.address)
        .ok_or_else(|| format!("{} is not connected to the private network.", server.name))
}

/// What to advertise when this server starts a cluster; `None` leaves the choice to Docker.
pub async fn address_for(server: &Server) -> Result<Option<String>, String> {
    match server.swarm_address_source {
        SwarmAddressSource::Public => Ok(advertise_addr(&server.host, server.public_ip.as_deref())),
        SwarmAddressSource::Mesh => mesh_address(server).await.map(Some),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct JoinAddress {
    pub address: Option<String>,
    pub source: SwarmAddressSource,
}

/// What a joining server advertises: the same kind of address the manager is reached on.
pub async fn join_address(target: &Server, manager: &Server, manager_addr: &str) -> Result<JoinAddress, String> {
    let meshed = peer_of(manager.id).await?.filter(|peer| peer.address == manager_addr);
    let Some(manager_peer) = meshed else {
        return Ok(JoinAddress {
            address: advertise_addr(&target.host, target.public_ip.as_deref()),
            source: SwarmAddressSource::Public,
        });
    };
    let same_network = peer_of(target.id)
        .await?
        .is_some_and(|peer| peer.wireguard_network_id == manager_peer.wireguard_network_id);
    if !same_network {
        return Err(format!(
            "{}'s cluster runs over the private network. Add {} to that network first.",
            manager.name, target.name
        ));
    }
    Ok(JoinAddress {
        address: Some(mesh_address(target).await?),
        source: SwarmAddressSource::Mesh,
    })
}

pub async fn remember(server_id: u64, source: SwarmAddressSource) -> laravel::Result<()> {
    if let Some(mut server) = Server::find(server_id).await?
        && server.swarm_address_source != source
    {
        update!(server {
            swarm_address_source: source
        })
        .await?;
    }
    Ok(())
}
