//! What draining a Swarm node would do to the services on it, worked out before anyone drains it.
//! Nothing here changes the cluster; callers authorize the user for it first.

use std::collections::BTreeSet;

use os::docker::DockerCli;
use os::docker::core::types::{NodeAvailability, NodeRole};
use os::docker::error::{DockerObject, is_missing};
use os::docker::query::filter::{TaskDesiredState, TaskFilter};
use os::exec::ExecError;
use serde::Serialize;
use serde_json::Value;

use crate::models::{Server, Service, ServiceKind};
use crate::services::deploy::swarm::settings::{Constraint, ConstraintKey, ConstraintOperator};
use crate::services::deploy::swarm::task_location::stack_of;
use crate::services::swarm::{self, NodeState, SwarmNode};

const STACK_LABEL: &str = "com.docker.stack.namespace";
/// Mounted by agents and proxies to talk to the engine; it holds nothing of theirs.
const DOCKER_SOCKET: &str = "/var/run/docker.sock";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DrainCategory {
    WillReschedule,
    WillGoPending,
    HoldsData,
}

/// What Docker does with a Swarm service's spec once the node stops taking tasks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServiceFacts {
    pub name: String,
    /// The `docker stack` it belongs to.
    pub stack: Option<String>,
    pub constraints: Vec<String>,
    pub max_replicas_per_node: Option<u64>,
    /// Zero for global services.
    pub replicas: u64,
    pub global: bool,
    /// Targets of volume and bind mounts.
    pub data_paths: Vec<String>,
    /// A task is assigned to the node being drained.
    pub on_node: bool,
}

impl ServiceFacts {
    /// Reads one `docker service inspect` entry.
    pub fn from_inspect(spec: &Value, on_node: bool) -> Self {
        let spec = &spec["Spec"];
        let template = &spec["TaskTemplate"];
        let placement = &template["Placement"];
        let text = |value: &Value| value.as_str().map(str::to_string);
        let data_paths = template["ContainerSpec"]["Mounts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|mount| matches!(mount["Type"].as_str(), Some("bind" | "volume")))
            .filter(|mount| mount["Source"].as_str() != Some(DOCKER_SOCKET))
            .filter_map(|mount| text(&mount["Target"]))
            .collect();

        Self {
            name: text(&spec["Name"]).unwrap_or_default(),
            stack: text(&spec["Labels"][STACK_LABEL]),
            constraints: placement["Constraints"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(text)
                .collect(),
            max_replicas_per_node: placement["MaxReplicas"].as_u64().filter(|max| *max > 0),
            replicas: spec["Mode"]["Replicated"]["Replicas"].as_u64().unwrap_or(0),
            global: !spec["Mode"]["Global"].is_null(),
            data_paths,
            on_node,
        }
    }
}

/// What the panel knows about the service behind a stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelService {
    pub id: u64,
    pub stack: String,
    pub database: bool,
    /// Its saved data pin names the node being drained.
    pub pinned_here: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ServiceDrain {
    /// The Swarm service; absent when the viewer may not see names in this cluster.
    pub name: Option<String>,
    pub service_id: Option<u64>,
    pub category: DrainCategory,
    /// It will have no running task it can place once the node is drained.
    pub stops: bool,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DrainPreview {
    pub node_id: String,
    pub hostname: String,
    /// Other nodes that are ready and active.
    pub schedulable_nodes_left: usize,
    pub warning: Option<String>,
    pub services: Vec<ServiceDrain>,
}

impl DrainPreview {
    /// Drops names and panel ids, for a cluster that spans what the viewer may not see.
    pub fn conceal(&mut self) {
        for service in &mut self.services {
            service.name = None;
            service.service_id = None;
        }
    }
}

/// Sorts every service that runs on, or is tied to, `node` by what a drain would do to it.
pub fn preview(
    node: &SwarmNode,
    nodes: &[SwarmNode],
    services: &[ServiceFacts],
    panel: &[PanelService],
) -> DrainPreview {
    let others: Vec<&SwarmNode> = nodes
        .iter()
        .filter(|other| {
            other.id != node.id && other.status == NodeState::Ready && other.availability == NodeAvailability::Active
        })
        .collect();

    let mut listed: Vec<ServiceDrain> = services
        .iter()
        .filter_map(|service| {
            let owner = service
                .stack
                .as_deref()
                .and_then(|stack| panel.iter().find(|candidate| candidate.stack == stack));
            let pinned_here = owner.is_some_and(|owner| owner.pinned_here);
            let tied = pinned_here || service.constraints.iter().any(|text| names_node(text, node));
            (service.on_node || tied).then(|| assess(service, owner, node, &others))
        })
        .collect();
    listed.sort_by(|a, b| a.name.cmp(&b.name));

    let warning = others.is_empty().then(|| {
        format!(
            "Draining {} leaves no node that can run tasks: every service on it will stop and stay pending until a node is active again.",
            node.hostname
        )
    });

    DrainPreview {
        node_id: node.id.clone(),
        hostname: node.hostname.clone(),
        schedulable_nodes_left: others.len(),
        warning,
        services: listed,
    }
}

fn assess(
    service: &ServiceFacts,
    owner: Option<&PanelService>,
    node: &SwarmNode,
    others: &[&SwarmNode],
) -> ServiceDrain {
    let eligible = others
        .iter()
        .filter(|other| service.constraints.iter().all(|text| allows(text, other)))
        .count() as u64;
    let blocked = blocker(service, node, others, eligible);

    let mut data = Vec::new();
    if owner.is_some_and(|owner| owner.database) {
        data.push("it is a database".to_string());
    }
    if owner.is_some_and(|owner| owner.pinned_here) {
        data.push("its data is pinned to this node".to_string());
    }
    if !service.data_paths.is_empty() {
        data.push(format!("it mounts {}", service.data_paths.join(", ")));
    }

    let (category, mut reason) = if !data.is_empty() {
        let outcome = match &blocked {
            Some(blocked) => format!("It will not start elsewhere: {blocked}"),
            None => "It can start on another node, but the data on this node does not move with it.".to_string(),
        };
        (
            DrainCategory::HoldsData,
            format!("Keeps data here: {}. {outcome}", data.join("; ")),
        )
    } else if let Some(blocked) = &blocked {
        (DrainCategory::WillGoPending, blocked.clone())
    } else if service.global {
        (
            DrainCategory::WillReschedule,
            "Runs one task per node: this node's task stops and the other nodes keep serving.".to_string(),
        )
    } else {
        (
            DrainCategory::WillReschedule,
            format!("Its tasks can move to {eligible} other active node(s)."),
        )
    };

    if service
        .constraints
        .iter()
        .any(|text| Constraint::parse(text).is_none_or(|constraint| !readable(&constraint.key)))
    {
        reason.push_str(" Some placement constraints could not be checked here.");
    }

    ServiceDrain {
        name: Some(service.name.clone()),
        service_id: owner.map(|owner| owner.id),
        category,
        stops: blocked.is_some(),
        reason,
    }
}

/// Why the service's tasks would have nowhere to go.
fn blocker(service: &ServiceFacts, node: &SwarmNode, others: &[&SwarmNode], eligible: u64) -> Option<String> {
    if others.is_empty() {
        return Some("No other node is ready and active.".to_string());
    }
    if eligible == 0 {
        let pin = service.constraints.iter().find(|text| names_node(text, node));
        return Some(match pin {
            Some(pin) => format!("Placement `{pin}` allows only this node."),
            None => format!(
                "No other active node satisfies its placement ({}).",
                service.constraints.join(", ")
            ),
        });
    }
    let max = service.max_replicas_per_node?;
    let room = eligible.saturating_mul(max);
    (!service.global && room < service.replicas).then(|| {
        format!(
            "The other nodes hold at most {room} of {} replicas at {max} per node, so the rest stay pending.",
            service.replicas
        )
    })
}

/// Whether the constraint asks for this very node.
fn names_node(text: &str, node: &SwarmNode) -> bool {
    Constraint::parse(text).is_some_and(|constraint| {
        constraint.operator == ConstraintOperator::Equals
            && match constraint.key {
                ConstraintKey::NodeId => constraint.value == node.id,
                ConstraintKey::NodeHostname => constraint.value.eq_ignore_ascii_case(&node.hostname),
                _ => false,
            }
    })
}

/// Platform and engine labels are not part of a node listing, so they rule nothing out.
fn readable(key: &ConstraintKey) -> bool {
    match key {
        ConstraintKey::NodeId | ConstraintKey::NodeHostname | ConstraintKey::NodeRole => true,
        ConstraintKey::PlatformOs | ConstraintKey::PlatformArch => false,
        ConstraintKey::Other(key) => key.starts_with("node.labels."),
    }
}

fn allows(text: &str, node: &SwarmNode) -> bool {
    let Some(constraint) = Constraint::parse(text).filter(|constraint| readable(&constraint.key)) else {
        return true;
    };
    let actual = match &constraint.key {
        ConstraintKey::NodeId => Some(node.id.as_str()),
        ConstraintKey::NodeHostname => Some(node.hostname.as_str()),
        ConstraintKey::NodeRole => Some(match node.role {
            NodeRole::Manager => "manager",
            NodeRole::Worker => "worker",
        }),
        key => key
            .as_str()
            .strip_prefix("node.labels.")
            .and_then(|label| node.labels.get(label))
            .map(String::as_str),
    };
    let equal = actual.is_some_and(|actual| actual.eq_ignore_ascii_case(&constraint.value));
    equal == (constraint.operator == ConstraintOperator::Equals)
}

/// Reads the cluster through one of its managers and reports what draining `node_id` would do.
pub async fn drain_preview(cluster_id: &str, node_id: &str) -> Result<DrainPreview, String> {
    let members = Server::query()
        .filter(Server::swarm_cluster_id.eq(cluster_id.to_string()))
        .get()
        .await
        .map_err(|error| error.to_string())?;
    let entry = members
        .iter()
        .find(|server| server.swarm_manager())
        .or_else(|| members.first())
        .ok_or_else(|| "No server of that Swarm cluster is registered.".to_string())?;
    let (manager, docker) = swarm::control(entry).await?;

    let nodes = swarm::nodes(&docker, None).await?;
    let node = nodes
        .iter()
        .find(|node| node.id == node_id)
        .ok_or_else(|| "That node is not part of the cluster.".to_string())?;
    let services = read_services(&docker, &manager.name, node_id).await?;
    let panel = panel_services(&members, node)
        .await
        .map_err(|error| error.to_string())?;

    Ok(preview(node, &nodes, &services, &panel))
}

async fn read_services(docker: &DockerCli, manager: &str, node_id: &str) -> Result<Vec<ServiceFacts>, String> {
    let failure = |error: ExecError| {
        if swarm::agent_refused(&error) {
            swarm::update_agent_message(manager)
        } else {
            swarm::friendly_error(&error.to_string())
        }
    };
    let assigned: BTreeSet<String> = docker
        .nodes()
        .ps(node_id)
        .filter(TaskFilter::desired_state(TaskDesiredState::Running))
        .run_json()
        .await
        .map_err(failure)?
        .iter()
        .filter_map(|task| task.service_name().map(str::to_string))
        .collect();

    let mut services = Vec::new();
    for listed in docker.services().list().run_json().await.map_err(failure)? {
        match docker.services().inspect_raw(&listed.name).await {
            Ok(spec) => services.push(ServiceFacts::from_inspect(&spec, assigned.contains(&listed.name))),
            // Removed since it was listed.
            Err(error) if is_missing(&error, DockerObject::Service, &listed.name) => {}
            Err(error) => return Err(failure(error)),
        }
    }
    Ok(services)
}

async fn panel_services(members: &[Server], node: &SwarmNode) -> laravel::Result<Vec<PanelService>> {
    let server_ids: Vec<u64> = members.iter().map(|server| server.id).collect();
    let services = Service::query()
        .filter(Service::server_id.is_in(server_ids))
        .get()
        .await?;

    Ok(services
        .into_iter()
        .map(|service| PanelService {
            id: service.id,
            stack: stack_of(&service),
            database: service.kind == ServiceKind::Database,
            pinned_here: service.on_swarm()
                && service
                    .swarm()
                    .is_ok_and(|settings| settings.pins(&node.id, &node.hostname)),
        })
        .collect())
}
