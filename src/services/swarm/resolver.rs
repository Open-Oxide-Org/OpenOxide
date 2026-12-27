//! Which server runs a cluster's commands: manager ranking, failover and follower pointers.

use super::SwarmNode;
use super::SwarmStatus;
use super::docker;
use super::status;
use crate::models::Server;
use crate::models::ServerStatus;
use crate::models::SwarmSnapshot;
use crate::services::swarm::errors::is_quorum_loss;
use laravel::model::update;
use os::docker::DockerCli;
use os::docker::core::types::NodeRole;
use serde::Serialize;

/// Another online manager of the cluster `server` belongs to, which keeps running after it leaves.
pub async fn surviving_manager(server: &Server) -> Result<Option<(Server, DockerCli)>, String> {
    Ok(cluster_managers(server)
        .await
        .map_err(|error| format!("Could not read the cluster's managers: {error}"))?
        .into_iter()
        .find_map(|other| docker(&other).ok().map(|docker| (other, docker))))
}

/// Where one service's work goes: `control` runs cluster commands, `target` says where tasks run.
#[derive(Clone, Debug)]
pub struct ClusterRoute {
    pub control: Server,
    pub target: PlacementTarget,
}

#[derive(Clone, Debug)]
// One short-lived value per deploy; boxing would only make every caller unbox it.
#[allow(clippy::large_enum_variant)]
pub enum PlacementTarget {
    /// Pinned to one node: builds, data and the `node.id` constraint belong to `server`.
    Node { server: Server, node_id: String },
    /// Wherever the scheduler puts it.
    Anywhere,
}

impl PlacementTarget {
    /// Pins to `server`'s own node, whatever its role.
    pub fn node(server: &Server) -> Result<Self, String> {
        let node_id = server.swarm_node_id.clone().ok_or_else(|| {
            format!(
                "{} has no recorded Swarm node id. Sync its cluster and try again.",
                server.name
            )
        })?;
        Ok(Self::Node {
            server: server.clone(),
            node_id,
        })
    }
}

/// The live manager for `server` and its default target: a worker is pinned to its own node, a
/// manager or a standalone server is not. Callers with an explicit choice replace `target`.
pub async fn resolve(server: &Server) -> Result<ClusterRoute, String> {
    let (control, _) = control(server).await?;
    let target = if server.swarm_role.is_some() && !server.swarm_manager() {
        PlacementTarget::node(server)?
    } else {
        PlacementTarget::Anywhere
    };
    Ok(ClusterRoute { control, target })
}

/// The managers that can answer for one server.
pub struct Managers {
    /// In the order to try them.
    pub candidates: Vec<Server>,
    /// The manager the stored state already names: a manager itself, else the worker's pointer.
    pub recorded: Option<u64>,
    /// How many managers the cluster is known to have, reachable or not.
    pub total: usize,
}

/// A worker tries the last known leader, its recorded manager, then the other online managers; a
/// manager tries itself first. A recorded manager marked offline is tried last.
pub async fn managers_of(server: &Server) -> laravel::Result<Managers> {
    let peers = server.accessible_peers().await?;
    let recorded = if server.swarm_manager() {
        Some(server.id)
    } else {
        server.swarm_manager_server_id.filter(|id| *id != server.id)
    };
    let cluster_id = server.swarm_cluster_id.clone().or_else(|| {
        peers
            .iter()
            .find(|peer| Some(peer.id) == recorded)
            .and_then(|peer| peer.swarm_cluster_id.clone())
    });
    let mut managers: Vec<Server> = peers
        .into_iter()
        .filter(|peer| {
            let same_cluster = match (&cluster_id, &peer.swarm_cluster_id) {
                (Some(ours), Some(theirs)) => ours == theirs,
                _ => Some(peer.id) == recorded,
            };
            peer.swarm_manager() && same_cluster
        })
        .collect();
    let (known, leader) = last_known_managers(&managers).await?;
    let total = known.max(managers.len());

    let rank = |manager: &Server| {
        let is_recorded = Some(manager.id) == recorded;
        let online = manager.status == ServerStatus::Online;
        if is_recorded && server.swarm_manager() {
            Some(0)
        } else if online && leader.is_some() && manager.swarm_node_id == leader {
            Some(1)
        } else if is_recorded {
            Some(if manager.status == ServerStatus::Offline { 4 } else { 2 })
        } else {
            online.then_some(3)
        }
    };
    managers.sort_by_key(|manager| manager.id);
    let mut ranked: Vec<(u8, Server)> = managers
        .into_iter()
        .filter_map(|manager| rank(&manager).map(|rank| (rank, manager)))
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);

    Ok(Managers {
        candidates: ranked.into_iter().map(|(_, manager)| manager).collect(),
        recorded,
        total,
    })
}

/// The manager count and leader node id from the newest stored read of the cluster.
async fn last_known_managers(managers: &[Server]) -> laravel::Result<(usize, Option<String>)> {
    if managers.is_empty() {
        return Ok((0, None));
    }
    let ids: Vec<u64> = managers.iter().map(|manager| manager.id).collect();
    let mut snapshots = SwarmSnapshot::query()
        .filter(SwarmSnapshot::server_id.is_in(ids))
        .get()
        .await?;
    snapshots.sort_by_key(|snapshot| std::cmp::Reverse(snapshot.synced_at));
    let Some(overview) = snapshots
        .iter()
        .filter_map(SwarmSnapshot::overview)
        .find(|overview| !overview.nodes.is_empty())
    else {
        return Ok((0, None));
    };
    let count = overview
        .nodes
        .iter()
        .filter(|node| node.role == NodeRole::Manager)
        .count();
    let leader = overview.nodes.into_iter().find(|node| node.leader).map(|node| node.id);

    Ok((count, leader))
}

/// Why there is no manager to try: all of them are offline, or none is known.
pub fn no_manager_message(server: &Server, total: usize) -> String {
    if total > 0 {
        quorum_message(0, total)
    } else if server.swarm_manager_server_id.is_some_and(|id| id != server.id) {
        "The Swarm manager of this server no longer exists.".to_string()
    } else {
        format!(
            "{} is a Swarm worker and its manager is not a panel server.",
            server.name
        )
    }
}

pub fn quorum_message(reachable: usize, total: usize) -> String {
    format!(
        "Cluster has no quorum: {reachable} of {total} managers reachable. Running apps continue; deploys are blocked."
    )
}

/// A manager that lost quorum still reports itself as one, with the reason in its status.
fn lacks_quorum(status: &SwarmStatus) -> bool {
    status.error.as_deref().is_some_and(is_quorum_loss)
}

/// The docker client of the server that runs cluster commands for `server`, with that server. A
/// worker's commands go to a manager, so nothing here ever reaches `stack deploy` on a worker. A
/// manager that does not answer is skipped for another one of the same cluster, and the stored
/// pointers follow it.
pub async fn control(server: &Server) -> Result<(Server, DockerCli), String> {
    if server.swarm_role.is_none() {
        return Ok((server.clone(), docker(server)?));
    }
    let managers = managers_of(server).await.map_err(|error| error.to_string())?;
    if managers.candidates.is_empty() {
        return Err(no_manager_message(server, managers.total));
    }
    let mut failed = Vec::new();
    let mut without_quorum = 0;
    for candidate in &managers.candidates {
        if let Ok(docker) = docker(candidate)
            && let Ok(status) = status(&docker).await
            && status.manager
        {
            if !lacks_quorum(&status) {
                let recorded_is_dead = !managers.candidates.iter().any(|manager| {
                    Some(manager.id) == managers.recorded
                        && manager.status != ServerStatus::Offline
                        && !failed.contains(&manager.id)
                });
                if recorded_is_dead && let Err(error) = follow(server, managers.recorded, candidate).await {
                    tracing::warn!(server = server.id, %error, "swarm manager pointer was not updated");
                }
                return Ok((candidate.clone(), docker));
            }
            without_quorum += 1;
        }
        failed.push(candidate.id);
    }

    Err(quorum_message(without_quorum, managers.total))
}

/// Records `manager` as the one `server`, and everything that followed `dead`, now goes through.
async fn follow(server: &Server, dead: Option<u64>, manager: &Server) -> laravel::Result<()> {
    if let Some(dead) = dead {
        repoint(dead, manager).await?;
    }
    if !server.swarm_manager() {
        let mut server = server.clone();
        update!(server {
            swarm_manager_server_id: Some(manager.id),
        })
        .await?;
    }
    Ok(())
}

pub(super) async fn is_live_manager(docker: &DockerCli) -> bool {
    status(docker).await.is_ok_and(|status| status.manager)
}

/// The other online managers recorded for `server`'s cluster.
pub(super) async fn cluster_managers(server: &Server) -> laravel::Result<Vec<Server>> {
    let Some(cluster_id) = server.swarm_cluster_id.as_deref() else {
        return Ok(Vec::new());
    };
    Ok(server
        .accessible_peers()
        .await?
        .into_iter()
        .filter(|other| {
            other.id != server.id
                && other.swarm_cluster_id.as_deref() == Some(cluster_id)
                && other.swarm_manager()
                && other.status == ServerStatus::Online
        })
        .collect())
}

/// Hands the servers that ran cluster commands through `server` to another online manager.
pub async fn repoint_followers(server: &Server) -> laravel::Result<()> {
    let Some(manager) = cluster_managers(server).await?.into_iter().next() else {
        return Ok(());
    };
    repoint(server.id, &manager).await
}

async fn repoint(from: u64, manager: &Server) -> laravel::Result<()> {
    let followers = Server::query()
        .filter(Server::swarm_manager_server_id.eq(Some(from)) & Server::id.ne(from))
        .get()
        .await?;
    for mut follower in followers {
        if !manager.shares_access_with(&follower) {
            continue;
        }
        let manager_id = if follower.swarm_manager() {
            follower.id
        } else {
            manager.id
        };
        update!(follower {
            swarm_manager_server_id: Some(manager_id),
        })
        .await?;
    }
    Ok(())
}

/// Moves followers to the cluster's leader when `nodes` names another one than the last stored read.
/// Call before the new read is stored.
pub async fn follow_new_leader(server: &Server, nodes: &[SwarmNode]) -> laravel::Result<()> {
    let Some(cluster_id) = server.swarm_cluster_id.as_deref() else {
        return Ok(());
    };
    let Some(leader_node) = nodes.iter().find(|node| node.leader) else {
        return Ok(());
    };
    let managers: Vec<Server> = server
        .accessible_peers()
        .await?
        .into_iter()
        .filter(|peer| peer.swarm_manager() && peer.swarm_cluster_id.as_deref() == Some(cluster_id))
        .collect();
    let (_, known) = last_known_managers(&managers).await?;
    if known.is_none_or(|known| known == leader_node.id) {
        return Ok(());
    }
    let Some(leader) = managers.iter().find(|manager| {
        manager.swarm_node_id.as_deref() == Some(leader_node.id.as_str()) && manager.status != ServerStatus::Offline
    }) else {
        return Ok(());
    };
    for manager in managers.iter().filter(|manager| manager.id != leader.id) {
        repoint(manager.id, leader).await?;
    }
    Ok(())
}

/// One Swarm cluster and the server that answers for it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SwarmCluster {
    pub cluster_id: Option<String>,
    pub server_id: u64,
    pub server_ids: Vec<u64>,
}

/// Groups Swarm members by cluster so each cluster is read once, through an online manager when there is one.
pub fn clusters(servers: &[Server]) -> Vec<SwarmCluster> {
    let mut groups: Vec<(String, Vec<&Server>)> = Vec::new();
    for server in servers.iter().filter(|server| server.swarm_role.is_some()) {
        let key = server
            .swarm_cluster_id
            .clone()
            .or_else(|| server.swarm_manager_server_id.map(|id| format!("manager-{id}")))
            .unwrap_or_else(|| format!("server-{}", server.id));
        match groups.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, members)) => members.push(server),
            None => groups.push((key, vec![server])),
        }
    }

    groups
        .into_iter()
        .filter_map(|(_, members)| {
            let target = members
                .iter()
                .find(|server| server.swarm_manager() && server.status == ServerStatus::Online)
                .or_else(|| members.iter().find(|server| server.swarm_manager()))
                .or_else(|| members.first())?;
            Some(SwarmCluster {
                cluster_id: target.swarm_cluster_id.clone(),
                server_id: target.id,
                server_ids: members.iter().map(|server| server.id).collect(),
            })
        })
        .collect()
}
