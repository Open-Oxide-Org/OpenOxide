use crate::prelude::*;
use crate::runtime::stream::follow;
use crate::services::deploy::common::write_file;
use crate::services::deploy::image::push_logged;
use crate::tasks::deploy::compose::{
    ComposeState, ControlServer, RolloutPhase, SWARM_DEFAULT_MONITOR_NS, SWARM_MIN_UPDATE_TIMEOUT_MS,
    SWARM_UPDATE_TIMEOUT_BUFFER_MS, StackImages, StackTarget,
};
use os::docker::core::types::{LocalNodeState, NodeAvailability, UpdateState};
use os::docker::query::filter::ContainerFilter;
use os::docker::{ComposeContainer, DockerCli};
use os::exec::ExecError;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// A container that exited cleanly is a finished one-off job, not a failure.
pub fn compose_state(containers: &[ComposeContainer]) -> ComposeState {
    let (mut starting, mut running) = (false, false);
    for container in containers {
        let finished = container.state == "exited" && container.exit_code == 0;
        let broken = matches!(container.state.as_str(), "dead" | "restarting")
            || (container.state == "exited" && !finished)
            || container.health == "unhealthy";
        if broken {
            return ComposeState::Failed(format!(
                "{} is {} (exit code {}, health {:?})",
                container.service, container.state, container.exit_code, container.health
            ));
        }
        running |= !finished;
        starting |= !finished && (container.state != "running" || container.health == "starting");
    }
    match starting {
        true => ComposeState::Starting,
        false if running || containers.is_empty() => ComposeState::Up,
        false => ComposeState::Finished,
    }
}

/// A container still attached to a Docker network that no longer exists.
pub fn is_stale_network_error(message: &str) -> bool {
    let attaching =
        message.contains("failed to set up container networking") || message.contains("Could not attach to network");
    let words: Vec<&str> = message.split_whitespace().collect();
    words.windows(4).any(|words| {
        let [subject, network, not, found] = words else {
            return false;
        };
        // Outside an attach failure only an id is trusted: a missing named network is a config error.
        let is_id = network.len() >= 12 && network.chars().all(|c| c.is_ascii_hexdigit());
        *subject == "network" && *not == "not" && found.starts_with("found") && (attaching || is_id)
    })
}

/// `batches * monitor + (batches - 1) * delay`, defaults as in Dokploy (parallelism 1, monitor 30s).
pub fn rollout_phase_ms(phase: Option<&RolloutPhase>, replicas: u64) -> u64 {
    let parallelism = phase.and_then(|c| c.parallelism).unwrap_or(1);
    let batches = if parallelism == 0 {
        1
    } else {
        replicas.max(1).div_ceil(parallelism).max(1)
    };
    let monitor_ms = phase.and_then(|c| c.monitor_ns).unwrap_or(SWARM_DEFAULT_MONITOR_NS) / 1_000_000;
    let delay_ms = phase.and_then(|c| c.delay_ns).unwrap_or(0) / 1_000_000;
    batches * monitor_ms + (batches - 1) * delay_ms
}

/// Update phase + rollback phase + buffer, never below ten minutes.
pub fn rollout_window_ms(update: Option<&RolloutPhase>, rollback: Option<&RolloutPhase>, replicas: u64) -> u64 {
    let calculated =
        rollout_phase_ms(update, replicas) + rollout_phase_ms(rollback, replicas) + SWARM_UPDATE_TIMEOUT_BUFFER_MS;
    calculated.max(SWARM_MIN_UPDATE_TIMEOUT_MS)
}

/// `"<summary>[: <message>][. Latest task failure: <failure>]"`.
pub fn swarm_failure_message(state: &UpdateState, message: Option<&str>, task_failure: Option<&str>) -> String {
    let mut out = match state {
        UpdateState::RollbackCompleted => "Swarm service update rolled back",
        UpdateState::RollbackPaused => "Swarm service rollback paused",
        _ => "Swarm service update paused",
    }
    .to_owned();
    if let Some(message) = message.filter(|m| !m.is_empty()) {
        out.push_str(&format!(": {message}"));
    }
    if let Some(failure) = task_failure.filter(|f| !f.is_empty()) {
        out.push_str(&format!(". Latest task failure: {failure}"));
    }
    out
}

/// The Swarm service names (`{stack}_{service}`) of a deployed stack.
pub async fn stack_services(docker: &DockerCli, stack: &str) -> Result<Vec<String>, ExecError> {
    let out = docker.stacks().services(stack).format("{{.Name}}").run().await?;
    Ok(out
        .stdout
        .lines()
        .map(str::trim)
        // The CLI's notice for an empty stack is on stderr, which some transports merge into stdout.
        .filter(|line| !line.is_empty() && !line.starts_with("Nothing found in stack:"))
        .map(str::to_string)
        .collect())
}

/// Restarts every task in place, as `compose restart` does for containers. Swarm rolls the services
/// on its own; waiting for each would outlast the request.
pub async fn restart_stack(docker: &DockerCli, stack: &str) -> Result<(), ExecError> {
    for name in stack_services(docker, stack).await? {
        docker.services().update(name).force().detach().run().await?;
    }
    Ok(())
}

/// Whether the Swarm stack of a project that now runs under `docker compose` is still there. A host
/// outside a Swarm has none.
pub async fn has_stack(docker: &DockerCli, stack: &str) -> Result<bool, String> {
    let services = match stack_services(docker, stack).await {
        Ok(services) => services,
        Err(error) if error.to_string().to_lowercase().contains("not a swarm manager") => return Ok(false),
        Err(error) => return Err(format!("Could not check for the Swarm stack {stack}: {error}")),
    };
    let prefix = format!("{stack}_");
    Ok(services.iter().any(|name| name.starts_with(&prefix)))
}

/// Removes a stack and waits for its tasks, whose network has the same name as the project's.
pub async fn remove_stack(docker: &DockerCli, stack: &str) -> Result<(), String> {
    docker
        .stacks()
        .remove(stack)
        .run()
        .await
        .map_err(|e| format!("docker stack rm failed: {e}"))?;
    // Swarm tears down tasks and networks after the command returns.
    let prefix = format!("{stack}_");
    let mut left = String::new();
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let listed = docker
            .containers()
            .ps()
            .filter(ContainerFilter::Label(
                "com.docker.stack.namespace".into(),
                stack.to_string(),
            ))
            .format("{{.Names}}")
            .run()
            .await;
        match listed {
            Ok(out) if !out.stdout.lines().any(|name| name.trim().starts_with(&prefix)) => return Ok(()),
            Ok(_) => left = "its tasks are still running".to_string(),
            Err(error) => left = format!("its tasks could not be listed ({error})"),
        }
    }
    Err(format!("The Swarm stack {stack} was removed, but after 30s {left}."))
}

/// Refuses a server whose Docker is in no cluster. Creating one here would start a second, one-node
/// cluster beside the one the panel recorded.
pub fn require_member(name: &str, recorded: bool, active: bool, state: &str) -> Result<(), String> {
    if active {
        return Ok(());
    }
    Err(if recorded {
        format!(
            "{name} dropped out of its cluster: Docker reports Swarm as {state}. Nothing was changed. Join it to the cluster again from the Swarm page, then redeploy."
        )
    } else {
        format!(
            "{name} is not in a Swarm. Create or join a cluster from the Swarm page, or run this service standalone."
        )
    })
}

pub(crate) async fn preflight(
    docker: &DockerCli,
    control: &ControlServer,
    target: Option<&StackTarget>,
) -> Result<(), String> {
    let info = docker.swarm().inspect().await.map_err(|e| e.to_string())?;
    let state = match info.local_node_state.as_str() {
        "" => LocalNodeState::Inactive.to_string(),
        state => state.to_string(),
    };
    let active = state.parse() == Ok(LocalNodeState::Active);
    require_member(&control.name, control.recorded, active, &state)?;
    if !info.control_available {
        return Err(format!(
            "{} is not a Swarm manager, so it cannot deploy to the cluster.",
            control.name
        ));
    }
    emit::step(format!("Control: {} (manager) runs the stack commands", control.name));

    let Some(target) = target else {
        return Ok(());
    };
    let failed = |e: ExecError| e.to_string();
    let listed = docker.nodes().list().run_json().await.map_err(failed)?;
    let ids: Vec<String> = listed.into_iter().map(|node| node.id).collect();
    let nodes = docker.nodes().inspect_all(&ids).await.map_err(failed)?;
    let name = &target.name;
    let node = nodes
        .iter()
        .find(|node| node.id == target.node_id)
        .ok_or_else(|| format!("{name} is no longer in this cluster. Sync its cluster or join it again."))?;
    if node.status.state != "ready" {
        return Err(format!(
            "{name} is not ready in the cluster. Bring it back online first."
        ));
    }
    let availability = node.spec.availability.parse().unwrap_or(NodeAvailability::Active);
    if !matches!(availability, NodeAvailability::Active) {
        return Err(format!(
            "{name} is drained or paused and takes no new tasks. Set it to Active first."
        ));
    }
    emit::step(format!(
        "Target: {name} (node {}) runs the services without their own placement constraints",
        node.description.hostname
    ));
    Ok(())
}

pub(crate) async fn build_images(docker: &DockerCli, build: &StackImages) -> Result<(), String> {
    if build.single_node_only {
        let nodes = docker.nodes().list().run_json().await.map_err(|e| e.to_string())?;
        if nodes.len() > 1 {
            return Err(
                "This stack builds images and its cluster has more than one node, but the service has no \
                        registry to share them through. Select a registry for the service, or replace `build:` \
                        with an image every node can pull."
                    .to_string(),
            );
        }
    }
    write_file(&ctx::os().cli(), &build.override_file, build.override_yaml.expose()).await?;

    let names: Vec<&str> = build.images.iter().map(|(name, _)| name.as_str()).collect();
    emit::step(format!("Building images for {}", names.join(", ")));
    let cancel = CancellationToken::new();
    let compose = docker.compose();
    follow(|sender| {
        // Each `file` goes ahead of the last, and the first on the command line anchors build paths.
        let mut command = compose
            .build()
            .project(&build.files.project)
            .env_file(&build.files.env_path)
            .file(&build.override_file)
            .file(&build.files.file)
            .cancel_with(cancel.clone());
        if build.pull {
            command = command.pull();
        }
        command.stream(sender)
    })
    .await
    .map_err(|e| format!("docker compose build failed: {e}"))?;

    if build.push {
        for (_, name) in &build.images {
            emit::step(format!("Pushing {name} so every node can pull it"));
            push_logged(docker, name).await?;
        }
    }
    Ok(())
}
