//! The panel's own machine and Swarm service.

use super::SwarmNode;
use super::failure;
use super::sync::registered_server;
use crate::models::Server;
use os::docker::DockerCli;
use os::docker::TaskState;
use os::docker::core::types::NodeState;
use serde::Serialize;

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
    use crate::services::swarm::stacks::PANEL_SERVICE;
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
    let running = tasks.iter().filter(|task| task.state() == TaskState::Running).count();

    Ok(panel_status_from(
        &service,
        u32::try_from(running).unwrap_or(u32::MAX),
        PANEL_SERVICE,
    ))
}
