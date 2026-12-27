//! Reading a cluster's nodes and keeping the panel's cached columns in step with them.

use super::NodeChange;
use super::SwarmNode;
use super::SwarmStatus;
use super::docker;
use super::failure;
use super::resolver::control;
use super::resolver::follow_new_leader;
use super::status;
use crate::models::Server;
use crate::models::ServerStatus;
use crate::services::deploy::swarm::SwarmSettings;
use crate::services::swarm::workload;
use crate::services::swarm::workload::NodeWorkload;
use laravel::model::update;
use laravel::time::Timestamp;
use os::docker::DockerCli;
use os::docker::core::types::LocalNodeState;
use os::docker::core::types::NodeAvailability;
use os::docker::core::types::NodeRole;
use os::docker::core::types::NodeState;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;

/// The panel server registered for one Swarm node, among `owner`'s servers. `node` is a node id,
/// or a hostname that only one node has.
pub async fn node_server(docker: &DockerCli, owner: u64, node: &str) -> Result<Option<Server>, String> {
    let nodes = nodes(docker, None).await?;
    let mut named = nodes.iter().filter(|listed| listed.hostname == node);
    let only = named.next().filter(|_| named.next().is_none());
    let Some(node) = nodes.iter().find(|listed| listed.id == node).or(only) else {
        return Ok(None);
    };
    Server::query()
        .filter(Server::user_id.eq(owner) & Server::swarm_node_id.eq(node.id.as_str()))
        .first()
        .await
        .map_err(|error| error.to_string())
}

/// Brings a data pin up to date with the cluster's `nodes`: records the id of a hostname-only pin,
/// and follows a pinned server that joined again under a new id. Returns whether it changed; a pin
/// that could mean more than one node is left alone.
pub async fn heal_pin(settings: &mut SwarmSettings, control: &Server, nodes: &[SwarmNode]) -> Result<bool, String> {
    if settings.pinned_node.is_none() {
        return Ok(false);
    }
    let peers = control.accessible_peers().await.map_err(|error| error.to_string())?;
    let server_node = peers
        .iter()
        .find(|server| Some(server.id) == settings.pinned_server_id)
        .and_then(|server| server.swarm_node_id.as_deref());
    let Some(node) = settings.pinned_in(nodes, server_node) else {
        return Ok(false);
    };
    let server_id = peers
        .iter()
        .find(|server| server.swarm_node_id.as_deref() == Some(node.id.as_str()))
        .map(|server| server.id)
        .or(settings.pinned_server_id);
    let changed =
        settings.pinned_node_id.as_deref() != Some(node.id.as_str()) || settings.pinned_server_id != server_id;
    settings.pinned_node = Some(node.hostname.clone());
    settings.pinned_node_id = Some(node.id.clone());
    settings.pinned_server_id = server_id;
    Ok(changed)
}

/// The hostname of one node, which placement constraints name; `None` when it cannot be read.
pub async fn node_hostname(docker: &DockerCli, node_id: Option<&str>) -> Option<String> {
    let id = node_id?;
    let inspected = docker.nodes().inspect_all(&[id.to_owned()]).await.ok()?;
    inspected
        .into_iter()
        .next()
        .map(|node| node.description.hostname)
        .filter(|hostname| !hostname.is_empty())
}

pub async fn nodes(docker: &DockerCli, current_id: Option<&str>) -> Result<Vec<SwarmNode>, String> {
    let listed = docker.nodes().list().run_json().await.map_err(|e| failure(&e))?;
    let ids: Vec<String> = listed.into_iter().map(|node| node.id).collect();
    let inspected = docker.nodes().inspect_all(&ids).await.map_err(|e| failure(&e))?;

    let mut nodes: Vec<SwarmNode> = inspected
        .into_iter()
        .map(|node| {
            let manager = node.manager_status.as_ref();
            SwarmNode {
                current: current_id == Some(node.id.as_str()),
                server_status: None,
                role: node.spec.role,
                availability: node.spec.availability.parse().unwrap_or(NodeAvailability::Active),
                status: node.status.state.parse().unwrap_or_default(),
                addr: node.status.addr,
                leader: manager.is_some_and(|m| m.leader),
                reachability: manager.map(|m| m.reachability.clone()).filter(|r| !r.is_empty()),
                engine_version: node.description.engine.engine_version,
                hostname: node.description.hostname,
                labels: node.spec.labels.into_iter().collect(),
                id: node.id,
            }
        })
        .collect();
    nodes.sort_by(|a, b| (a.role != NodeRole::Manager, &a.hostname).cmp(&(b.role != NodeRole::Manager, &b.hostname)));

    Ok(nodes)
}

pub async fn update_node(docker: &DockerCli, node_id: &str, change: NodeChange) -> Result<(), String> {
    let mut update = docker.nodes().update(node_id);
    if let Some(role) = change.role {
        update = update.role(role);
    }
    if let Some(availability) = change.availability {
        update = update.availability(availability);
    }
    for (key, value) in &change.add_labels {
        update = update.label(key, value);
    }
    for key in &change.remove_labels {
        update = update.remove_label(key);
    }
    update.run().await.map(drop).map_err(|e| failure(&e))
}

pub async fn remove_node(docker: &DockerCli, node_id: &str, force: bool) -> Result<(), String> {
    let remove = docker.nodes().remove(node_id);
    let remove = if force { remove.force() } else { remove };
    remove.run().await.map(drop).map_err(|e| failure(&e))
}

/// The panel server that runs `node`, matched by its recorded node id, then by address or hostname.
pub fn registered_server<'a>(servers: &'a [Server], node: &SwarmNode) -> Option<&'a Server> {
    servers
        .iter()
        .find(|server| server.swarm_node_id.as_deref() == Some(node.id.as_str()))
        .or_else(|| {
            servers.iter().find(|server| {
                !node.addr.is_empty()
                    && (server.host == node.addr || server.public_ip.as_deref() == Some(node.addr.as_str()))
                    || server.host == node.hostname
            })
        })
}

/// Whether `node` is `server` listed in a cluster, whatever its state. A machine belongs to one
/// Swarm at a time, so in any cluster other than its target this entry is a leftover: `down`, or
/// still `ready` until that manager's heartbeat expires.
pub fn is_ghost_of(server: &Server, node: &SwarmNode) -> bool {
    registered_server(std::slice::from_ref(server), node).is_some()
}

/// Refreshes the cached `swarm_*` columns from the daemon. A manager controls itself; a worker keeps
/// the manager it joined through. Matching nodes to panel servers happens against `nodes`.
pub async fn sync(server: &mut Server) -> Result<SwarmStatus, String> {
    let docker = docker(server)?;
    let checked = match status(&docker).await {
        Ok(checked) => checked,
        Err(error) => {
            if server.swarm_state.is_some() {
                update!(server {
                    swarm_state: Some("error"),
                    swarm_checked_at: Some(laravel::now()),
                })
                .await
                .map_err(|e| e.to_string())?;
            }
            return Err(error);
        }
    };
    let (state, role, node_id, cluster_id, manager_id) = if checked.active {
        let role = if checked.manager { "manager" } else { "worker" };
        let manager_id = if checked.manager {
            Some(server.id)
        } else {
            server.swarm_manager_server_id.filter(|id| *id != server.id)
        };
        (
            Some(checked.state.clone()),
            Some(role.to_string()),
            checked.node_id.clone(),
            checked.cluster_id.clone().or_else(|| server.swarm_cluster_id.clone()),
            manager_id,
        )
    } else if checked.state.parse() == Ok(LocalNodeState::Inactive) {
        (None, None, None, None, None)
    } else {
        (
            Some(checked.state.clone()),
            server.swarm_role.clone(),
            server.swarm_node_id.clone(),
            server.swarm_cluster_id.clone(),
            server.swarm_manager_server_id,
        )
    };
    update!(server {
        swarm_state: state.as_deref(),
        swarm_role: role.as_deref(),
        swarm_node_id: node_id.as_deref(),
        swarm_cluster_id: cluster_id.as_deref(),
        swarm_manager_server_id: manager_id,
        swarm_checked_at: Some(laravel::now()),
    })
    .await
    .map_err(|error| error.to_string())?;

    Ok(checked)
}

/// Links panel servers to their cluster nodes, by recorded node id and else by shared address, so a
/// node is known as a server (for exec, terminal and backups). A missing or unusable manager pointer
/// is healed. Servers that match no node are left alone.
pub async fn link_members(manager: &Server, nodes: &[SwarmNode]) -> Result<(), String> {
    let Some(cluster_id) = manager.swarm_cluster_id.as_deref() else {
        return Ok(());
    };
    let servers = manager.accessible_peers().await.map_err(|error| error.to_string())?;
    let claimed: Vec<String> = servers
        .iter()
        .filter_map(|server| server.swarm_node_id.clone())
        .collect();
    let usable: Vec<u64> = servers
        .iter()
        .filter(|server| {
            server.swarm_manager()
                && server.swarm_cluster_id.as_deref() == Some(cluster_id)
                && server.status != ServerStatus::Offline
        })
        .map(|server| server.id)
        .collect();
    // A `down` entry may be a node that has since left; it must not pull its server back in.
    let live = || nodes.iter().filter(|node| node.status != NodeState::Down);

    for mut server in servers.into_iter().filter(|server| server.id != manager.id) {
        let by_id = live().find(|node| server.swarm_node_id.as_deref() == Some(node.id.as_str()));
        let Some(node) = by_id.or_else(|| {
            live().find(|node| {
                !claimed.contains(&node.id)
                    && (node.addr == server.host || server.public_ip.as_deref() == Some(node.addr.as_str()))
            })
        }) else {
            continue;
        };
        let role = node.role.to_string();
        let pointer = if node.role == NodeRole::Manager {
            server.id
        } else {
            server
                .swarm_manager_server_id
                .filter(|id| usable.contains(id))
                .unwrap_or(manager.id)
        };
        if server.swarm_node_id.as_deref() == Some(node.id.as_str())
            && server.swarm_cluster_id.as_deref() == Some(cluster_id)
            && server.swarm_role.as_deref() == Some(role.as_str())
            && server.swarm_manager_server_id == Some(pointer)
        {
            continue;
        }
        update!(server {
            swarm_state: Some("active"),
            swarm_role: Some(role.as_str()),
            swarm_node_id: Some(node.id.as_str()),
            swarm_cluster_id: Some(cluster_id),
            swarm_manager_server_id: Some(pointer),
            swarm_checked_at: Some(laravel::now()),
        })
        .await
        .map_err(|error| error.to_string())?;
    }

    Ok(())
}

/// A server's own status with the nodes its manager lists: what `/swarm` shows for one cluster.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SwarmOverview {
    pub status: SwarmStatus,
    pub nodes: Vec<SwarmNode>,
    /// Why the node list is empty although the Swarm is active.
    pub nodes_error: Option<String>,
    pub control_server_id: Option<u64>,
    /// When this was last read successfully; a failed read keeps the older overview and its time.
    #[serde(default)]
    pub read_at: Option<Timestamp>,
    /// Capacity, reservations and running tasks by node id; a node is absent when they were not read.
    #[serde(default)]
    pub workloads: BTreeMap<String, NodeWorkload>,
}

/// Refreshes the server's cached columns and reads its status with the nodes of the cluster it belongs to.
pub async fn overview(server: &mut Server) -> Result<SwarmOverview, String> {
    let status = sync(server).await?;
    let mut nodes_error = None;
    let mut control_server_id = server.swarm_manager_server_id;
    let mut workloads = BTreeMap::new();
    let nodes = if status.active {
        match control(server).await {
            Ok((manager, docker)) => {
                control_server_id = Some(manager.id);
                let current = if status.manager {
                    status.node_id.as_deref()
                } else {
                    None
                };
                let listed = nodes(&docker, current).await.unwrap_or_else(|error| {
                    nodes_error = Some(error);
                    Vec::new()
                });
                workloads = workload::read(&docker, &listed).await;
                listed
            }
            Err(error) => {
                nodes_error = Some(error);
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    if let Err(error) = follow_new_leader(server, &nodes).await {
        tracing::warn!(server = server.id, %error, "swarm followers were not moved to the new leader");
    }

    Ok(SwarmOverview {
        status,
        nodes,
        nodes_error,
        control_server_id,
        read_at: Some(laravel::now().into()),
        workloads,
    })
}
