//! Start, stop and restart for compose projects and stacks.

use std::time::Duration;

use os::docker::DockerCli;

use crate::prelude::*;
use crate::services::deploy::compose::{is_stale_network_error, restart_stack, stack_services};
use crate::services::deploy::up::recreate;
use crate::tasks::deploy::compose::ComposeFiles;
use crate::tasks::deploy::lifecycle::{ComposeAction, LifecycleReport, LifecycleTarget};

pub(crate) async fn run(target: LifecycleTarget) -> Result<LifecycleReport, String> {
    let docker = ctx::docker();
    match target {
        LifecycleTarget::Compose {
            files,
            action,
            recreate_secs,
        } => compose(&docker, &files, action, Duration::from_secs(recreate_secs.into())).await,
        LifecycleTarget::RestartStack { stack } => {
            emit::step(format!("Restarting the services of {stack}"));
            restart_stack(&docker, &stack)
                .await
                .map(|()| LifecycleReport::Done)
                .map_err(|error| error.to_string())
        }
        LifecycleTarget::Scale { stack, replicas } => scale(&docker, &stack, replicas).await,
    }
}

async fn scale(docker: &DockerCli, stack: &str, replicas: u32) -> Result<LifecycleReport, String> {
    let name = format!("{stack}_app");
    let deployed = stack_services(docker, stack).await.map_err(|error| error.to_string())?;
    if !deployed.contains(&name) {
        return Ok(LifecycleReport::NotDeployed);
    }
    emit::step(format!("Scaling {name} to {replicas}"));
    docker
        .services()
        .scale()
        .service(&name, replicas)
        .detach()
        .run()
        .await
        .map(|_| LifecycleReport::Done)
        .map_err(|error| error.to_string())
}

async fn compose(
    docker: &DockerCli,
    files: &ComposeFiles,
    action: ComposeAction,
    limit: Duration,
) -> Result<LifecycleReport, String> {
    let attempt = async || {
        let compose = docker.compose();
        match action {
            ComposeAction::Start => {
                let start = compose.start().project(&files.project);
                start.file(&files.file).env_file(&files.env_path).run().await
            }
            ComposeAction::Restart => {
                let restart = compose.restart(Vec::<String>::new()).project(&files.project);
                restart.file(&files.file).env_file(&files.env_path).run().await
            }
        }
    };

    if !has_stale_network_container(docker, files).await {
        match attempt().await {
            Ok(_) => return Ok(LifecycleReport::Done),
            // Compose may report a dependency failure instead of the daemon's network error.
            Err(error)
                if !is_stale_network_error(&error.to_string()) && !has_stale_network_container(docker, files).await =>
            {
                return Err(error.to_string());
            }
            Err(_) => {}
        }
    }

    emit::step("Containers are attached to a deleted Docker network; recreating them (volumes are kept)");
    let failed = |error: String| {
        format!(
            "containers are attached to a deleted Docker network, \
             and recreating them with docker compose up failed: {error}"
        )
    };
    recreate(docker, files, limit).await.map_err(failed)?;
    // `up` leaves healthy containers running, which a restart was asked to cycle.
    if action == ComposeAction::Restart {
        attempt().await.map_err(|error| failed(error.to_string()))?;
    }
    Ok(LifecycleReport::Recreated)
}

/// Whether a stopped container of the project last failed to start on a deleted network. A container
/// that cannot be listed or read counts as no, leaving the operation itself to report the problem.
pub async fn has_stale_network_container(docker: &DockerCli, files: &ComposeFiles) -> bool {
    let compose = docker.compose();
    let ps = compose
        .ps()
        .project(&files.project)
        .file(&files.file)
        .env_file(&files.env_path)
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
