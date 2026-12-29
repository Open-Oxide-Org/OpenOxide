//! Containers still attached to a Docker network that no longer exists, which Docker then refuses to
//! start. Recreating them attaches them to the current network; volumes are never removed.

use os::docker::DockerCli;
use os::exec::ExecError;

use super::plan::ComposePlan;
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
pub(crate) async fn recreate_on_current_network(docker: &DockerCli, plan: &ComposePlan) -> Result<(), ExecError> {
    let compose = docker.compose();
    let up = || {
        compose
            .up()
            .project(&plan.project)
            .file(&plan.file)
            .env_file(&plan.env_path)
            .detach()
    };
    match up().run().await {
        Err(ExecError::CommandFailed { stderr, .. }) if is_stale_network_error(&stderr) => {
            up().force_recreate().run().await.map(drop)
        }
        result => result.map(drop),
    }
}
