//! The other nodes of a server's Swarm and the addresses they reach it from, out of the panel's
//! own servers and the last node list a sync read.

use std::net::IpAddr;

use crate::models::{Server, SwarmAddressSource, SwarmSnapshot};
use crate::services::swarm::{SwarmNode, address};

#[derive(Debug, Default)]
pub struct Peers {
    pub addresses: Vec<IpAddr>,
    /// Nodes with no usable address, by name.
    pub unknown: Vec<String>,
}

pub async fn peers(server: &Server) -> laravel::Result<Peers> {
    if server.swarm_state.as_deref() != Some("active") && server.swarm_role.is_none() {
        return Ok(Peers::default());
    }
    let servers = match &server.swarm_cluster_id {
        Some(cluster) => {
            Server::query()
                .filter(Server::swarm_cluster_id.eq(cluster.clone()))
                .get()
                .await?
        }
        None => Vec::new(),
    };
    let nodes = listed_nodes(server, &servers).await?;
    let own = |node: &SwarmNode| server.swarm_node_id.as_deref() == Some(node.id.as_str());
    let others: Vec<&Server> = servers
        .iter()
        .filter(|peer| peer.id != server.id && peer.swarm_role.is_some())
        .filter(|peer| peer.swarm_node_id.is_none() || peer.swarm_node_id != server.swarm_node_id)
        .collect();

    let mut peers = Peers::default();
    for node in nodes.iter().filter(|node| !own(node)) {
        let mut found: Vec<IpAddr> = usable(&node.addr).into_iter().collect();
        for peer in &others {
            if peer.swarm_node_id.as_deref() == Some(node.id.as_str()) {
                found.extend(addresses(peer).await);
            }
        }
        if found.is_empty() {
            peers.unknown.push(node.hostname.clone());
        }
        peers.addresses.extend(found);
    }
    // Servers that joined after the node list was read.
    for peer in others {
        let listed = nodes
            .iter()
            .any(|node| peer.swarm_node_id.as_deref() == Some(node.id.as_str()));
        if listed {
            continue;
        }
        let found = addresses(peer).await;
        if found.is_empty() {
            peers.unknown.push(peer.name.clone());
        }
        peers.addresses.extend(found);
    }
    // A worker has a manager even when the panel has never heard of it.
    if server.swarm_worker() && peers.addresses.is_empty() && peers.unknown.is_empty() {
        peers.unknown.push("the cluster's managers".into());
    }
    peers.addresses.sort_unstable();
    peers.addresses.dedup();
    Ok(peers)
}

/// The newest node list read for any server of the cluster.
async fn listed_nodes(server: &Server, servers: &[Server]) -> laravel::Result<Vec<SwarmNode>> {
    let mut ids: Vec<u64> = servers.iter().map(|peer| peer.id).collect();
    ids.push(server.id);
    let rows = SwarmSnapshot::query()
        .filter(SwarmSnapshot::server_id.is_in(ids))
        .get()
        .await?;
    Ok(rows
        .iter()
        .filter_map(SwarmSnapshot::overview)
        .filter(|overview| {
            // A list from before the server changed cluster describes somebody else's nodes.
            overview
                .nodes
                .iter()
                .any(|node| server.swarm_node_id.as_deref() == Some(node.id.as_str()))
        })
        .max_by_key(|overview| overview.read_at)
        .map(|overview| overview.nodes)
        .unwrap_or_default())
}

/// Loopback and unspecified addresses name no peer.
fn usable(text: &str) -> Option<IpAddr> {
    text.trim()
        .parse::<IpAddr>()
        .ok()
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

async fn addresses(peer: &Server) -> Vec<IpAddr> {
    if peer.swarm_address_source == SwarmAddressSource::Mesh {
        return address::mesh_address(peer)
            .await
            .ok()
            .and_then(|mesh| usable(mesh.split('/').next()?))
            .into_iter()
            .collect();
    }
    [Some(peer.host.as_str()), peer.public_ip.as_deref()]
        .into_iter()
        .flatten()
        .filter_map(usable)
        .collect()
}
