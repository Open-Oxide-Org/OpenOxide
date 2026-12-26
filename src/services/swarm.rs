//! Docker Swarm on a managed server: cluster status, bootstrap and node management.
//!
//! Every operation goes through the typed `os` docker builders over the server's transport, so a
//! host reached by gRPC or SSH behaves the same. A server that is not in a Swarm stays a plain
//! standalone Docker host; nothing here is required for it to deploy.

use crate::services::deploy::swarm::SwarmSettings;
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Duration;

use laravel::model::update;
use laravel::time::Timestamp;
use os::OsCli;
use os::docker::core::types::{NodeAvailability, NodeRole, SwarmRole};
use os::docker::{DockerCli, NetworkDriver};
use os::exec::ExecError;
use serde::{Deserialize, Serialize};

use crate::models::{Server, ServerStatus, SwarmSnapshot};
use crate::services::agent::types::{SWARM_INTERNAL_NETWORK, SWARM_NETWORK};
use crate::services::server_executor::ServerExecutor;
use crate::services::swarm_workload::{self, NodeWorkload};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const MANAGER_PORT: u16 = 2377;
/// Swarm's gossip port; every node listens on it, so a joined node can be probed before it is made a manager.
const GOSSIP_PORT: u16 = 7946;
const PROMOTE_POLLS: u32 = 8;
const PROMOTE_POLL_INTERVAL: Duration = Duration::from_millis(1500);
/// Swarm's `ControlAvailable` needs Docker 20.10 for the node labels and overlay options used here.
const MIN_DOCKER_MAJOR: u32 = 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SwarmStatus {
    /// `active`, `inactive`, `pending`, `error` or `locked`, as the daemon reports it.
    pub state: String,
    pub active: bool,
    /// Whether this node can run cluster commands, that is, it is a manager.
    pub manager: bool,
    pub node_id: Option<String>,
    pub node_addr: Option<String>,
    pub nodes: u32,
    pub managers: u32,
    pub cluster_id: Option<String>,
    pub error: Option<String>,
}

/// A node's reachability as the swarm manager reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeState {
    Ready,
    Down,
    Disconnected,
    #[default]
    Unknown,
}

impl NodeState {
    fn from_docker(state: &str) -> Self {
        match state {
            "ready" => Self::Ready,
            "down" => Self::Down,
            "disconnected" => Self::Disconnected,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SwarmNode {
    pub id: String,
    pub hostname: String,
    pub role: NodeRole,
    pub availability: NodeAvailability,
    pub status: NodeState,
    pub addr: String,
    pub leader: bool,
    pub reachability: Option<String>,
    pub engine_version: String,
    pub labels: BTreeMap<String, String>,
    /// Whether this is the node the panel is talking to.
    pub current: bool,
    /// The linked panel server's status, filled in when the snapshot is served and never stored.
    #[serde(default)]
    pub server_status: Option<ServerStatus>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JoinCommands {
    pub worker_token: String,
    pub manager_token: String,
    pub worker_command: String,
    pub manager_command: String,
}

pub fn docker(server: &Server) -> Result<DockerCli, String> {
    Ok(ServerExecutor::new(server)?.docker(COMMAND_TIMEOUT))
}

pub async fn status(docker: &DockerCli) -> Result<SwarmStatus, String> {
    let info = docker.swarm().inspect().await.map_err(|e| e.to_string())?;
    let state = if info.local_node_state.is_empty() {
        "inactive".to_string()
    } else {
        info.local_node_state.clone()
    };
    let non_empty = |value: &str| (!value.is_empty()).then(|| value.to_string());

    Ok(SwarmStatus {
        active: state == "active",
        manager: info.control_available,
        node_id: non_empty(&info.node_id),
        node_addr: non_empty(&info.node_addr),
        nodes: info.nodes,
        managers: info.managers,
        cluster_id: info.cluster.as_ref().and_then(|cluster| non_empty(&cluster.id)),
        error: non_empty(&info.error),
        state,
    })
}

/// The address other nodes should reach this one on: a literal IP in the server's host, else its
/// stored public IP. `None` lets Docker pick, which only fails on hosts with several addresses.
pub fn advertise_addr(host: &str, public_ip: Option<&str>) -> Option<String> {
    let usable = |value: &str| {
        value
            .trim()
            .parse::<IpAddr>()
            .ok()
            .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
            .map(|ip| ip.to_string())
    };
    usable(host).or_else(|| public_ip.and_then(usable))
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

/// Creates the two overlay networks Swarm workloads use, or verifies the ones that exist: a network
/// of that name that is not a Swarm-scoped overlay is an error, never replaced. The legacy
/// `openoxide` bridge is not touched. Outside a manager nothing changes. Resolves to what was created.
pub async fn ensure_overlay_networks(docker: &DockerCli) -> Result<Vec<&'static str>, String> {
    if !status(docker).await?.manager {
        return Ok(Vec::new());
    }
    let mut created = Vec::new();
    for (name, attachable) in [(SWARM_NETWORK, true), (SWARM_INTERNAL_NETWORK, false)] {
        if ensure_overlay(docker, name, attachable).await? {
            created.push(name);
        }
    }
    Ok(created)
}

async fn ensure_overlay(docker: &DockerCli, name: &str, attachable: bool) -> Result<bool, String> {
    let networks = docker.networks();
    match networks.inspect(name).await {
        Ok(existing) => return verify_overlay(name, &existing.driver, &existing.scope).map(|()| false),
        Err(ExecError::CommandFailed { .. }) => {}
        Err(error) => return Err(failure(&error)),
    }
    let create = networks.create(name).driver(NetworkDriver::Overlay);
    let create = if attachable {
        create.attachable()
    } else {
        create.opt("encrypted", "true")
    };
    match create.run().await {
        Ok(_) => Ok(true),
        // A concurrent setup created it between the inspect and the create.
        Err(ExecError::CommandFailed { stderr, .. }) if stderr.contains("already exists") => Ok(false),
        Err(error) => Err(failure(&error)),
    }
}

pub fn verify_overlay(name: &str, driver: &str, scope: &str) -> Result<(), String> {
    if driver == "overlay" && scope == "swarm" {
        return Ok(());
    }
    Err(format!(
        "Network {name} already exists as a {scope} {driver} network, not a Swarm overlay. Remove or rename it, then try again."
    ))
}

/// Server setup: starts a one-node Swarm when the host is not in one and makes sure the shared
/// network exists. Returns a one-line summary for the setup log.
pub async fn ensure_cluster(server: &Server) -> Result<String, String> {
    let docker = docker(server)?;
    let current = status(&docker).await?;
    let mut notes = Vec::new();
    if !current.active {
        init(
            &docker,
            advertise_addr(&server.host, server.public_ip.as_deref()).as_deref(),
        )
        .await?;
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
                status: NodeState::from_docker(&node.status.state),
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

/// A change to one node. Labels are applied with the role and availability in one `node update`.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct NodeChange {
    pub role: Option<NodeRole>,
    pub availability: Option<NodeAvailability>,
    pub add_labels: Vec<(String, String)>,
    pub remove_labels: Vec<String>,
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

/// Why a node could not be removed.
#[derive(Debug, PartialEq)]
pub enum RemoveNodeError {
    LastManager,
    /// The node is the one the panel talks to; it can only leave the Swarm itself.
    CurrentNode,
    /// The node is the machine the panel runs on.
    PanelHost,
    Remote(String),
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

pub const PANEL_HOST_LEAVE_REFUSED: &str = "Cannot leave Docker Swarm on the panel host (localhost). The panel runs on this machine, so leaving could destroy its own Swarm and lock you out.";

pub fn is_panel_host(server: &Server) -> bool {
    server.is_local == Some(true)
}

/// Whether `node` is the panel's machine. A `down` entry that only matches by address is a leftover
/// from an earlier membership, so it can still be cleared.
pub fn is_panel_node(servers: &[Server], node: &SwarmNode) -> bool {
    servers
        .iter()
        .any(|server| is_panel_host(server) && server.swarm_node_id.as_deref() == Some(node.id.as_str()))
        || (node.status != NodeState::Down && registered_server(servers, node).is_some_and(is_panel_host))
}

/// Whether `node` is the only manager while workers still depend on it.
pub fn is_last_manager_of_others(listed: &[SwarmNode], node: &SwarmNode) -> bool {
    node.role == NodeRole::Manager
        && listed.iter().filter(|n| n.role == NodeRole::Manager).count() <= 1
        && listed.len() > 1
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
    let survivor = if alone { None } else { surviving_manager(server).await };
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

/// Another online manager of the cluster `server` belongs to, which keeps running after it leaves.
pub async fn surviving_manager(server: &Server) -> Option<(Server, DockerCli)> {
    cluster_managers(server)
        .await
        .into_iter()
        .find_map(|other| docker(&other).ok().map(|docker| (other, docker)))
}

/// Demotes a leaving manager so the survivors keep their quorum, before it leaves.
pub async fn demote_leaving(survivor: &DockerCli, node_id: &str) {
    let demote = NodeChange {
        role: Some(NodeRole::Worker),
        ..NodeChange::default()
    };
    let _ = update_node(survivor, node_id, demote).await;
}

/// Drops the node that left from the survivor's list, so it does not stay behind as a `down` ghost.
/// Docker may still report the node as `Ready` for a moment right after `docker swarm leave --force`,
/// during which `docker node rm --force` is refused; retry briefly until it transitions and is removed.
pub async fn forget_left_node(survivor: &DockerCli, node_id: &str) {
    remove_node_eventually(survivor, node_id).await;
}

async fn remove_node_eventually(docker: &DockerCli, node_id: &str) {
    const DELAYS_MS: [u64; 6] = [250, 500, 750, 1000, 1000, 1000];
    if remove_node(docker, node_id, true).await.is_ok() {
        return;
    }
    for delay in DELAYS_MS {
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        if remove_node(docker, node_id, true).await.is_ok() {
            return;
        }
        if let Ok(listed) = nodes(docker, None).await
            && !listed.iter().any(|node| node.id == node_id)
        {
            return;
        }
    }
}

pub fn join_target(host: &str) -> String {
    // `node_addr` is a bare address; IPv6 needs brackets before the port.
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{MANAGER_PORT}")
    } else {
        format!("{host}:{MANAGER_PORT}")
    }
}

pub fn join_command(token: &str, target: &str) -> String {
    format!("docker swarm join --token {token} {target}")
}

fn failure(error: &ExecError) -> String {
    tracing::warn!(%error, "swarm command failed");
    match error {
        ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => friendly_error(stderr.trim()),
        other => friendly_error(&other.to_string()),
    }
}

/// Whether the host agent's policy refused the command, meaning the agent is older than the panel.
/// gRPC reports that as an agent error, the mailbox as a failed command.
pub fn agent_refused(error: &ExecError) -> bool {
    let message = match error {
        ExecError::Agent(message) => message,
        ExecError::CommandFailed { stderr, .. } => stderr,
        _ => return false,
    }
    .trim();
    message.ends_with("is not allow-listed") || (message.contains(" flag `") && message.ends_with("is not allowed"))
}

pub fn update_agent_message(server: &str) -> String {
    format!("Update the agent on {server}. It is too old to run this Swarm command.")
}

/// [`failure`] for a command that older agents refuse.
fn refusable_failure(error: &ExecError, server: &str) -> String {
    if agent_refused(error) {
        update_agent_message(server)
    } else {
        failure(error)
    }
}

/// Whether a failed read says this manager can no longer be asked, so another one might answer.
pub fn manager_unreachable(error: &ExecError) -> bool {
    if agent_refused(error) {
        return false;
    }
    match error {
        ExecError::Agent(_)
        | ExecError::Ssh(_)
        | ExecError::ChannelOpen(_)
        | ExecError::Io(_)
        | ExecError::IoCommand { .. }
        | ExecError::Timeout { .. } => true,
        ExecError::CommandFailed { stderr, .. } => {
            let stderr = stderr.to_lowercase();
            [
                "cannot connect to the docker daemon",
                "not a swarm manager",
                "does not have a leader",
                "quorum",
                "code = unavailable",
                "code = deadline",
            ]
            .iter()
            .any(|needle| stderr.contains(needle))
        }
        _ => false,
    }
}

const NAT_NEEDLES: [&str; 3] = [
    "prospective new cluster member",
    "advertised address",
    "can't initialize raft node",
];
const BEHIND_NAT_MESSAGE: &str = "The other managers cannot dial this server back (it is behind NAT or a firewall), which a manager needs. Make it a worker, or forward 2377/tcp, 7946/tcp+udp and 4789/udp to it.";

/// Plain-English, actionable wording for the Docker Swarm errors people hit most; anything else
/// passes through unchanged.
pub fn friendly_error(stderr: &str) -> String {
    let lower = stderr.to_lowercase();
    let known = [
        (&NAT_NEEDLES[..], BEHIND_NAT_MESSAGE),
        (
            &["connection refused", "no route to host", "i/o timeout"][..],
            "Could not reach the other server. Check that it is online and that ports 2377/tcp, 7946/tcp+udp and 4789/udp are open between the nodes.",
        ),
        (
            &["quorum", "no leader elected", "rpc error: code = deadline"][..],
            "The cluster has lost quorum, so it cannot change. Bring the other managers back online, or leave the Swarm on the remaining node and start a new one.",
        ),
        (
            &["already part of a swarm", "this node is already"][..],
            "This server is already part of a Swarm. Leave it first, then try again.",
        ),
        (&["raft memberlist"][..], LOST_NODE_MESSAGE),
        (
            &["not down", "must be down"][..],
            "That node is still connected. Wait for it to go offline, or have it leave the Swarm first.",
        ),
    ];
    known
        .iter()
        .find(|(needles, _)| needles.iter().any(|needle| lower.contains(needle)))
        .map_or_else(|| stderr.to_string(), |(_, message)| (*message).to_string())
}

/// Whether a server holds nothing worth keeping in its Swarm: not in one, or a manager alone in it
/// with no stacks, so a join can replace it.
pub async fn is_replaceable(docker: &DockerCli, status: &SwarmStatus) -> Result<bool, String> {
    if !status.active {
        return Ok(true);
    }
    if !status.manager || status.nodes > 1 {
        return Ok(false);
    }
    Ok(stack_count(docker).await? == 0)
}

/// Why a server cannot be taken out of its cluster to move to another one. Checked before anything
/// is drained or left, so no data or service is lost.
#[derive(Debug, PartialEq, Eq)]
pub enum MoveBlock {
    /// The only manager of a cluster that still has other nodes.
    LastManager,
    /// The panel's own service runs here.
    HostsPanel,
    /// Services with node-local data or a pin run here.
    Stateful(Vec<String>),
    /// Tasks run here and no other active node could take them over.
    NowhereToReschedule,
    /// The node was drained but its tasks did not move away in time.
    DrainFailed(String),
    Remote(String),
}

impl MoveBlock {
    pub fn code(&self) -> &'static str {
        match self {
            Self::LastManager => "swarm_active",
            Self::HostsPanel => "hosts_panel",
            Self::Stateful(_) => "stateful_services",
            Self::NowhereToReschedule => "no_reschedule_target",
            Self::DrainFailed(_) => "drain_failed",
            Self::Remote(_) => "remote_failed",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::LastManager => "This server is the last manager of a cluster that still has other nodes. Promote another manager or remove those nodes before moving it.".to_string(),
            Self::HostsPanel => "The OpenOxide panel runs on this server. Move the panel to another node before moving this server to a different cluster.".to_string(),
            Self::Stateful(services) => stateful_message(services),
            Self::NowhereToReschedule => "Services are running on this server and no other node in its cluster can take them over, so moving it would stop them. Remove the stack or add another node first.".to_string(),
            Self::DrainFailed(message) | Self::Remote(message) => message.clone(),
        }
    }
}

/// The pure part of the move guard: `None` when `node_id` can leave without losing data or services.
pub fn move_blocker(
    listed: &[SwarmNode],
    node_id: &str,
    hosts_panel: bool,
    stateful: &[String],
    running_tasks: usize,
) -> Option<MoveBlock> {
    if hosts_panel {
        return Some(MoveBlock::HostsPanel);
    }
    if !stateful.is_empty() {
        return Some(MoveBlock::Stateful(stateful.to_vec()));
    }
    let has_target = listed.iter().any(|node| {
        node.id != node_id && node.status == NodeState::Ready && node.availability == NodeAvailability::Active
    });
    (needs_drain_before_leave(running_tasks) && !has_target).then_some(MoveBlock::NowhereToReschedule)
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

async fn restore_active(manager_docker: &DockerCli, node_id: &str) {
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
        match surviving_manager(server).await {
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

/// Whether `node` is `server` listed in a cluster, whatever its state. A machine belongs to one
/// Swarm at a time, so in any cluster other than its target this entry is a leftover: `down`, or
/// still `ready` until that manager's heartbeat expires.
pub fn is_ghost_of(server: &Server, node: &SwarmNode) -> bool {
    registered_server(std::slice::from_ref(server), node).is_some()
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
    status.error.as_deref().is_some_and(|error| {
        let error = error.to_lowercase();
        ["quorum", "does not have a leader", "no leader", "code = deadline"]
            .iter()
            .any(|needle| error.contains(needle))
    })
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

async fn is_live_manager(docker: &DockerCli) -> bool {
    status(docker).await.is_ok_and(|status| status.manager)
}

/// The other online managers recorded for `server`'s cluster.
async fn cluster_managers(server: &Server) -> Vec<Server> {
    let Some(cluster_id) = server.swarm_cluster_id.as_deref() else {
        return Vec::new();
    };
    server
        .accessible_peers()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|other| {
            other.id != server.id
                && other.swarm_cluster_id.as_deref() == Some(cluster_id)
                && other.swarm_manager()
                && other.status == ServerStatus::Online
        })
        .collect()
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
    for manager in cluster_managers(server).await {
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

/// Hands the servers that ran cluster commands through `server` to another online manager.
pub async fn repoint_followers(server: &Server) -> laravel::Result<()> {
    let Some(manager) = cluster_managers(server).await.into_iter().next() else {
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

/// Shown when a node's role cannot change because the cluster lost track of it and the server
/// behind it cannot be reached either.
pub const STALE_NODE_MESSAGE: &str = "The cluster no longer tracks this node and its server is offline, so its role cannot change. Bring the server online and try again.";

/// What the daemon's "can't find manager in raft memberlist" reads as.
const LOST_NODE_MESSAGE: &str =
    "The cluster has lost track of this node. Bring its server online so it can be re-attached, then try again.";

/// Whether the daemon refused a role change because the node is missing from the Raft membership.
pub fn is_stale_raft_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("raft memberlist") || message == LOST_NODE_MESSAGE
}

/// Why a manager must not be demoted right now.
#[derive(Debug, PartialEq, Eq)]
pub enum DemoteBlock {
    /// No other manager answers, so the demotion would break the Raft quorum.
    NoReachableManager,
    /// The panel's own task runs on this node and needs `node.role == manager`.
    HostsPanel,
}

impl DemoteBlock {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoReachableManager => "no_reachable_manager",
            Self::HostsPanel => "hosts_panel",
        }
    }

    pub fn message(&self) -> &'static str {
        match self {
            Self::NoReachableManager => {
                "No other manager is reachable, so demoting this one would break the cluster's quorum. Bring another manager online (or promote a ready node) first."
            }
            Self::HostsPanel => {
                "The panel itself runs on this node and must stay on a manager. Move the panel to another manager before demoting it."
            }
        }
    }
}

/// Whether a manager answers: ready, and its Raft member reports `reachable`.
pub fn is_reachable_manager(node: &SwarmNode) -> bool {
    node.role == NodeRole::Manager
        && node.status == NodeState::Ready
        && node.reachability.as_deref() == Some("reachable")
}

/// The pure part of the demotion guard. `None` means the manager can step down without taking a
/// service or the quorum with it.
pub fn demote_blocker(listed: &[SwarmNode], target: &SwarmNode, hosts_panel: bool) -> Option<DemoteBlock> {
    if target.role != NodeRole::Manager {
        return None;
    }
    if !listed
        .iter()
        .any(|node| node.id != target.id && is_reachable_manager(node))
    {
        return Some(DemoteBlock::NoReachableManager);
    }
    hosts_panel.then_some(DemoteBlock::HostsPanel)
}

/// Whether a running task of the panel service sits on `target`.
async fn panel_runs_on(docker: &DockerCli, target: &SwarmNode) -> bool {
    use crate::services::swarm_stacks::PANEL_SERVICE;
    use os::docker::query::filter::{TaskDesiredState, TaskFilter};

    let tasks = docker
        .services()
        .ps(PANEL_SERVICE)
        .filter(TaskFilter::desired_state(TaskDesiredState::Running))
        .run_json()
        .await
        .unwrap_or_default();
    tasks.iter().any(|task| task.node == target.hostname)
}

/// Checks that demoting `node_id` leaves quorum intact and the panel where it needs to be.
pub async fn check_demote(docker: &DockerCli, node_id: &str) -> Result<Option<DemoteBlock>, String> {
    let status = status(docker).await?;
    let listed = nodes(docker, status.node_id.as_deref()).await?;
    let Some(target) = listed.iter().find(|node| node.id == node_id) else {
        return Ok(None);
    };
    let hosts_panel = target.role == NodeRole::Manager && panel_runs_on(docker, target).await;
    Ok(demote_blocker(&listed, target, hosts_panel))
}

/// Whether a node has to be emptied before `swarm leave --force`, which kills what still runs on it.
pub fn needs_drain_before_leave(running_tasks: usize) -> bool {
    running_tasks > 0
}

const DRAIN_WAIT: Duration = Duration::from_secs(120);
const DRAIN_POLL: Duration = Duration::from_secs(3);

async fn running_tasks(docker: &DockerCli, manager: &str, node_id: &str) -> Result<usize, String> {
    use os::docker::query::filter::{TaskDesiredState, TaskFilter};

    let tasks = docker
        .nodes()
        .ps(node_id)
        .filter(TaskFilter::desired_state(TaskDesiredState::Running))
        .run_json()
        .await
        .map_err(|error| refusable_failure(&error, manager))?;
    Ok(tasks
        .iter()
        .filter(|task| task.current_state.starts_with("Running"))
        .count())
}

/// Drains the node and waits for its tasks to be rescheduled elsewhere. On failure the node is made
/// active again so nothing is left half-drained.
async fn drain_node(manager_docker: &DockerCli, manager: &str, node_id: &str) -> Result<(), String> {
    let drain = NodeChange {
        availability: Some(NodeAvailability::Drain),
        ..NodeChange::default()
    };
    update_node(manager_docker, node_id, drain).await?;

    let deadline = tokio::time::Instant::now() + DRAIN_WAIT;
    loop {
        let failure = match running_tasks(manager_docker, manager, node_id).await {
            Ok(running) if !needs_drain_before_leave(running) => return Ok(()),
            Ok(_) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(DRAIN_POLL).await;
                continue;
            }
            Ok(_) => {
                "The node still runs tasks that could not move to another node, so it was left in the Swarm untouched."
                    .to_string()
            }
            Err(message) => message,
        };
        restore_active(manager_docker, node_id).await;
        return Err(failure);
    }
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

/// Whether a service's `docker service inspect` spec ties it to this node's disk or to the node
/// itself: a bind or local volume mount, or a placement constraint on one node, a label or the
/// manager role.
pub fn pins_state(service: &serde_json::Value) -> bool {
    let template = &service["Spec"]["TaskTemplate"];
    let stores_data = template["ContainerSpec"]["Mounts"].as_array().is_some_and(|mounts| {
        mounts
            .iter()
            .any(|mount| matches!(mount["Type"].as_str(), Some("bind" | "volume")))
    });
    let pinned = template["Placement"]["Constraints"]
        .as_array()
        .is_some_and(|constraints| {
            constraints.iter().filter_map(|c| c.as_str()).any(|c| {
                let c = c.replace(' ', "");
                c.contains("==")
                    && !c.contains("!=")
                    && (c.starts_with("node.hostname")
                        || c.starts_with("node.id")
                        || c.starts_with("node.role==manager")
                        || c.starts_with("node.labels"))
            })
        });
    stores_data || pinned
}

/// The services with a running task on `node_id` that `pins_state` flags.
async fn stateful_services_on(docker: &DockerCli, manager: &str, node_id: &str) -> Result<Vec<String>, String> {
    use os::docker::query::filter::{TaskDesiredState, TaskFilter};

    let tasks = docker
        .nodes()
        .ps(node_id)
        .filter(TaskFilter::desired_state(TaskDesiredState::Running))
        .run_json()
        .await
        .map_err(|error| refusable_failure(&error, manager))?;
    let mut names: Vec<String> = tasks
        .iter()
        .filter(|task| task.current_state.starts_with("Running"))
        .filter_map(|task| task.name.rsplit_once('.').map(|(service, _)| service.to_string()))
        .collect();
    names.sort();
    names.dedup();
    let mut stateful = Vec::new();
    for name in names {
        let spec = docker
            .services()
            .inspect_raw(&name)
            .await
            .map_err(|error| failure(&error))?;
        if pins_state(&spec) {
            stateful.push(name);
        }
    }
    Ok(stateful)
}

pub fn stateful_message(services: &[String]) -> String {
    format!(
        "Stateful services ({}) keep data on this node's disk, so it cannot safely leave and re-join the cluster automatically. Move or back up their data first.",
        services.join(", ")
    )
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

pub fn unreachable_manager_message(name: &str, addr: &str) -> String {
    format!(
        "{name} ({addr}) cannot be a manager: the other managers cannot dial it back on 2377/tcp and 7946/tcp+udp, which usually means it is behind NAT or a firewall. It stays a worker; forward those ports to it to promote it."
    )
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
    if !node.addr.is_empty() && !probe_from_manager(manager, &node.addr, GOSSIP_PORT).await {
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
    let Some(target) = target else {
        let _ = remove_node(docker, node_id, true).await;
        return;
    };
    let _ = remove_node(docker, node_id, true).await;
    if let Ok(target_docker) = self::docker(target) {
        let _ = leave(&target_docker, true).await;
    }
    let _ = join_as_worker(target, manager).await;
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

/// Whether `manager` can open `addr:port`. A host without the probe tool counts as
/// able, so the check never blocks on its own absence.
async fn probe_from_manager(manager: &Server, addr: &str, port: u16) -> bool {
    let Ok(executor) = ServerExecutor::new(manager) else {
        return true;
    };
    let executor = executor.builders(COMMAND_TIMEOUT);
    let network = OsCli::new(&executor);
    match network.network().port_open(addr, port.to_string()).run().await {
        Ok(output) => output.status.success(),
        Err(_) => true,
    }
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

    let executor = ServerExecutor::new(target)?.builders(COMMAND_TIMEOUT);
    let network = OsCli::new(&executor);
    match network
        .network()
        .port_open(manager_addr, MANAGER_PORT.to_string())
        .run()
        .await
    {
        Ok(output) if output.status.success() => {}
        Ok(_) => {
            return Err(format!(
                "{} cannot reach {manager_addr}:{MANAGER_PORT}. Open 2377/tcp, 7946/tcp+udp and 4789/udp between the nodes.",
                target.name
            ));
        }
        // The probe tool is missing or not permitted on this host: say so rather than block the join.
        Err(_) => warnings.push(format!(
            "Could not test whether {} reaches {manager_addr}:{MANAGER_PORT}.",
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

    let warnings = preflight(target, &manager_addr).await.map_err(JoinError::Rejected)?;
    let target_docker = docker(target).map_err(JoinError::Rejected)?;
    let mut join = target_docker
        .swarm()
        .join()
        .token(&token)
        .listen_addr(format!("0.0.0.0:{MANAGER_PORT}"))
        .remote(join_target(&manager_addr));
    if let Some(addr) = advertise_addr(&target.host, target.public_ip.as_deref()) {
        join = join.advertise_addr(addr);
    }
    // The token is a credential, so a failure message must not repeat it.
    join.run()
        .await
        .map(drop)
        .map_err(|error| JoinError::Remote(failure(&error).replace(&token, "[token]")))?;

    Ok(warnings)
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
    } else if checked.state == "inactive" {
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

/// Whether leaving or demoting would orphan the cluster: this is its last manager.
pub fn is_last_manager(status: &SwarmStatus) -> bool {
    status.manager && status.managers <= 1
}

/// Swarm stacks running on the cluster, so the last manager is not removed from under them.
pub async fn stack_count(docker: &DockerCli) -> Result<usize, String> {
    docker
        .stacks()
        .list()
        .run_json()
        .await
        .map(|stacks| stacks.len())
        .map_err(|error| failure(&error))
}

/// Node label keys the daemon reserves, and values that could be read as another flag.
pub fn valid_label(key: &str, value: &str) -> bool {
    let key_ok = key.len() <= 128
        && key.starts_with(|c: char| c.is_ascii_alphanumeric())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || "_.-/".contains(c))
        && !["com.docker.", "io.docker.", "org.dockerproject."]
            .iter()
            .any(|prefix| key.starts_with(prefix));
    let value_ok = value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.:/@+-".contains(c));
    key_ok && value_ok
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

/// How the panel's own Swarm service is doing, for the read-only block in Settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PanelSwarmStatus {
    pub service: String,
    pub image: Option<String>,
    pub image_digest: Option<String>,
    pub replicas_desired: u32,
    pub replicas_running: u32,
    /// Swarm's update state: `updating`, `completed`, `rollback_started`, `rollback_completed`, `paused`...
    pub update_state: Option<String>,
    pub update_message: Option<String>,
}

/// Reads `docker service inspect` JSON; `running` counts tasks that are up.
pub fn panel_status_from(service: &serde_json::Value, running: u32, name: &str) -> PanelSwarmStatus {
    let text = |value: &serde_json::Value| value.as_str().filter(|v| !v.is_empty()).map(str::to_string);
    let image = text(&service["Spec"]["TaskTemplate"]["ContainerSpec"]["Image"]);
    let (reference, digest) = match image.as_deref().and_then(|image| image.split_once('@')) {
        Some((reference, digest)) => (Some(reference.to_string()), Some(digest.to_string())),
        None => (image.clone(), None),
    };

    PanelSwarmStatus {
        service: name.to_string(),
        image: reference,
        image_digest: digest,
        replicas_desired: service["Spec"]["Mode"]["Replicated"]["Replicas"]
            .as_u64()
            .and_then(|replicas| u32::try_from(replicas).ok())
            .unwrap_or(0),
        replicas_running: running,
        update_state: text(&service["UpdateStatus"]["State"]),
        update_message: text(&service["UpdateStatus"]["Message"]),
    }
}

pub async fn panel_status(docker: &DockerCli) -> Result<PanelSwarmStatus, String> {
    use crate::services::swarm_stacks::PANEL_SERVICE;
    use os::docker::query::filter::{TaskDesiredState, TaskFilter};

    let service = docker
        .services()
        .inspect_raw(PANEL_SERVICE)
        .await
        .map_err(|error| failure(&error))?;
    let tasks = docker
        .services()
        .ps(PANEL_SERVICE)
        .filter(TaskFilter::desired_state(TaskDesiredState::Running))
        .run_json()
        .await
        .map_err(|error| failure(&error))?;
    let running = tasks
        .iter()
        .filter(|task| task.current_state.starts_with("Running"))
        .count();

    Ok(panel_status_from(
        &service,
        u32::try_from(running).unwrap_or(u32::MAX),
        PANEL_SERVICE,
    ))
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
                workloads = swarm_workload::read(&docker, &listed).await;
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
