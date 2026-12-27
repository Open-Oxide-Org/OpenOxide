//! Whether a service is up on its host right now, whatever its last deployment did.

use std::time::Duration;

use os::OsCli;
use os::docker::TaskState;
use os::docker::query::filter::ContainerFilter;

use super::compose_health::{ComposeState, compose_state};
use super::plan::{compose_plan, container_name};
use super::stack::stack_containers;
use super::swarm::stack_name;
use crate::models::{Server, Service, ServiceKind};
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm;

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

pub async fn is_serving(service: &Service) -> Result<bool, String> {
    tokio::time::timeout(PROBE_TIMEOUT, probe(service))
        .await
        .unwrap_or_else(|_| Err("the server did not answer in time".to_string()))
}

async fn probe(service: &Service) -> Result<bool, String> {
    let Some(server_id) = service.server_id else {
        return Ok(false);
    };
    let mut server = Server::query()
        .find_or_fail(server_id)
        .await
        .map_err(|e| e.to_string())?;
    if service.runs_on_cluster() {
        server = swarm::resolve(&server).await?.control;
    }
    let executor = ServerExecutor::new(&server)?.command_executor().await?;
    let docker = OsCli::new(&executor).docker();
    let failed = |e: os::exec::ExecError| e.to_string();

    if service.on_swarm() {
        let tasks = docker
            .services()
            .ps(format!("{}_app", stack_name(service.id as i64)))
            .format("{{.CurrentState}}")
            .run()
            .await
            .map_err(|e| e.to_string())?;
        return Ok(tasks
            .stdout
            .lines()
            .any(|line| TaskState::parse(line) == TaskState::Running));
    }
    if service.kind == ServiceKind::Compose {
        let compose = compose_plan(service, "")?;
        if compose.stack {
            let running = stack_containers(&docker, &compose.project, None)
                .await
                .map_err(failed)?;
            return Ok(!running.is_empty());
        }
        let containers = docker
            .compose()
            .ps()
            .project(compose.project)
            .all()
            .list()
            .await
            .map_err(|e| e.to_string())?;
        return Ok(!containers.is_empty() && compose_state(&containers) == ComposeState::Up);
    }
    let name = container_name(service.id);
    let out = docker
        .containers()
        .ps()
        .filter(ContainerFilter::name(format!("^/{name}$")))
        .format("{{.State}}")
        .run()
        .await
        .map_err(|e| e.to_string())?;
    Ok(out.stdout.trim() == "running")
}
