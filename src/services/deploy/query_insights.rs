//! What a freshly deployed database still needs before it can report slow queries.

use std::collections::BTreeMap;
use std::time::Duration;

use os::database::{PgIsReadyBuilder, PsqlBuilder};
use os::docker::DockerCli;
use os::docker::query::{ContainerFilter, ContainerStatus};

use crate::jobs::deploy_log::DeployLog;

const CREATE_EXTENSION: &str = "CREATE EXTENSION IF NOT EXISTS pg_stat_statements";
/// Over TCP, because the server that initialises an empty data directory listens on its socket only.
const HOST: &str = "127.0.0.1";
const READY_ATTEMPTS: u32 = 30;
const READY_POLL: Duration = Duration::from_secs(2);
const SWARM_SERVICE_LABEL: &str = "com.docker.swarm.service.name";

/// Creates `pg_stat_statements` in the service database. The database is already serving, so
/// every failure is only a warning.
pub(super) async fn enable_statements(
    docker: &DockerCli,
    container: &str,
    env: &BTreeMap<String, String>,
    log: &mut DeployLog,
) {
    log.step("Enabling query statistics").await;
    if let Err(error) = create_extension(docker, container, env).await {
        warn(log, &error).await;
    }
}

/// [`enable_statements`] for a Swarm service, whose task has to run on this Docker host.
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

async fn create_extension(docker: &DockerCli, container: &str, env: &BTreeMap<String, String>) -> Result<(), String> {
    let user = env.get("POSTGRES_USER").map_or("postgres", String::as_str);
    let database = env.get("POSTGRES_DB").map_or(user, String::as_str);
    let containers = docker.containers();

    let ready = PgIsReadyBuilder::new().host(HOST).username(user).database(database);
    let mut attempt = 1;
    while let Err(error) = containers.exec(container).run(ready.argv()).await {
        if attempt == READY_ATTEMPTS {
            return Err(format!("the database did not accept connections: {error}"));
        }
        attempt += 1;
        tokio::time::sleep(READY_POLL).await;
    }

    // No password: the image trusts loopback, and one passed here would show in the process list.
    let psql = PsqlBuilder::new()
        .no_psqlrc()
        .host(HOST)
        .username(user)
        .database(database)
        .no_password()
        .command(CREATE_EXTENSION);
    containers
        .exec(container)
        .run(psql.argv())
        .await
        .map(drop)
        .map_err(|error| error.to_string())
}
