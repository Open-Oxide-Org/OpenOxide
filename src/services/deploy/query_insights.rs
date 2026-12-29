//! What a freshly deployed database still needs before it can report slow queries.

use std::collections::BTreeMap;

use os::docker::DockerCli;
use os::docker::query::{ContainerFilter, ContainerStatus};

use crate::jobs::deploy_log::DeployLog;

const SWARM_SERVICE_LABEL: &str = "com.docker.swarm.service.name";

async fn enable_statements(docker: &DockerCli, container: &str, env: &BTreeMap<String, String>, log: &mut DeployLog) {
    log.step("Enabling query statistics").await;
    if let Err(error) = host_tasks::create_statements_extension(docker, container, env).await {
        warn(log, &error).await;
    }
}

/// Creates `pg_stat_statements` for a Swarm service, whose task has to run on this Docker host.
/// The database is already serving, so every failure is only a warning.
pub(super) async fn enable_swarm_statements(
    docker: &DockerCli,
    service: &str,
    env: &BTreeMap<String, String>,
    log: &mut DeployLog,
) {
    let tasks = docker
        .containers()
        .ps()
        .filter(ContainerFilter::Status(ContainerStatus::Running))
        .filter(ContainerFilter::label(SWARM_SERVICE_LABEL, service))
        .list()
        .await;
    match tasks.map(|tasks| tasks.into_iter().next()) {
        Ok(Some(task)) => enable_statements(docker, &task.id, env, log).await,
        Ok(None) => warn(log, "the database task runs on another Swarm node").await,
        Err(error) => warn(log, &error.to_string()).await,
    }
}

async fn warn(log: &mut DeployLog, reason: &str) {
    log.step(format!(
        "Warning: query statistics (pg_stat_statements) were not enabled: {reason}"
    ))
    .await;
}
