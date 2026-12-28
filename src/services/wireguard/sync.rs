//! Brings every host of one mesh to the network's revision. State driven: actions only edit rows,
//! so a retry, an offline server and a removal all go through the same pass.

use std::collections::HashMap;
use std::net::Ipv4Addr;

use laravel::cache;
use laravel::model::update;
use laravel::prelude::*;
use laravel::time::Timestamp;
use os::wireguard::WireGuardPrivateKey;

use crate::actions::server_leases;
use crate::events::{DashboardInvalidated, DashboardScope};
use crate::models::{Server, WireguardNetwork, WireguardPeer, WireguardPeerKind, WireguardPeerStatus};
use crate::services::wireguard::apply::{self, ApplyError, HostPlan};
use crate::services::wireguard::{plan, stats};

/// Outlasts installing the tools on a slow mirror.
const LEASE_SECONDS: i64 = 900;
const LOCK_MINUTES: i64 = 30;

/// One sync or membership change per mesh at a time.
pub fn lock_name(network_id: u64) -> String {
    format!("wireguard:{network_id}")
}

/// `false` when another sync of this mesh holds the lock; the next tick picks the work up.
pub async fn run(network_id: u64) -> laravel::Result<bool> {
    let ran = cache::lock(&lock_name(network_id), LOCK_MINUTES.minutes())?
        .get(|| async { converge(network_id).await })
        .await?;
    Ok(ran.is_some())
}

async fn peers_of(network_id: u64) -> laravel::Result<Vec<WireguardPeer>> {
    WireguardPeer::query()
        .filter(WireguardPeer::wireguard_network_id.eq(network_id))
        .order_by(WireguardPeer::id.asc())
        .get()
        .await
}

async fn servers_of(peers: &[WireguardPeer]) -> laravel::Result<HashMap<u64, Server>> {
    let ids: Vec<u64> = peers.iter().filter_map(|peer| peer.server_id).collect();
    Ok(Server::query()
        .filter(Server::id.is_in(ids))
        .get()
        .await?
        .into_iter()
        .map(|server| (server.id, server))
        .collect())
}

pub fn port_of(network: &WireguardNetwork, peer: &WireguardPeer) -> u16 {
    u16::try_from(peer.listen_port.unwrap_or(network.listen_port)).unwrap_or(plan::DEFAULT_PORT)
}

pub fn member(network: &WireguardNetwork, peer: &WireguardPeer) -> Option<plan::Member> {
    Some(plan::Member {
        public_key: peer.public_key.clone(),
        address: peer.address.parse::<Ipv4Addr>().ok()?,
        endpoint_host: peer.endpoint_host.clone().filter(|host| !host.is_empty()),
        listen_port: port_of(network, peer),
    })
}

/// Everyone who belongs in a configuration.
pub fn members(network: &WireguardNetwork, peers: &[WireguardPeer]) -> Vec<plan::Member> {
    peers
        .iter()
        .filter(|peer| peer.enabled && peer.status != WireguardPeerStatus::Removing)
        .filter_map(|peer| member(network, peer))
        .collect()
}

pub fn private_key(peer: &WireguardPeer) -> Option<WireGuardPrivateKey> {
    peer.private_key_encrypted
        .as_ref()
        .map(|key| WireGuardPrivateKey::from(key.as_ref()))
}

async fn converge(network_id: u64) -> laravel::Result<()> {
    let Some(network) = WireguardNetwork::find(network_id).await? else {
        return Ok(());
    };
    let peers = peers_of(network_id).await?;
    let servers = servers_of(&peers).await?;
    let members = members(&network, &peers);

    let mut behind: Vec<&WireguardPeer> = peers
        .iter()
        .filter(|peer| peer.kind == WireguardPeerKind::Server)
        .filter(|peer| {
            !matches!(peer.status, WireguardPeerStatus::Removing | WireguardPeerStatus::Failed)
                && plan::is_behind(peer.applied_revision, network.revision)
        })
        .collect();
    // A new server comes up before the others are told to dial it.
    behind.sort_by_key(|peer| peer.applied_revision);

    for peer in behind {
        let Some(server) = peer.server_id.and_then(|id| servers.get(&id)) else {
            continue;
        };
        // Busy servers stay behind until the next pass.
        if let Some(done) =
            server_leases::holding(server.id, LEASE_SECONDS, apply_peer(&network, peer, server, &members)).await?
        {
            done?;
        }
        announce(&network).await;
    }

    for peer in &peers {
        if peer.status != WireguardPeerStatus::Removing || peer.kind != WireguardPeerKind::Server {
            continue;
        }
        let Some(server) = peer.server_id.and_then(|id| servers.get(&id)) else {
            continue;
        };
        if let Some(done) =
            server_leases::holding(server.id, LEASE_SECONDS, remove_peer(&network, peer.clone(), server)).await?
        {
            done?;
        }
        announce(&network).await;
    }

    drop_removed_devices(&network).await?;
    refresh_stats(network_id, &servers).await
}

/// Writes only while the peer is still in the state the pass left it in, so a removal asked for
/// during a long apply is not overwritten.
async fn settle(
    peer_id: u64,
    status: WireguardPeerStatus,
    revision: i32,
    opened_port: bool,
    error: Option<&str>,
) -> laravel::Result<()> {
    let applying = WireguardPeer::id.eq(peer_id) & WireguardPeer::status.eq(WireguardPeerStatus::Applying);
    update!(WireguardPeer::query().filter(applying) {
        status: status,
        applied_revision: revision,
        firewall_rule_added: opened_port,
        last_error: error,
        updated_at: laravel::now(),
    })
    .await?;
    Ok(())
}

/// Tells open pages that a pass changed something.
async fn announce(network: &WireguardNetwork) {
    DashboardInvalidated::new(network.user_id, DashboardScope::Networks, Some(network.id))
        .after_commit()
        .await;
}

async fn apply_peer(
    network: &WireguardNetwork,
    peer: &WireguardPeer,
    server: &Server,
    members: &[plan::Member],
) -> laravel::Result<()> {
    let waiting = WireguardPeer::id.eq(peer.id) & WireguardPeer::status.ne(WireguardPeerStatus::Removing);
    let claimed = update!(WireguardPeer::query().filter(waiting) {
        status: WireguardPeerStatus::Applying,
        updated_at: laravel::now(),
    })
    .await?;
    if claimed == 0 {
        return Ok(());
    }

    let outcome = match host_plan(network, peer, members) {
        Ok(host) => apply::apply(server, host).await,
        Err(reason) => Err(ApplyError::Failed(reason)),
    };
    let opened = peer.firewall_rule_added;
    match outcome {
        Ok(applied) => {
            settle(
                peer.id,
                WireguardPeerStatus::Active,
                network.revision,
                opened || applied.opened_port,
                None,
            )
            .await
        }
        Err(ApplyError::Unreachable(reason)) => {
            let status = WireguardPeerStatus::Pending;
            settle(peer.id, status, peer.applied_revision, opened, Some(&reason)).await
        }
        Err(ApplyError::Failed(reason)) => {
            let status = WireguardPeerStatus::Failed;
            settle(peer.id, status, peer.applied_revision, opened, Some(&reason)).await
        }
    }
}

fn host_plan(network: &WireguardNetwork, peer: &WireguardPeer, members: &[plan::Member]) -> Result<HostPlan, String> {
    let cidr = plan::parse_cidr(&network.cidr).map_err(|error| error.to_string())?;
    let own = member(network, peer).ok_or("The server has no mesh address.")?;
    let secret = private_key(peer).ok_or("The server's key is missing.")?;
    let mtu = u16::try_from(network.mtu).unwrap_or(plan::DEFAULT_MTU);
    let config = plan::server_config(secret.clone(), cidr, mtu, &own, members).map_err(|error| error.to_string())?;
    Ok(HostPlan {
        cidr,
        port: own.listen_port,
        address: own.address,
        public_key: own.public_key,
        config,
        secret,
        first_join: peer.applied_revision == 0,
    })
}

async fn remove_peer(network: &WireguardNetwork, mut peer: WireguardPeer, server: &Server) -> laravel::Result<()> {
    match apply::teardown(server, port_of(network, &peer), peer.firewall_rule_added).await {
        Ok(()) => peer.delete().await?,
        Err(ApplyError::Unreachable(reason) | ApplyError::Failed(reason)) => {
            update!(peer {
                last_error: Some(reason.as_str())
            })
            .await?;
        }
    }
    Ok(())
}

/// A removed device keeps its row, and its address, until no server still lists its key.
async fn drop_removed_devices(network: &WireguardNetwork) -> laravel::Result<()> {
    let peers = peers_of(network.id).await?;
    let waiting = peers.iter().any(|peer| {
        peer.kind == WireguardPeerKind::Server
            && peer.status != WireguardPeerStatus::Removing
            && peer.applied_revision > 0
            && plan::is_behind(peer.applied_revision, network.revision)
    });
    if waiting {
        return Ok(());
    }
    for device in peers
        .into_iter()
        .filter(|peer| peer.kind == WireguardPeerKind::Device && peer.status == WireguardPeerStatus::Removing)
    {
        device.delete().await?;
    }
    Ok(())
}

async fn refresh_stats(network_id: u64, servers: &HashMap<u64, Server>) -> laravel::Result<()> {
    let peers = peers_of(network_id).await?;
    let mut hosts = Vec::new();
    for peer in peers.iter().filter(|peer| peer.status == WireguardPeerStatus::Active) {
        let Some(server) = peer.server_id.and_then(|id| servers.get(&id)) else {
            continue;
        };
        match stats::read(server, &peer.public_key).await {
            Ok(host) => hosts.push(host),
            Err(error) => tracing::debug!(server = server.id, %error, "No mesh statistics"),
        }
    }
    if hosts.is_empty() {
        return Ok(());
    }

    let combined = stats::combine(&hosts);
    let now: Timestamp = laravel::now().into();
    for mut peer in peers {
        let Some(seen) = combined.get(&peer.public_key) else {
            continue;
        };
        let handshake = seen
            .last_handshake
            .and_then(|second| Timestamp::from_second(second).ok())
            .or(peer.last_handshake_at);
        update!(peer {
            last_handshake_at: handshake,
            rx_bytes: i64::try_from(seen.received).unwrap_or(i64::MAX),
            tx_bytes: i64::try_from(seen.sent).unwrap_or(i64::MAX),
            stats_at: Some(now),
        })
        .await?;
    }
    Ok(())
}
