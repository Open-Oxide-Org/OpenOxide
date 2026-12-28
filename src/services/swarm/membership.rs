//! Joining, leaving, promoting, demoting and removing the nodes of a cluster.

use super::NodeChange;
use super::SwarmNode;
use super::SwarmStatus;
use super::address;
use super::docker;
use super::failure;
use super::guards::MoveBlock;
use super::guards::RemoveNodeError;
use super::guards::STALE_NODE_MESSAGE;
use super::guards::drain_node;
use super::guards::is_last_manager_of_others;
use super::guards::is_reachable_manager;
use super::guards::is_stale_raft_error;
use super::guards::move_blocker;
use super::guards::needs_drain_before_leave;
use super::guards::panel_runs_on;
use super::guards::running_tasks;
use super::guards::stateful_message;
use super::guards::stateful_services_on;
use super::guards::unreachable_manager_message;
use super::network::ensure_overlay_networks;
use super::panel::is_panel_host;
use super::panel::is_panel_node;
use super::probe::probe_from;
use super::resolver::cluster_managers;
use super::resolver::control;
use super::resolver::is_live_manager;
use super::resolver::surviving_manager;
use super::status;
use super::sync::is_ghost_of;
use super::sync::nodes;
use super::sync::registered_server;
use super::sync::remove_node;
use super::sync::sync;
use super::sync::update_node;
use crate::models::Server;
use crate::models::ServerStatus;
use crate::services::swarm::errors::LOST_NODE_MESSAGE;
use backon::ExponentialBuilder;
use backon::Retryable;
use laravel::model::update;
use os::docker::DockerCli;
use os::docker::core::types::GOSSIP_PORT;
use os::docker::core::types::MANAGER_PORT;
use os::docker::core::types::NodeAvailability;
use os::docker::core::types::NodeRole;
use os::docker::core::types::NodeState;
use os::docker::core::types::SwarmRole;
use os::docker::core::types::advertise_addr;
use os::docker::core::types::join_target;
use os::network::PortProbe;
use serde::Serialize;
use std::time::Duration;

const PROMOTE_POLLS: u32 = 8;

const PROMOTE_POLL_INTERVAL: Duration = Duration::from_millis(1500);

/// Swarm's `ControlAvailable` needs Docker 20.10 for the node labels and overlay options used here.
const MIN_DOCKER_MAJOR: u32 = 20;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JoinCommands {
    pub worker_token: String,
    pub manager_token: String,
    pub worker_command: String,
    pub manager_command: String,
}

pub async fn init(docker: &DockerCli, advertise: Option<&str>) -> Result<(), String> {
    let mut init = docker.swarm().init().listen_addr(format!("0.0.0.0:{MANAGER_PORT}"));
    if let Some(addr) = advertise {
        init = init.advertise_addr(addr);
    }
    init.run().await.map(drop).map_err(|e| failure(&e))
}

pub async fn leave(docker: &DockerCli, force: bool) -> Result<(), String> {
    let leave = docker.swarm().leave();
    let leave = if force { leave.force() } else { leave };
    leave.run().await.map(drop).map_err(|e| failure(&e))
}

/// Server setup: starts a one-node Swarm when the host is not in one and makes sure the shared
/// network exists. Returns a one-line summary for the setup log.
pub async fn ensure_cluster(server: &Server) -> Result<String, String> {
    let docker = docker(server)?;
    let current = status(&docker).await?;
    let mut notes = Vec::new();
    if !current.active {
        init(&docker, address::address_for(server).await?.as_deref()).await?;
        notes.push("Swarm initialized");
    } else if !current.manager {
        return Ok("Swarm joined as a worker; cluster setup is left to its managers".to_string());
    } else {
        notes.push("Swarm already active");
    }
    if !ensure_overlay_networks(&docker).await?.is_empty() {
        notes.push("overlay networks created");
    }

    let mut synced = server.clone();
    sync(&mut synced).await.ok();

    Ok(notes.join(", "))
}

pub async fn join_commands(docker: &DockerCli, server: &Server) -> Result<JoinCommands, String> {
    let info = status(docker).await?;
    if !info.manager {
        return Err("Join tokens can only be read from a Swarm manager.".to_string());
    }
    let tokens = docker.swarm().join_token();
    let worker_token = tokens.get(SwarmRole::Worker).await.map_err(|e| failure(&e))?;
    let manager_token = tokens.get(SwarmRole::Manager).await.map_err(|e| failure(&e))?;
    let host = info
        .node_addr
        .clone()
        .or_else(|| advertise_addr(&server.host, server.public_ip.as_deref()))
        .unwrap_or_else(|| server.host.clone());
    let target = join_target(&host);

    Ok(JoinCommands {
        worker_command: join_command(&worker_token, &target),
        manager_command: join_command(&manager_token, &target),
        worker_token,
        manager_token,
    })
}

pub async fn rotate_token(docker: &DockerCli, role: SwarmRole) -> Result<(), String> {
    docker
        .swarm()
        .join_token()
        .rotate(role)
        .await
        .map(drop)
        .map_err(|e| failure(&e))
}

/// Removes a node in one step. An online node that is a registered server is demoted when it is a
/// manager and made to leave first; then `node rm --force` drops it from the manager's list.
/// The node the panel is connected to leaves on its own: it dissolves a 1-node Swarm, or steps down
/// in favour of a surviving manager.
pub async fn remove_node_cleanly(manager: &Server, docker: &DockerCli, node_id: &str) -> Result<(), RemoveNodeError> {
    let status = status(docker).await.map_err(RemoveNodeError::Remote)?;
    let listed = nodes(docker, status.node_id.as_deref())
        .await
        .map_err(RemoveNodeError::Remote)?;
    if let Some(node) = listed.iter().find(|node| node.id == node_id) {
        let servers = Server::query()
            .filter(Server::user_id.eq(manager.user_id) | Server::is_local.eq(Some(true)))
            .get()
            .await
            .map_err(|error| RemoveNodeError::Remote(error.to_string()))?;
        if (node.current && is_panel_host(manager)) || is_panel_node(&servers, node) {
            return Err(RemoveNodeError::PanelHost);
        }
        if is_last_manager_of_others(&listed, node) {
            return Err(RemoveNodeError::LastManager);
        }
        if node.current {
            return leave_current(manager, docker, node, listed.len() == 1).await;
        }
        if node.status == NodeState::Ready {
            // A server that has since joined another cluster is not this cluster's member any more.
            let in_this_cluster = |server: &&Server| {
                server.swarm_cluster_id.is_none() || server.swarm_cluster_id == manager.swarm_cluster_id
            };
            if let Some(server) = registered_server(&servers, node).filter(in_this_cluster) {
                leave_member(docker, node, server.clone()).await;
            }
        }
    }
    remove_node(docker, node_id, true)
        .await
        .map_err(RemoveNodeError::Remote)
}

async fn leave_current(
    server: &Server,
    docker: &DockerCli,
    node: &SwarmNode,
    alone: bool,
) -> Result<(), RemoveNodeError> {
    let survivor = if alone {
        None
    } else {
        surviving_manager(server).await.map_err(RemoveNodeError::Remote)?
    };
    if !alone && survivor.is_none() {
        return Err(RemoveNodeError::CurrentNode);
    }
    if let Some((_, survivor)) = &survivor {
        demote_leaving(survivor, &node.id).await;
    }
    leave(docker, true).await.map_err(RemoveNodeError::Remote)?;
    if let Some((_, survivor)) = &survivor {
        forget_left_node(survivor, &node.id).await;
    }
    let _ = clear_swarm_fields(server.clone()).await;
    Ok(())
}

pub async fn clear_swarm_fields(mut server: Server) -> laravel::Result<()> {
    update!(server {
        swarm_state: None::<&str>,
        swarm_role: None::<&str>,
        swarm_node_id: None::<&str>,
        swarm_cluster_id: None::<&str>,
        swarm_manager_server_id: None::<u64>,
        swarm_checked_at: Some(laravel::now()),
    })
    .await?;
    Ok(())
}

/// Best effort: a node that cannot be reached still gets force-removed from the manager's list.
async fn leave_member(manager_docker: &DockerCli, node: &SwarmNode, server: Server) {
    if node.role == NodeRole::Manager {
        let demote = NodeChange {
            role: Some(NodeRole::Worker),
            ..NodeChange::default()
        };
        if update_node(manager_docker, &node.id, demote).await.is_err() {
            return;
        }
    }
    let Ok(member_docker) = docker(&server) else {
        return;
    };
    if leave(&member_docker, true).await.is_ok() {
        let _ = clear_swarm_fields(server).await;
    }
}

/// Demotes a leaving manager so the survivors keep their quorum, before it leaves.
pub async fn demote_leaving(survivor: &DockerCli, node_id: &str) {
    let demote = NodeChange {
        role: Some(NodeRole::Worker),
        ..NodeChange::default()
    };
    if let Err(error) = update_node(survivor, node_id, demote).await {
        tracing::warn!(node_id, %error, "could not demote the leaving manager");
    }
}

/// Drops the node that left from the survivor's list, so it does not stay behind as a `down` ghost.
/// Docker may still report the node as `Ready` for a moment right after `docker swarm leave --force`,
/// during which `docker node rm --force` is refused; retry briefly until it transitions and is removed.
pub async fn forget_left_node(survivor: &DockerCli, node_id: &str) {
    remove_node_eventually(survivor, node_id).await;
}

/// Retries while Docker still refuses, until the removal succeeds or the node is gone from the list.
async fn remove_node_eventually(docker: &DockerCli, node_id: &str) {
    let policy = ExponentialBuilder::default()
        .with_min_delay(Duration::from_millis(250))
        .with_max_delay(Duration::from_secs(1))
        .with_max_times(6);
    let remove = || async {
        let Err(error) = remove_node(docker, node_id, true).await else {
            return Ok(());
        };
        match nodes(docker, None).await {
            Ok(listed) if !listed.iter().any(|node| node.id == node_id) => Ok(()),
            _ => Err(error),
        }
    };
    if let Err(error) = remove.retry(policy).await {
        tracing::warn!(node_id, %error, "the node that left is still listed");
    }
}

pub fn join_command(token: &str, target: &str) -> String {
    format!("docker swarm join --token {token} {target}")
}

/// Inspects `node_id` through the cluster `manager_docker` controls, and drains it when it is safe.
async fn prepare_to_leave(manager_docker: &DockerCli, manager: &str, node_id: &str) -> Result<(), MoveBlock> {
    let status = status(manager_docker).await.map_err(MoveBlock::Remote)?;
    let listed = nodes(manager_docker, status.node_id.as_deref())
        .await
        .map_err(MoveBlock::Remote)?;
    let Some(node) = listed.iter().find(|node| node.id == node_id) else {
        return Ok(());
    };
    let hosts_panel = panel_runs_on(manager_docker, node).await;
    let stateful = stateful_services_on(manager_docker, manager, node_id)
        .await
        .map_err(MoveBlock::Remote)?;
    let running = running_tasks(manager_docker, manager, node_id)
        .await
        .map_err(MoveBlock::Remote)?;
    if let Some(block) = move_blocker(&listed, node_id, hosts_panel, &stateful, running) {
        return Err(block);
    }
    if needs_drain_before_leave(running) {
        drain_node(manager_docker, manager, node_id)
            .await
            .map_err(MoveBlock::DrainFailed)?;
    }
    Ok(())
}

pub(super) async fn restore_active(manager_docker: &DockerCli, node_id: &str) {
    let restore = NodeChange {
        availability: Some(NodeAvailability::Active),
        ..NodeChange::default()
    };
    let _ = update_node(manager_docker, node_id, restore).await;
}

/// Takes `server` out of the cluster it is in, and drops it from that cluster's node list, so a join
/// into another cluster leaves no `down` ghost behind. Nothing is drained or left until the old
/// cluster confirms that no panel, stateful or unmovable service runs on the node; stateless tasks
/// are drained onto the surviving nodes first.
pub async fn leave_for_move(server: &Server, docker: &DockerCli, status: &SwarmStatus) -> Result<(), MoveBlock> {
    let node_id = status.node_id.as_deref();
    let survivor = if status.manager {
        match surviving_manager(server).await.map_err(MoveBlock::Remote)? {
            Some(survivor) => Some(survivor),
            None if status.nodes > 1 => return Err(MoveBlock::LastManager),
            // Alone in its own cluster: this node answers for it.
            None => None,
        }
    } else {
        control(server).await.ok()
    };
    let inspected_on = survivor
        .as_ref()
        .map_or(&server.name, |(manager, _)| &manager.name)
        .clone();
    let survivor = survivor.map(|(_, docker)| docker);
    let inspector = survivor.as_ref().unwrap_or(docker);
    // A worker whose managers are all gone cannot be inspected; it is already orphaned.
    let inspectable = survivor.is_some() || status.manager;
    if let (Some(node_id), true) = (node_id, inspectable) {
        prepare_to_leave(inspector, &inspected_on, node_id).await?;
    }

    if let (Some(survivor), Some(node_id), true) = (&survivor, node_id, status.manager) {
        demote_leaving(survivor, node_id).await;
    }
    if let Err(message) = leave(docker, true).await {
        if let (Some(survivor), Some(node_id)) = (&survivor, node_id) {
            restore_active(survivor, node_id).await;
        }
        return Err(MoveBlock::Remote(message));
    }
    if let (Some(survivor), Some(node_id)) = (&survivor, node_id) {
        forget_left_node(survivor, node_id).await;
    }
    Ok(())
}

/// Best effort: drops `server` from every online manager the user owns outside the cluster it is
/// joining (`target`), and its `down` leftovers inside it, so a server that joined or moved does not linger in the clusters it left, as
/// `Offline` or as a stale `Ready`. Unreachable managers are skipped after a short wait.
pub async fn purge_ghosts(server: &Server, target: &Server) {
    const WAIT: std::time::Duration = std::time::Duration::from_secs(8);
    let managers = Server::query()
        .filter(Server::user_id.eq(server.user_id))
        .get()
        .await
        .unwrap_or_default();
    let in_target = |other: &Server| {
        other.id == target.id
            || (target.swarm_cluster_id.is_some() && other.swarm_cluster_id == target.swarm_cluster_id)
    };
    for manager in managers
        .iter()
        .filter(|other| other.id != server.id && other.swarm_manager() && other.status == ServerStatus::Online)
    {
        let Ok(docker) = docker(manager) else { continue };
        let own_cluster = in_target(manager);
        let _ = tokio::time::timeout(WAIT, async {
            let Ok(listed) = nodes(&docker, None).await else { return };
            // In its own target cluster only a `down` entry is a leftover: a ready one is a live peer.
            let stale =
                |node: &&SwarmNode| is_ghost_of(server, node) && (!own_cluster || node.status == NodeState::Down);
            for node in listed.iter().filter(stale) {
                if is_last_manager_of_others(&listed, node) {
                    continue;
                }
                if node.role == NodeRole::Manager {
                    demote_leaving(&docker, &node.id).await;
                }
                remove_node_eventually(&docker, &node.id).await;
            }
        })
        .await;
    }
}

/// What a forced server removal did to the server's Swarm node.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum MemberRemoval {
    NotMember,
    /// The user chose to leave the node in the cluster.
    Kept,
    Removed,
    Failed {
        reason: String,
    },
}

/// Best effort: has another online manager of the cluster demote and `node rm --force` the node of a
/// server that is being removed without being reachable. Never contacts the server itself.
pub async fn force_remove_member(server: &Server) -> MemberRemoval {
    const WAIT: std::time::Duration = std::time::Duration::from_secs(30);
    if server.swarm_role.is_none() && server.swarm_node_id.is_none() {
        return MemberRemoval::NotMember;
    }
    let removal = tokio::time::timeout(WAIT, remove_through_manager(server))
        .await
        .unwrap_or_else(|_| Err("The Swarm manager did not answer in time.".to_string()));
    match removal {
        Ok(()) => MemberRemoval::Removed,
        Err(reason) => {
            tracing::warn!(server = server.id, %reason, "swarm node was not removed");
            MemberRemoval::Failed { reason }
        }
    }
}

async fn remove_through_manager(server: &Server) -> Result<(), String> {
    let managers = cluster_managers(server)
        .await
        .map_err(|error| format!("Could not read the cluster's managers: {error}"))?;
    for manager in managers {
        let Ok(docker) = docker(&manager) else { continue };
        if !is_live_manager(&docker).await {
            continue;
        }
        let listed = nodes(&docker, None).await?;
        // A recorded node id is exact; only without one is the address or hostname trusted.
        let node = listed.iter().find(|node| match server.swarm_node_id.as_deref() {
            Some(id) => node.id == id,
            None => is_ghost_of(server, node),
        });
        let Some(node) = node else { return Ok(()) };
        if node.role == NodeRole::Manager {
            demote_leaving(&docker, &node.id).await;
        }
        return remove_node(&docker, &node.id, true).await;
    }
    Err("No online manager of this cluster is reachable.".to_string())
}

/// Why a node change did not happen.
#[derive(Debug, PartialEq)]
pub enum NodeChangeError {
    /// The node is gone from the cluster and its server cannot be reached to re-attach it.
    Offline(String),
    /// Services with local data or a pin run here, so the node cannot be drained and re-joined.
    Stateful(String),
    /// The other managers cannot dial the node back, so it cannot be a manager.
    Unreachable(String),
    Remote(String),
}

/// Applies `change` to a node. A role switch the manager refuses because the node is stale in Raft
/// is retried by detaching the registered, reachable server and joining it back with the new role.
pub async fn change_node(
    manager: &Server,
    docker: &DockerCli,
    node_id: &str,
    change: NodeChange,
) -> Result<(), NodeChangeError> {
    let rest = NodeChange {
        role: None,
        availability: change.availability,
        add_labels: change.add_labels.clone(),
        remove_labels: change.remove_labels.clone(),
    };
    let Some(role) = change.role else {
        return update_node(docker, node_id, change)
            .await
            .map_err(NodeChangeError::Remote);
    };
    let first = if role == NodeRole::Manager {
        let target = registered_target(manager, docker, node_id).await;
        match promote_node(manager, docker, node_id, target.as_ref()).await {
            Ok(()) => return apply_rest(docker, node_id, rest).await,
            Err(PromoteError::Unreachable(message)) => return Err(NodeChangeError::Unreachable(message)),
            Err(PromoteError::Remote(message)) => Err(message),
        }
    } else {
        update_node(docker, node_id, change).await
    };
    match first {
        Err(message) if is_stale_raft_error(&message) => {}
        other => return other.map_err(NodeChangeError::Remote),
    }

    let offline = || NodeChangeError::Offline(STALE_NODE_MESSAGE.to_string());
    let status = status(docker).await.map_err(NodeChangeError::Remote)?;
    let listed = nodes(docker, status.node_id.as_deref())
        .await
        .map_err(NodeChangeError::Remote)?;
    let node = listed.iter().find(|node| node.id == node_id).ok_or_else(offline)?;
    let servers = Server::query()
        .filter(Server::user_id.eq(manager.user_id))
        .get()
        .await
        .map_err(|error| NodeChangeError::Remote(error.to_string()))?;
    let target = registered_server(&servers, node)
        .filter(|server| server.id != manager.id)
        .ok_or_else(offline)?
        .clone();
    let target_docker = self::docker(&target).map_err(|_| offline())?;
    if status_of(&target_docker).await.is_none() {
        return Err(offline());
    }

    reattach(manager, docker, target, node_id, role, rest).await
}

async fn apply_rest(docker: &DockerCli, node_id: &str, rest: NodeChange) -> Result<(), NodeChangeError> {
    let has_rest = rest.availability.is_some() || !rest.add_labels.is_empty() || !rest.remove_labels.is_empty();
    if !has_rest {
        return Ok(());
    }
    update_node(docker, node_id, rest)
        .await
        .map_err(NodeChangeError::Remote)
}

/// Why a node was not made a manager.
#[derive(Debug, PartialEq, Eq)]
pub enum PromoteError {
    /// The other managers cannot dial it back, so Raft would lose quorum.
    Unreachable(String),
    Remote(String),
}

/// Makes `node_id` a manager through the live manager `docker`, but only when the other managers
/// can dial it back: a manager nobody can reach would break the cluster's Raft quorum. The node is
/// probed first, and watched after the promotion; if it never turns reachable it goes back to worker.
pub async fn promote_node(
    manager: &Server,
    docker: &DockerCli,
    node_id: &str,
    target: Option<&Server>,
) -> Result<(), PromoteError> {
    let status = status(docker).await.map_err(PromoteError::Remote)?;
    let listed = nodes(docker, status.node_id.as_deref())
        .await
        .map_err(PromoteError::Remote)?;
    let Some(node) = listed.iter().find(|node| node.id == node_id) else {
        return Err(PromoteError::Remote(LOST_NODE_MESSAGE.to_string()));
    };
    if !node.addr.is_empty() && probe_from(manager, &node.addr, GOSSIP_PORT).await == PortProbe::Closed {
        return Err(PromoteError::Unreachable(unreachable_manager_message(
            &node.hostname,
            &node.addr,
        )));
    }

    let promote = NodeChange {
        role: Some(NodeRole::Manager),
        ..NodeChange::default()
    };
    update_node(docker, node_id, promote)
        .await
        .map_err(PromoteError::Remote)?;
    for _ in 0..PROMOTE_POLLS {
        tokio::time::sleep(PROMOTE_POLL_INTERVAL).await;
        let Ok(listed) = nodes(docker, status.node_id.as_deref()).await else {
            continue;
        };
        if listed
            .iter()
            .any(|node| node.id == node_id && node.role == NodeRole::Manager && is_reachable_manager(node))
        {
            return Ok(());
        }
    }
    let message = unreachable_manager_message(&node.hostname, &node.addr);
    revert_to_worker(manager, docker, node_id, target).await;
    Err(PromoteError::Unreachable(message))
}

/// A node that was promoted but never became reachable is not a Raft member, so a plain demotion is
/// refused. Drop it from the cluster, make its server leave, and join it again as a worker.
async fn revert_to_worker(manager: &Server, docker: &DockerCli, node_id: &str, target: Option<&Server>) {
    demote_leaving(docker, node_id).await;
    if let Err(error) = remove_node(docker, node_id, true).await {
        tracing::warn!(node_id, %error, "rollback: could not remove the unreachable node");
    }
    let Some(target) = target else {
        return;
    };
    match self::docker(target) {
        Ok(target_docker) => {
            if let Err(error) = leave(&target_docker, true).await {
                tracing::warn!(server = target.id, %error, "rollback: the node could not leave the swarm");
            }
        }
        Err(error) => tracing::warn!(server = target.id, %error, "rollback: the node could not be reached to leave"),
    }
    if let Err(error) = join_as_worker(target, manager).await {
        tracing::warn!(
            server = target.id,
            ?error,
            "rollback: the node could not re-join as a worker"
        );
    }
}

/// The panel server that runs `node_id`, other than the manager itself.
async fn registered_target(manager: &Server, docker: &DockerCli, node_id: &str) -> Option<Server> {
    let status = status(docker).await.ok()?;
    let listed = nodes(docker, status.node_id.as_deref()).await.ok()?;
    let node = listed.iter().find(|node| node.id == node_id)?;
    let servers = Server::query()
        .filter(Server::user_id.eq(manager.user_id))
        .get()
        .await
        .ok()?;
    registered_server(&servers, node)
        .filter(|server| server.id != manager.id)
        .cloned()
}

async fn status_of(docker: &DockerCli) -> Option<SwarmStatus> {
    status(docker).await.ok()
}

/// `swarm leave --force` on the target, `node rm --force` on the live manager, then a join back
/// with `role`; the cached `swarm_*` columns follow.
async fn reattach(
    manager: &Server,
    manager_docker: &DockerCli,
    mut target: Server,
    node_id: &str,
    role: NodeRole,
    rest: NodeChange,
) -> Result<(), NodeChangeError> {
    let target_docker = docker(&target).map_err(NodeChangeError::Remote)?;
    let stateful = stateful_services_on(manager_docker, &manager.name, node_id)
        .await
        .map_err(NodeChangeError::Remote)?;
    if !stateful.is_empty() {
        return Err(NodeChangeError::Stateful(stateful_message(&stateful)));
    }
    // `leave --force` kills the node's tasks mid-request; let them reschedule first.
    drain_node(manager_docker, &manager.name, node_id)
        .await
        .map_err(NodeChangeError::Remote)?;
    leave(&target_docker, true).await.map_err(NodeChangeError::Remote)?;
    // The node may already be gone from the list once the target has left.
    let _ = remove_node(manager_docker, node_id, true).await;

    let swarm_role = match role {
        NodeRole::Manager => SwarmRole::Manager,
        NodeRole::Worker => SwarmRole::Worker,
    };
    let joined = join(&target, manager, swarm_role).await.map_err(|error| match error {
        JoinError::Rejected(message) | JoinError::Remote(message) => NodeChangeError::Remote(message),
    })?;

    let manager_id = match joined.role {
        SwarmRole::Manager => target.id,
        SwarmRole::Worker => manager.id,
    };
    let cluster_id = manager.swarm_cluster_id.clone();
    update!(target {
        swarm_cluster_id: cluster_id.as_deref(),
        swarm_manager_server_id: Some(manager_id),
    })
    .await
    .map_err(|error| NodeChangeError::Remote(error.to_string()))?;
    sync(&mut target).await.map_err(NodeChangeError::Remote)?;
    if joined.role != swarm_role {
        return Err(NodeChangeError::Unreachable(joined.warnings.join(" ")));
    }

    let has_rest = rest.availability.is_some() || !rest.add_labels.is_empty() || !rest.remove_labels.is_empty();
    if let (true, Some(new_id)) = (has_rest, target.swarm_node_id.as_deref()) {
        update_node(manager_docker, new_id, rest)
            .await
            .map_err(NodeChangeError::Remote)?;
    }

    Ok(())
}

/// What a join would need that cannot be fixed afterwards: a manager that answers, a daemon new
/// enough for the overlay options, and an address other nodes can reach. Returns warnings for
/// checks that could not run.
pub async fn preflight(target: &Server, manager_addr: &str) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();
    let target_docker = docker(target)?;
    let version = target_docker
        .system()
        .version()
        .await
        .map_err(|error| failure(&error))?
        .server
        .version;
    let major = version.split('.').next().and_then(|part| part.parse::<u32>().ok());
    if major.is_none_or(|major| major < MIN_DOCKER_MAJOR) {
        return Err(format!(
            "{} runs Docker {version}; Swarm needs {MIN_DOCKER_MAJOR}.10 or newer.",
            target.name
        ));
    }
    if advertise_addr(&target.host, target.public_ip.as_deref()).is_none() {
        warnings.push(format!(
            "{} has no routable address on record; Docker will pick one and may choose an unreachable interface.",
            target.name
        ));
    }

    match probe_from(target, manager_addr, MANAGER_PORT).await {
        PortProbe::Open => {}
        PortProbe::Closed => {
            return Err(format!(
                "{} cannot reach {manager_addr}:{MANAGER_PORT}. Open 2377/tcp, 7946/tcp+udp and 4789/udp between the nodes.",
                target.name
            ));
        }
        // Say so rather than block the join.
        PortProbe::Unknown(reason) => warnings.push(format!(
            "Could not check that {} can reach {manager_addr}:{MANAGER_PORT}: {reason}",
            target.name
        )),
    }

    Ok(warnings)
}

/// Why a join did not happen: the input or network was wrong, or the daemon refused.
#[derive(Debug, PartialEq)]
pub enum JoinError {
    Rejected(String),
    Remote(String),
}

/// What a join ended as. A server asked to be a manager that the others cannot dial back stays a
/// worker, with a warning that says why.
#[derive(Debug, PartialEq)]
pub struct Joined {
    pub role: SwarmRole,
    pub warnings: Vec<String>,
}

/// Joins `target` to the cluster `manager` controls. It always joins as a worker, which only needs
/// the target to dial out, then promotes it when `role` is manager and the managers can reach it.
pub async fn join(target: &Server, manager: &Server, role: SwarmRole) -> Result<Joined, JoinError> {
    let mut warnings = join_as_worker(target, manager).await?;
    if role == SwarmRole::Worker {
        return Ok(Joined { role, warnings });
    }
    let manager_docker = docker(manager).map_err(JoinError::Rejected)?;
    let target_docker = docker(target).map_err(JoinError::Rejected)?;
    let node_id = status(&target_docker).await.ok().and_then(|status| status.node_id);
    let Some(node_id) = node_id else {
        warnings.push(format!(
            "{} joined as a worker; its node id was not reported.",
            target.name
        ));
        return Ok(Joined {
            role: SwarmRole::Worker,
            warnings,
        });
    };
    match promote_node(manager, &manager_docker, &node_id, Some(target)).await {
        Ok(()) => Ok(Joined { role, warnings }),
        Err(PromoteError::Unreachable(message)) => {
            warnings.push(format!("Joined as a worker. {message}"));
            Ok(Joined {
                role: SwarmRole::Worker,
                warnings,
            })
        }
        Err(PromoteError::Remote(message)) => Err(JoinError::Remote(message)),
    }
}

/// The join itself: a worker only needs to dial the manager, so it works from behind NAT.
async fn join_as_worker(target: &Server, manager: &Server) -> Result<Vec<String>, JoinError> {
    let manager_docker = docker(manager).map_err(JoinError::Rejected)?;
    let info = status(&manager_docker).await.map_err(JoinError::Remote)?;
    if !info.manager {
        return Err(JoinError::Rejected(format!("{} is not a Swarm manager.", manager.name)));
    }
    let tokens = manager_docker.swarm().join_token();
    let token = tokens
        .get(SwarmRole::Worker)
        .await
        .map_err(|error| JoinError::Remote(failure(&error)))?;
    let manager_addr = info
        .node_addr
        .clone()
        .or_else(|| advertise_addr(&manager.host, manager.public_ip.as_deref()))
        .unwrap_or_else(|| manager.host.clone());
    // The cluster decides the kind of address; mixing them leaves nodes that cannot reach each other.
    let advertise = address::join_address(target, manager, &manager_addr)
        .await
        .map_err(JoinError::Rejected)?;

    let warnings = preflight(target, &manager_addr).await.map_err(JoinError::Rejected)?;
    let target_docker = docker(target).map_err(JoinError::Rejected)?;
    let mut join = target_docker
        .swarm()
        .join()
        .token(&token)
        .listen_addr(format!("0.0.0.0:{MANAGER_PORT}"))
        .remote(join_target(&manager_addr));
    if let Some(addr) = &advertise.address {
        join = join.advertise_addr(addr);
    }
    // The token is a credential, so a failure message must not repeat it.
    join.run()
        .await
        .map(drop)
        .map_err(|error| JoinError::Remote(failure(&error).replace(&token, "[token]")))?;
    address::remember(target.id, advertise.source)
        .await
        .map_err(|error| JoinError::Remote(error.to_string()))?;

    Ok(warnings)
}
