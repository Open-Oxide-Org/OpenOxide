//! The server's view of its Swarm: nodes, services, their tasks and logs. Read only.

use os::docker::DockerCli;
use os::docker::TaskSummary;
use os::docker::core::types::{LocalNodeState, NodeRole};

use super::ownership::{Facts, Ownership};
use super::{DockerFailure, DockerObjectId, LIST_TIMEOUT, cli};
use crate::http::dto::docker::{SwarmNodeRow, SwarmOverview, SwarmServiceRow, SwarmTask};
use crate::models::Server;

pub const DEFAULT_LOG_LINES: usize = 500;
pub const MAX_LOG_LINES: usize = 2000;

pub async fn overview(server: &Server) -> Result<SwarmOverview, DockerFailure> {
    let docker = cli(server, LIST_TIMEOUT)?;
    let status = crate::services::swarm::status(&docker)
        .await
        .map_err(DockerFailure::Unreachable)?;
    match status.state.parse() {
        Ok(LocalNodeState::Inactive) => return Ok(SwarmOverview::default()),
        Ok(LocalNodeState::Active) => {}
        // A locked or failing node is in a Swarm; offering to init one would be wrong.
        _ => {
            let reason = status
                .error
                .unwrap_or_else(|| format!("Swarm is {} on this server.", status.state));
            return Err(DockerFailure::Refused(reason));
        }
    }
    let mut overview = SwarmOverview {
        active: true,
        is_manager: status.manager,
        ..SwarmOverview::default()
    };
    if status.manager {
        overview.nodes = nodes(&docker).await?;
        overview.services = services(server, &docker).await?;
    }
    Ok(overview)
}

async fn nodes(docker: &DockerCli) -> Result<Vec<SwarmNodeRow>, DockerFailure> {
    let listed = docker.nodes().list().run_json().await?;
    Ok(listed
        .into_iter()
        .map(|node| {
            let manager_status = non_empty(node.manager_status);
            SwarmNodeRow {
                id: node.id,
                hostname: node.hostname,
                role: match manager_status {
                    Some(_) => NodeRole::Manager,
                    None => NodeRole::Worker,
                },
                status: node.status,
                availability: node.availability,
                manager_status,
                engine_version: non_empty(node.engine_version),
            }
        })
        .collect())
}

async fn services(server: &Server, docker: &DockerCli) -> Result<Vec<SwarmServiceRow>, DockerFailure> {
    let listed = docker.services().list().run_json().await?;
    let facts: Vec<Facts> = listed.iter().map(|service| service_facts(&service.name)).collect();
    let ownership = Ownership::load(server, &facts)
        .await
        .map_err(|error| DockerFailure::Unreachable(error.to_string()))?;
    Ok(listed
        .into_iter()
        .zip(facts)
        .map(|(service, facts)| SwarmServiceRow {
            owner: ownership.owner(&facts).into(),
            replicas: match service.mode.as_str() {
                "global" => service.mode.clone(),
                _ => service.replicas,
            },
            id: service.id,
            name: service.name,
            image: service.image,
            mode: service.mode,
            ports: service.ports,
        })
        .collect())
}

/// `service ls` prints no labels, so ownership rests on the name: a stack's services are
/// called `{stack}_{service}`.
fn service_facts(name: &str) -> Facts {
    Facts {
        name: name.to_string(),
        stack: name
            .split_once('_')
            .map(|(stack, _)| stack.to_string())
            .unwrap_or_default(),
        ..Facts::default()
    }
}

pub async fn tasks(server: &Server, service: &DockerObjectId) -> Result<Vec<SwarmTask>, DockerFailure> {
    let docker = cli(server, LIST_TIMEOUT)?;
    let listed = docker.services().ps(service.as_str()).no_trunc().run_json().await?;
    Ok(listed.into_iter().map(task).collect())
}

fn task(task: TaskSummary) -> SwarmTask {
    // Untruncated output pins every image to its digest.
    let image = task.image.split('@').next().unwrap_or_default().to_string();
    SwarmTask {
        id: task.id,
        name: task.name,
        node: task.node,
        image,
        desired_state: task.desired_state,
        current_state: task.current_state,
        error: non_empty(task.error),
        ports: task.ports,
    }
}

/// The last `tail` lines of a service, across its tasks, or of one task, oldest first.
pub async fn logs(server: &Server, target: &DockerObjectId, tail: usize) -> Result<String, DockerFailure> {
    let tail = tail.clamp(1, MAX_LOG_LINES);
    let docker = cli(server, LIST_TIMEOUT)?;
    let output = docker
        .services()
        .logs(target.as_str())
        .timestamps()
        .tail(tail.to_string())
        .run()
        .await?;
    let mut lines: Vec<&str> = output.stdout.lines().chain(output.stderr.lines()).collect();
    lines.sort_by_key(|line| line.split(' ').next());
    let skipped = lines.len().saturating_sub(tail);
    Ok(lines[skipped..].join("\n"))
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}
