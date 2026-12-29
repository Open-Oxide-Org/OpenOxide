//! Changes to who is on the private mesh. Each edits rows, bumps the revision and queues a sync;
//! each is authorized and audited here.

use std::net::Ipv4Addr;
use std::time::Duration;

use laravel::cache;
use laravel::db;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use os::wireguard::{WireGuardKeypair, WireGuardPeerBuilder};

use crate::actions::server_leases;
use crate::events::{AuditRecorded, AuditResource};
use crate::http::dto::errors::ApiError;
use crate::http::dto::wireguard::{DeviceConfig, StoreNetwork, StorePeer, UpdateNetwork, UpdatePeer};
use crate::jobs::SyncWireguardNetwork;
use crate::models::{
    ActiveWorkspace, Server, ServerPolicy, SwarmAddressSource, User, WireguardNetwork, WireguardNetworkPolicy,
    WireguardPeer, WireguardPeerKind, WireguardPeerStatus, Workspace,
};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::public_ip::server_public_ip;
use crate::services::wireguard::preflight::{self, Preflight};
use crate::services::wireguard::{apply, plan, sync};

fn refuse(code: &'static str, message: impl Into<String>) -> laravel::Error {
    ApiError::response(StatusCode::CONFLICT, code, message)
}

fn invalid(field: &str, message: impl Into<String>) -> laravel::Error {
    let message = message.into();
    ApiError::fields(message.clone(), serde_json::json!({ field: [message] }))
}

async fn audit(user: &User, action: &str, network: &WireguardNetwork, detail: Option<&str>) {
    AuditRecorded::on(user, action, (AuditResource::Network, &network.name))
        .maybe_detail(detail)
        .await;
}

fn keypair() -> laravel::Result<WireGuardKeypair> {
    WireGuardKeypair::generate().map_err(|error| laravel::Error::msg(error.to_string()))
}

pub async fn dispatch_sync(network_id: u64) -> laravel::Result<()> {
    SyncWireguardNetwork { network_id }.dispatch().await?;
    Ok(())
}

/// Runs a membership change while no sync and no other change touches this mesh. The sync can
/// hold the lock for minutes, so changes use their own.
async fn changing<T>(network_id: u64, work: impl Future<Output = laravel::Result<T>>) -> laravel::Result<T> {
    cache::lock(&format!("wireguard:{network_id}:membership"), 2.minutes())?
        .get(|| work)
        .await?
        .ok_or_else(|| refuse("network_busy", "The network is being changed. Try again in a moment."))
}

/// Moves the network on, so every server is behind until it has applied it.
async fn bump(network_id: u64, devices_outdated: bool) -> laravel::Result<()> {
    let mut network = WireguardNetwork::query().find_or_fail(network_id).await?;
    let revision = network.revision + 1;
    update!(network { revision: revision }).await?;
    if devices_outdated {
        // Zero marks a downloaded config as stale; NULL stays "never downloaded".
        let exported =
            WireguardPeer::wireguard_network_id.eq(network_id) & WireguardPeer::exported_revision.is_not_null();
        update!(WireguardPeer::query().filter(exported) {
            exported_revision: Some(0),
            updated_at: laravel::now(),
        })
        .await?;
    }
    Ok(())
}

pub async fn create_network(
    user: &User,
    workspace: &ActiveWorkspace,
    form: &StoreNetwork,
) -> laravel::Result<WireguardNetwork> {
    workspace.authorize_management()?;
    let cidr = plan::parse_cidr(
        form.cidr
            .as_deref()
            .filter(|text| !text.is_empty())
            .unwrap_or(plan::DEFAULT_CIDR),
    )
    .map_err(|error| invalid("cidr", error.to_string()))?;
    let port = form.listen_port.unwrap_or(plan::DEFAULT_PORT);
    if port == 0 {
        return Err(invalid("listen_port", "Ports start at 1."));
    }

    let exists = || refuse("network_exists", "This workspace already has a private network.");
    let taken = WireguardNetwork::query()
        .filter(crate::in_workspace!(WireguardNetwork, workspace.scope()))
        .exists()
        .await?;
    if taken {
        return Err(exists());
    }
    let network = create!(WireguardNetwork {
        user_id: user.id,
        workspace_id: Some(workspace.id()),
        name: form.name.as_str(),
        cidr: cidr.to_string(),
        listen_port: i32::from(port),
    })
    .await
    .map_err(|error| {
        if db::is_unique_violation(&error) {
            exists()
        } else {
            error
        }
    })?;

    audit(user, "network.created", &network, Some(&network.cidr)).await;
    Ok(network)
}

pub async fn update_network(user: &User, mut network: WireguardNetwork, form: &UpdateNetwork) -> laravel::Result<()> {
    user.authorize(WireguardNetworkPolicy::manage, &network).await?;
    let port = match form.listen_port {
        Some(0) => return Err(invalid("listen_port", "Ports start at 1.")),
        Some(port) => i32::from(port),
        None => network.listen_port,
    };
    if port != network.listen_port {
        // A joined server has a firewall rule for the old port.
        let joined = WireguardPeer::query()
            .filter(
                WireguardPeer::wireguard_network_id.eq(network.id) & WireguardPeer::kind.eq(WireguardPeerKind::Server),
            )
            .exists()
            .await?;
        if joined {
            return Err(refuse("network_in_use", "Remove the servers before changing the port."));
        }
    }
    update!(network {
        name: form.name.as_str(),
        listen_port: port,
    })
    .await
}

pub async fn delete_network(user: &User, network: WireguardNetwork) -> laravel::Result<()> {
    user.authorize(WireguardNetworkPolicy::manage, &network).await?;
    let id = network.id;
    changing(id, async {
        let servers = WireguardPeer::query()
            .filter(WireguardPeer::wireguard_network_id.eq(id) & WireguardPeer::kind.eq(WireguardPeerKind::Server))
            .exists()
            .await?;
        if servers {
            return Err(refuse("network_in_use", "Remove the servers from the network first."));
        }
        let name = network.name.clone();
        network.delete().await?;
        AuditRecorded::on(user, "network.deleted", (AuditResource::Network, &name)).await;
        Ok(())
    })
    .await
}

/// A server of the workspace the caller may cut off, which a mesh change can do.
async fn joinable(user: &User, workspace: &ActiveWorkspace, server_id: u64) -> laravel::Result<Server> {
    let scope = workspace.scope();
    let server = Server::query()
        .filter(crate::workspace_servers!(scope) & Server::id.eq(server_id))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    user.authorize(ServerPolicy::administer, &server).await?;
    Ok(server)
}

async fn inspect(server: &Server, network: &WireguardNetwork, port: u16) -> laravel::Result<Preflight> {
    let cidr = plan::parse_cidr(&network.cidr).map_err(|error| invalid("cidr", error.to_string()))?;
    let unreachable = |reason: String| ApiError::response(StatusCode::BAD_GATEWAY, "server_unreachable", reason);
    let executor = ServerExecutor::new(server)
        .map_err(unreachable)?
        .script_executor()
        .await
        .map_err(unreachable)?;
    preflight::run(&executor, cidr, port).await.map_err(unreachable)
}

pub async fn preflight_server(
    user: &User,
    network: &WireguardNetwork,
    server_id: u64,
    listen_port: Option<u16>,
) -> laravel::Result<Preflight> {
    user.authorize(WireguardNetworkPolicy::manage, network).await?;
    let workspace = Workspace::active(user).await?;
    let server = joinable(user, &workspace, server_id).await?;
    let port = listen_port.unwrap_or_else(|| u16::try_from(network.listen_port).unwrap_or(plan::DEFAULT_PORT));
    inspect(&server, network, port).await
}

pub async fn add_peer(user: &User, network: &WireguardNetwork, form: &StorePeer) -> laravel::Result<WireguardPeer> {
    user.authorize(WireguardNetworkPolicy::manage, network).await?;
    match form.kind {
        WireguardPeerKind::Server => add_server(user, network, form).await,
        WireguardPeerKind::Device => add_device(user, network, form).await,
    }
}

/// A well formed key, for running the config validator over one field.
const ANY_KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

/// An endpoint others can write into a configuration.
fn endpoint(host: &str, port: u16) -> laravel::Result<String> {
    let host = host.trim();
    // Borrow the config validator, so nothing that would break out of its line gets stored.
    WireGuardPeerBuilder::new(ANY_KEY)
        .allowed_ip("10.0.0.1/32")
        .endpoint(format!("{host}:{port}"))
        .build()
        .map_err(|_| invalid("endpoint_host", "Enter a host name or an IPv4 address."))?;
    Ok(host.to_string())
}

async fn add_server(user: &User, network: &WireguardNetwork, form: &StorePeer) -> laravel::Result<WireguardPeer> {
    let workspace = Workspace::active(user).await?;
    let server_id = form.server_id.ok_or_else(|| invalid("server_id", "Choose a server."))?;
    let server = joinable(user, &workspace, server_id).await?;
    let member = WireguardPeer::query()
        .filter(WireguardPeer::server_id.eq(Some(server.id)))
        .exists()
        .await?;
    let joined = || refuse("already_joined", "This server is already on a private network.");
    if member {
        return Err(joined());
    }
    if form.listen_port == Some(0) {
        return Err(invalid("listen_port", "Ports start at 1."));
    }
    let port = form
        .listen_port
        .unwrap_or_else(|| u16::try_from(network.listen_port).unwrap_or(plan::DEFAULT_PORT));
    let host = match form.endpoint_host.as_deref().map(str::trim) {
        Some("") => None,
        Some(host) => Some(endpoint(host, port)?),
        None => server_public_ip(&server).map(|ip| ip.to_string()),
    };

    let report = inspect(&server, network, port).await?;
    if !report.passed() {
        return Err(refuse("preflight_failed", report.summary()));
    }

    let peer = insert(network, |address| {
        let server_id = server.id;
        let host = host.clone();
        async move {
            let keys = keypair()?;
            create!(WireguardPeer {
                wireguard_network_id: network.id,
                server_id: Some(server_id),
                kind: WireguardPeerKind::Server,
                public_key: keys.public_key.as_str(),
                private_key_encrypted: Some(keys.private_key.expose()),
                address: address.to_string(),
                endpoint_host: host.as_deref(),
                listen_port: form.listen_port.map(i32::from),
            })
            .await
        }
    })
    .await
    .map_err(|error| {
        if db::is_unique_violation(&error) {
            joined()
        } else {
            error
        }
    })?;

    bump(network.id, true).await?;
    dispatch_sync(network.id).await?;
    audit(user, "network.peer_added", network, Some(&server.name)).await;
    Ok(peer)
}

async fn add_device(user: &User, network: &WireguardNetwork, form: &StorePeer) -> laravel::Result<WireguardPeer> {
    let name = form
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| invalid("name", "Name the device."))?;
    let own_key = form.public_key.as_deref().map(str::trim).filter(|key| !key.is_empty());
    if let Some(key) = own_key {
        WireGuardPeerBuilder::new(key)
            .allowed_ip("10.0.0.1/32")
            .build()
            .map_err(|_| invalid("public_key", "That is not a WireGuard public key."))?;
    }
    let in_use = || invalid("public_key", "That key is already on a network.");
    if let Some(key) = own_key
        && WireguardPeer::query()
            .filter(WireguardPeer::public_key.eq(key))
            .exists()
            .await?
    {
        return Err(in_use());
    }

    let peer = insert(network, |address| async move {
        let (public_key, private_key) = match own_key {
            Some(key) => (key.to_string(), None),
            None => {
                let keys = keypair()?;
                (keys.public_key, Some(keys.private_key))
            }
        };
        create!(WireguardPeer {
            wireguard_network_id: network.id,
            kind: WireguardPeerKind::Device,
            name: Some(name),
            public_key: public_key,
            private_key_encrypted: private_key.as_ref().map(|key| key.expose()),
            address: address.to_string(),
            // Nothing on a host has to happen for the device itself.
            status: WireguardPeerStatus::Active,
        })
        .await
    })
    .await?;

    bump(network.id, false).await?;
    dispatch_sync(network.id).await?;
    audit(user, "network.peer_added", network, Some(name)).await;
    Ok(peer)
}

/// Allocates the next address and stores the peer under it.
async fn insert<F, Fut>(network: &WireguardNetwork, store: F) -> laravel::Result<WireguardPeer>
where
    F: FnOnce(Ipv4Addr) -> Fut,
    Fut: Future<Output = laravel::Result<WireguardPeer>>,
{
    let cidr = plan::parse_cidr(&network.cidr).map_err(|error| invalid("cidr", error.to_string()))?;
    changing(network.id, async {
        let taken: Vec<Ipv4Addr> = WireguardPeer::query()
            .filter(WireguardPeer::wireguard_network_id.eq(network.id))
            .get()
            .await?
            .iter()
            .filter_map(|peer| peer.address.parse().ok())
            .collect();
        let address =
            plan::allocate_address(cidr, &taken).map_err(|error| refuse("network_full", error.to_string()))?;
        store(address).await
    })
    .await
}

async fn peer_of(network: &WireguardNetwork, peer_id: u64) -> laravel::Result<WireguardPeer> {
    WireguardPeer::query()
        .filter(WireguardPeer::wireguard_network_id.eq(network.id) & WireguardPeer::id.eq(peer_id))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn update_peer(
    user: &User,
    network: &WireguardNetwork,
    peer_id: u64,
    form: &UpdatePeer,
) -> laravel::Result<()> {
    user.authorize(WireguardNetworkPolicy::manage, network).await?;
    let mut peer = peer_of(network, peer_id).await?;
    let device = peer.kind == WireguardPeerKind::Device;

    if device && let Some(name) = form.name.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
        update!(peer { name: Some(name) }).await?;
    }

    let enabled = form.enabled.filter(|enabled| device && *enabled != peer.enabled);
    let port = u16::try_from(peer.listen_port.unwrap_or(network.listen_port)).unwrap_or(plan::DEFAULT_PORT);
    let host = match form.endpoint_host.as_deref().map(str::trim).filter(|_| !device) {
        None => None,
        Some("") => Some(None),
        Some(host) => Some(Some(endpoint(host, port)?)),
    }
    .filter(|host| *host != peer.endpoint_host);

    if enabled.is_none() && host.is_none() {
        return Ok(());
    }
    if let Some(enabled) = enabled {
        update!(peer { enabled: enabled }).await?;
    }
    let moved = host.is_some();
    if let Some(host) = host {
        update!(peer {
            endpoint_host: host.as_deref()
        })
        .await?;
    }
    bump(network.id, moved).await?;
    dispatch_sync(network.id).await
}

/// Whether this server's Swarm traffic runs over the mesh, so leaving would cut its cluster.
fn swarm_uses_mesh(server: &Server) -> bool {
    server.swarm_address_source == SwarmAddressSource::Mesh && server.swarm_state.as_deref() == Some("active")
}

pub async fn remove_peer(user: &User, network: &WireguardNetwork, peer_id: u64, force: bool) -> laravel::Result<()> {
    user.authorize(WireguardNetworkPolicy::manage, network).await?;
    let mut peer = peer_of(network, peer_id).await?;
    let mut label = peer.name.clone().unwrap_or_default();
    if let Some(server_id) = peer.server_id
        && let Some(server) = Server::find(server_id).await?
    {
        user.authorize(ServerPolicy::administer, &server).await?;
        if swarm_uses_mesh(&server) && !force {
            return Err(refuse(
                "swarm_on_mesh",
                "This server's Swarm runs over the private network. Leave the Swarm first.",
            ));
        }
        label = server.name;
    }

    // Nothing was ever applied, so there is nothing on a host to undo.
    let never_applied = peer.kind == WireguardPeerKind::Server
        && peer.applied_revision == 0
        && matches!(peer.status, WireguardPeerStatus::Pending | WireguardPeerStatus::Failed);
    let server_peer = peer.kind == WireguardPeerKind::Server;
    changing(network.id, async {
        // Conditional, so a sync that has just claimed the peer is not left configuring a ghost.
        let waiting = WireguardPeer::id.eq(peer.id)
            & WireguardPeer::status.is_in([WireguardPeerStatus::Pending, WireguardPeerStatus::Failed]);
        let dropped = never_applied && WireguardPeer::query().filter(waiting).delete().await? > 0;
        if !dropped && force && server_peer {
            peer.delete().await?;
        } else if !dropped {
            update!(peer {
                status: WireguardPeerStatus::Removing,
                last_error: None::<String>,
            })
            .await?;
        }
        bump(network.id, server_peer).await
    })
    .await?;

    dispatch_sync(network.id).await?;
    audit(user, "network.peer_removed", network, Some(&label)).await;
    Ok(())
}

/// Tries the failed servers again, and any that are behind.
pub async fn retry(user: &User, network: &WireguardNetwork) -> laravel::Result<()> {
    user.authorize(WireguardNetworkPolicy::manage, network).await?;
    let failed =
        WireguardPeer::wireguard_network_id.eq(network.id) & WireguardPeer::status.eq(WireguardPeerStatus::Failed);
    update!(WireguardPeer::query().filter(failed) {
        status: WireguardPeerStatus::Pending,
        updated_at: laravel::now(),
    })
    .await?;
    dispatch_sync(network.id).await
}

pub async fn device_config(user: &User, network: &WireguardNetwork, peer_id: u64) -> laravel::Result<DeviceConfig> {
    user.authorize(WireguardNetworkPolicy::manage, network).await?;
    let mut peer = peer_of(network, peer_id).await?;
    if peer.kind != WireguardPeerKind::Device || peer.status == WireguardPeerStatus::Removing {
        return Err(ApiError::not_found());
    }
    let peers = WireguardPeer::query()
        .filter(WireguardPeer::wireguard_network_id.eq(network.id) & WireguardPeer::kind.eq(WireguardPeerKind::Server))
        .order_by(WireguardPeer::id.asc())
        .get()
        .await?;
    let own = sync::member(network, &peer).ok_or_else(ApiError::not_found)?;
    let key = sync::private_key(&peer);
    let complete = key.is_some();
    let mtu = u16::try_from(network.mtu).unwrap_or(plan::DEFAULT_MTU);
    let config = plan::device_config(key, mtu, &own, &sync::members(network, &peers))
        .map_err(|error| refuse("config_unavailable", error.to_string()))?;

    update!(peer {
        exported_revision: Some(network.revision)
    })
    .await?;
    let name = peer.name.clone().unwrap_or_default();
    audit(user, "network.config_viewed", network, Some(&name)).await;

    Ok(DeviceConfig {
        filename: format!("{}.conf", plan::INTERFACE),
        config,
        complete,
    })
}

/// A host that stops answering must not keep its server from being deleted.
const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(15);

/// Before a server is deleted: take it out of its mesh and off the other hosts.
pub async fn forget_server(server: &Server, reachable: bool) -> laravel::Result<()> {
    let Some(peer) = WireguardPeer::query()
        .filter(WireguardPeer::server_id.eq(Some(server.id)))
        .first()
        .await?
    else {
        return Ok(());
    };
    let Some(network) = WireguardNetwork::find(peer.wireguard_network_id).await? else {
        return Ok(());
    };
    let port = sync::port_of(&network, &peer);
    let opened = peer.firewall_rule_added;
    // Best effort: an unreachable or busy host must not keep the server from being deleted.
    if reachable {
        let teardown = tokio::time::timeout(TEARDOWN_TIMEOUT, apply::teardown(server, port, opened));
        match server_leases::holding(server.id, 300, teardown).await? {
            Some(Ok(Err(error))) => {
                tracing::warn!(server = server.id, ?error, "The mesh was not removed from the host");
            }
            Some(Err(_)) => tracing::warn!(server = server.id, "Removing the mesh from the host timed out"),
            _ => {}
        }
    }
    changing(network.id, async {
        peer.delete().await?;
        bump(network.id, true).await
    })
    .await?;
    dispatch_sync(network.id).await
}
