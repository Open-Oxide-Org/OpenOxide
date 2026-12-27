//! Which node, and which panel server, actually runs a Swarm task. The server a service names says
//! nothing about it: the scheduler may put the task on any node of the cluster, workers included.

use std::time::Duration;

use os::docker::error::{DockerObject, message_is_missing};
use os::docker::{DockerCli, TaskState};

use super::rollout::{Task, tasks};
use super::stack_name;
use crate::models::{Server, Service, ServiceKind};
use crate::services::deploy::stack::{stack_containers, stack_services};
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm::{self, SwarmNode};

const TIMEOUT: Duration = Duration::from_secs(30);

/// Whether the service's containers are Swarm tasks: a Swarm App or Database, or a STACK.
pub fn runs_tasks(service: &Service) -> bool {
    service.is_stack() || (service.on_swarm() && service.kind != ServiceKind::Compose)
}

/// The `docker stack` the service is deployed as.
pub fn stack_of(service: &Service) -> String {
    if service.is_stack() {
        service.id.to_string()
    } else {
        stack_name(service.id as i64)
    }
}

/// The name of one member of the stack; an App or Database has the single member `app`.
pub fn member<'a>(service: &Service, component: Option<&'a str>) -> Option<&'a str> {
    if service.is_stack() { component } else { Some("app") }
}

/// The member a task belongs to, read from its `{stack}_{member}.{slot}` name.
pub fn member_of<'a>(stack: &str, task_name: &'a str) -> Option<&'a str> {
    let rest = task_name.strip_prefix(stack)?.strip_prefix('_')?;
    rest.split('.').next().filter(|member| !member.is_empty())
}

pub fn is_running(task: &Task) -> bool {
    task.desired_state.eq_ignore_ascii_case("running") && TaskState::parse(&task.current_state) == TaskState::Running
}

/// Every task of the service, or of one member of its stack. A stack that was removed has none.
pub async fn service_tasks(
    docker: &DockerCli,
    service: &Service,
    component: Option<&str>,
) -> Result<Vec<Task>, String> {
    let stack = stack_of(service);
    let names = match member(service, component) {
        Some(member) => vec![format!("{stack}_{member}")],
        None => stack_services(docker, &stack)
            .await
            .map_err(|error| format!("docker stack services failed: {error}"))?,
    };
    let mut found = Vec::new();
    for name in names {
        match tasks(docker, &name).await {
            Ok(listed) => found.extend(listed),
            Err(error) if message_is_missing(&error, DockerObject::Service, &name) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

#[derive(Debug, Clone)]
pub struct TaskNode {
    pub node_id: Option<String>,
    /// The panel server registered as that node, if any.
    pub server: Option<Server>,
}

/// The nodes of one cluster together with the panel servers that are them.
pub struct Cluster {
    nodes: Vec<SwarmNode>,
    servers: Vec<Server>,
}

impl Cluster {
    /// `control` is the manager `docker` talks to; only servers sharing its access are matched.
    pub async fn read(docker: &DockerCli, control: &Server) -> Result<Self, String> {
        let nodes = swarm::nodes(docker, None).await?;
        let mut servers = control.accessible_peers().await.map_err(|error| error.to_string())?;
        // The manager in use may never have recorded its own node id.
        if !servers
            .iter()
            .any(|server| server.id == control.id && server.swarm_node_id.is_some())
            && let Some(node_id) = swarm::status(docker).await?.node_id
        {
            let mut control = control.clone();
            control.swarm_node_id = Some(node_id);
            servers.retain(|server| server.id != control.id);
            servers.push(control);
        }
        // Where two rows claim one node, the manager in use wins.
        servers.sort_by_key(|server| server.id != control.id);
        Ok(Self { nodes, servers })
    }

    fn server_of(&self, node_id: &str) -> Option<&Server> {
        self.servers
            .iter()
            .find(|server| server.swarm_node_id.as_deref() == Some(node_id))
    }

    /// `service ps` names a node only by hostname, and hostnames can repeat. In that case the node
    /// holding the task's container is the one.
    pub async fn locate(&self, stack: &str, task: &Task) -> TaskNode {
        let named: Vec<&SwarmNode> = self.nodes.iter().filter(|node| node.hostname == task.node).collect();
        let node = match named.as_slice() {
            [node] => Some(*node),
            _ => self.holder(&named, stack, task).await,
        };
        TaskNode {
            node_id: node.map(|node| node.id.clone()),
            server: node.and_then(|node| self.server_of(&node.id)).cloned(),
        }
    }

    async fn holder<'a>(&self, named: &[&'a SwarmNode], stack: &str, task: &Task) -> Option<&'a SwarmNode> {
        let member = member_of(stack, &task.name)?;
        for node in named {
            let Some(server) = self.server_of(&node.id) else {
                continue;
            };
            let Ok(executor) = ServerExecutor::new(server) else {
                continue;
            };
            let containers = stack_containers(&executor.docker(TIMEOUT), stack, Some(member)).await;
            if containers.is_ok_and(|names| names.iter().any(|name| name.ends_with(&task.id))) {
                return Some(node);
            }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct TaskLocation {
    pub task: Task,
    /// The stack member the task runs, `app` for an App or Database.
    pub component: String,
    pub node_id: Option<String>,
    /// The panel server that is the task's node.
    pub server: Server,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocationError {
    /// No manager answers for the cluster.
    Unavailable(String),
    Remote(String),
    NotRunning,
    /// The hostname of a node the panel has no server for.
    Unregistered(String),
}

/// The first running task matching `task_id` (any when `None`) and the server it runs on.
/// `component` picks a stack member; without it any member will do.
pub async fn task_location(
    service: &Service,
    server: &Server,
    component: Option<&str>,
    task_id: Option<&str>,
) -> Result<TaskLocation, LocationError> {
    let control = swarm::resolve(server)
        .await
        .map_err(LocationError::Unavailable)?
        .control;
    let docker = swarm::docker(&control).map_err(LocationError::Unavailable)?;
    let task = service_tasks(&docker, service, component)
        .await
        .map_err(LocationError::Remote)?
        .into_iter()
        .filter(is_running)
        .find(|task| task_id.is_none_or(|id| task.id.starts_with(id)))
        .ok_or(LocationError::NotRunning)?;

    let stack = stack_of(service);
    let cluster = Cluster::read(&docker, &control).await.map_err(LocationError::Remote)?;
    let node = cluster.locate(&stack, &task).await;
    let server = node
        .server
        .ok_or_else(|| LocationError::Unregistered(task.node.clone()))?;
    let component = member_of(&stack, &task.name)
        .or(member(service, component))
        .ok_or(LocationError::NotRunning)?
        .to_string();

    Ok(TaskLocation {
        component,
        node_id: node.node_id,
        server,
        task,
    })
}

impl TaskLocation {
    /// The task's container on its node, `None` while it has not started there.
    pub async fn container(&self, executor: &ServerExecutor, service: &Service) -> Result<Option<String>, String> {
        let local = stack_containers(&executor.docker(TIMEOUT), &stack_of(service), Some(&self.component))
            .await
            .map_err(|error| format!("docker ps failed: {error}"))?;
        Ok(local
            .iter()
            .find(|name| name.ends_with(&self.task.id))
            .or_else(|| local.first())
            .cloned())
    }
}
