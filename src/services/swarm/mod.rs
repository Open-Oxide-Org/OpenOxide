//! Docker Swarm on a managed server: cluster status, bootstrap and node management.
//!
//! Every operation goes through the typed `os` docker builders over the server's transport, so a
//! host reached by the agent or SSH behaves the same. A server that is not in a Swarm stays a plain
//! standalone Docker host; nothing here is required for it to deploy.

pub mod address;
pub mod admin;
pub mod alerts;
pub mod drain;
pub mod errors;
mod guards;
mod membership;
pub mod move_data;
mod network;
mod panel;
mod probe;
mod resolver;
pub mod snapshots;
pub mod stacks;
mod sync;
pub mod workload;

pub use errors::{agent_refused, friendly_error, manager_unreachable};
pub use guards::{
    DemoteBlock, MoveBlock, RemoveNodeError, STALE_NODE_MESSAGE, check_demote, demote_blocker, is_last_manager,
    is_last_manager_of_others, is_reachable_manager, is_replaceable, is_stale_raft_error, move_blocker,
    needs_drain_before_leave, pins_state, stack_count, stateful_message, unreachable_manager_message, valid_label,
};
pub use membership::{
    JoinCommands, JoinError, Joined, MemberRemoval, NodeChangeError, PromoteError, change_node, clear_swarm_fields,
    demote_leaving, ensure_cluster, force_remove_member, forget_left_node, init, join, join_command, join_commands,
    leave, leave_for_move, preflight, promote_node, purge_ghosts, remove_node_cleanly, rotate_token,
};
pub use network::{ensure_overlay_networks, verify_overlay};
pub use os::docker::core::types::{NodeState, advertise_addr, join_target};
pub use panel::{
    PANEL_HOST_LEAVE_REFUSED, PanelSwarmStatus, is_panel_host, is_panel_node, panel_status, panel_status_from,
};
pub use resolver::{
    ClusterRoute, Managers, PlacementTarget, SwarmCluster, clusters, control, follow_new_leader, managers_of,
    no_manager_message, quorum_message, repoint_followers, resolve, surviving_manager,
};
pub use sync::{
    SwarmOverview, heal_pin, is_ghost_of, link_members, node_hostname, node_server, nodes, overview, registered_server,
    remove_node, sync, update_node,
};

use crate::models::Server;
use crate::models::ServerStatus;
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm::errors::SwarmError;
use os::docker::DockerCli;
use os::docker::core::types::LocalNodeState;
use os::docker::core::types::NodeAvailability;
use os::docker::core::types::NodeRole;
use os::exec::ExecError;
use serde::Deserialize;
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::Duration;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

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

pub fn docker(server: &Server) -> Result<DockerCli, String> {
    Ok(ServerExecutor::new(server)?.docker(COMMAND_TIMEOUT))
}

pub async fn status(docker: &DockerCli) -> Result<SwarmStatus, String> {
    let info = docker.swarm().inspect().await.map_err(|e| e.to_string())?;
    let state = if info.local_node_state.is_empty() {
        LocalNodeState::Inactive.to_string()
    } else {
        info.local_node_state.clone()
    };
    let non_empty = |value: &str| (!value.is_empty()).then(|| value.to_string());

    Ok(SwarmStatus {
        active: state.parse() == Ok(LocalNodeState::Active),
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

/// A change to one node. Labels are applied with the role and availability in one `node update`.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct NodeChange {
    pub role: Option<NodeRole>,
    pub availability: Option<NodeAvailability>,
    pub add_labels: Vec<(String, String)>,
    pub remove_labels: Vec<String>,
}

fn failure(error: &ExecError) -> String {
    tracing::warn!(%error, "swarm command failed");
    SwarmError::from(error).to_string()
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
