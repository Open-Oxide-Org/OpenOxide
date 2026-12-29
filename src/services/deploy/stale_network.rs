//! Containers still attached to a Docker network that no longer exists, which Docker then refuses to
//! start. Recreating them attaches them to the current network; volumes are never removed.

use std::time::Duration;

use os::docker::DockerCli;

use super::execute::compose_files;
use super::plan::ComposePlan;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host::Host;
pub use host_tasks::is_stale_network_error;

/// Whether a stopped container of the project last failed to start on a deleted network. A container
/// that cannot be listed or read counts as no, leaving the operation itself to report the problem.
pub(crate) async fn has_stale_network_container(docker: &DockerCli, plan: &ComposePlan) -> bool {
    let compose = docker.compose();
    let ps = compose
        .ps()
        .project(&plan.project)
        .file(&plan.file)
        .env_file(&plan.env_path)
        .all()
        .quiet();
    let Ok(listed) = ps.run().await else {
        return false;
    };
    for id in listed.stdout.lines().map(str::trim).filter(|id| !id.is_empty()) {
        if let Ok(container) = docker.containers().inspect(id).await
            && !container.state.running
            && is_stale_network_error(&container.state.error)
        {
            return true;
        }
    }
    false
}

/// `docker compose up -d`, forcing the recreation where Compose would reuse the stale containers.
/// Gives up after `limit`.
pub(crate) async fn recreate_on_current_network(
    executor: &ServerExecutor,
    plan: &ComposePlan,
    limit: Duration,
) -> Result<(), String> {
    Host::over(Some(executor), &executor.builders(limit))
        .deploy()
        .recreate_compose(compose_files(plan), u32::try_from(limit.as_secs()).unwrap_or(u32::MAX))
        .await
        .map_err(String::from)
}
