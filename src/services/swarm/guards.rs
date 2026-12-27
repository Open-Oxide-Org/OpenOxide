//! The checks made before a node is drained, demoted, moved or removed.

use super::NodeChange;
use super::SwarmNode;
use super::SwarmStatus;
use super::failure;
use super::membership::restore_active;
use super::refusable_failure;
use super::status;
use super::sync::nodes;
use super::sync::update_node;
use crate::services::swarm::errors::LOST_NODE_MESSAGE;
use os::docker::DockerCli;
use os::docker::TaskState;
use os::docker::core::types::NodeAvailability;
use os::docker::core::types::NodeRole;
use os::docker::core::types::NodeState;
use os::docker::core::types::Reachability;
use std::time::Duration;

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

/// Whether `node` is the only manager while workers still depend on it.
pub fn is_last_manager_of_others(listed: &[SwarmNode], node: &SwarmNode) -> bool {
    node.role == NodeRole::Manager
        && listed.iter().filter(|n| n.role == NodeRole::Manager).count() <= 1
        && listed.len() > 1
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

/// Shown when a node's role cannot change because the cluster lost track of it and the server
/// behind it cannot be reached either.
pub const STALE_NODE_MESSAGE: &str = "The cluster no longer tracks this node and its server is offline, so its role cannot change. Bring the server online and try again.";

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
        && node.reachability.as_deref().and_then(|value| value.parse().ok()) == Some(Reachability::Reachable)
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
pub(super) async fn panel_runs_on(docker: &DockerCli, target: &SwarmNode) -> bool {
    use crate::services::swarm::stacks::PANEL_SERVICE;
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

pub(super) async fn running_tasks(docker: &DockerCli, manager: &str, node_id: &str) -> Result<usize, String> {
    use os::docker::query::filter::{TaskDesiredState, TaskFilter};

    let tasks = docker
        .nodes()
        .ps(node_id)
        .filter(TaskFilter::desired_state(TaskDesiredState::Running))
        .run_json()
        .await
        .map_err(|error| refusable_failure(&error, manager))?;
    Ok(tasks.iter().filter(|task| task.state() == TaskState::Running).count())
}

/// Drains the node and waits for its tasks to be rescheduled elsewhere. On failure the node is made
/// active again so nothing is left half-drained.
pub(super) async fn drain_node(manager_docker: &DockerCli, manager: &str, node_id: &str) -> Result<(), String> {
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
pub(super) async fn stateful_services_on(
    docker: &DockerCli,
    manager: &str,
    node_id: &str,
) -> Result<Vec<String>, String> {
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
        .filter(|task| task.state() == TaskState::Running)
        .filter_map(|task| task.service_name().map(str::to_string))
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

pub fn unreachable_manager_message(name: &str, addr: &str) -> String {
    format!(
        "{name} ({addr}) cannot be a manager: the other managers cannot dial it back on 2377/tcp and 7946/tcp+udp, which usually means a firewall, cloud security group or NAT is blocking them. It stays a worker; allow inbound 2377/tcp, 7946/tcp+udp and 4789/udp to it from the other nodes to promote it."
    )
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
