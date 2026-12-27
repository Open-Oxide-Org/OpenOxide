//! Compose services of type `STACK`, which run as Swarm services rather than containers.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use os::docker::core::types::NodeAvailability;
use os::docker::error::{DockerObject, is_missing, message_is_missing};
use os::docker::query::filter::ContainerFilter;
use os::docker::{DockerCli, TaskState};
use os::exec::ExecError;
use serde_json::Value;
use serde_yaml_ng::{Mapping, Value as Yaml};
use tokio::time::Instant;

use super::error::DeployError;
use super::plan::ComposePlan;
use super::retry;
use super::secrets::parse_env_pairs;
use super::swarm::converge::{
    DEFAULT_POLL_INTERVAL_MS, ServiceSnapshot, UpdateState, failure_message, update_timeout_ms,
};
use super::swarm::execute::ensure_member;
use super::swarm::rollout::{self, Task};
use super::swarm::settings::UpdateConfig;
use crate::jobs::deploy_log::DeployLog;
use crate::services::swarm::{self, ClusterRoute, NodeState, PlacementTarget};

/// Every service has to stay converged this long, so a task that starts and dies is not a success.
const SETTLED_POLLS: u32 = 5;
/// Swarm ignores `depends_on`, so a service may fail a few times while what it needs comes up.
const MAX_FAILED_TASKS: usize = 5;
/// Polls a service may stay unplaceable, or without any task left to run, before it is given up.
const STUCK_POLLS: u32 = 8;

/// Refuses, before anything is written, a control server that cannot deploy stacks and a target
/// node that would leave every task pending.
pub(super) async fn preflight(docker: &DockerCli, cluster: &ClusterRoute, log: &mut DeployLog) -> Result<(), String> {
    let control = &cluster.control;
    let status = swarm::status(docker).await?;
    ensure_member(control, &status)?;
    if !status.manager {
        return Err(format!(
            "{} is not a Swarm manager, so it cannot deploy to the cluster.",
            control.name
        ));
    }
    log.step(format!("Control: {} (manager) runs the stack commands", control.name))
        .await;

    let PlacementTarget::Node { server, node_id } = &cluster.target else {
        return Ok(());
    };
    let nodes = swarm::nodes(docker, status.node_id.as_deref()).await?;
    let name = &server.name;
    let node = nodes
        .iter()
        .find(|node| node.id == *node_id)
        .ok_or_else(|| format!("{name} is no longer in this cluster. Sync its cluster or join it again."))?;
    if !matches!(node.status, NodeState::Ready) {
        return Err(format!(
            "{name} is not ready in the cluster. Bring it back online first."
        ));
    }
    if !matches!(node.availability, NodeAvailability::Active) {
        return Err(format!(
            "{name} is drained or paused and takes no new tasks. Set it to Active first."
        ));
    }
    log.step(format!(
        "Target: {name} (node {}) runs the services without their own placement constraints",
        node.hostname
    ))
    .await;
    Ok(())
}

/// A second compose file that pins every service declaring no placement constraints to `node_id`,
/// with the names of those services; `None` when each one already has its own.
pub(super) fn placement_override(yaml: &str, node_id: &str) -> Result<Option<(String, Vec<String>)>, String> {
    let unreadable = |error: serde_yaml_ng::Error| format!("The compose file could not be read: {error}");
    let mut document: Yaml = serde_yaml_ng::from_str(yaml).map_err(unreadable)?;
    document.apply_merge().map_err(unreadable)?;
    let services = document
        .get("services")
        .and_then(Yaml::as_mapping)
        .ok_or("The compose file declares no services.")?;

    let entry = |key: &str, value: Yaml| Yaml::Mapping(Mapping::from_iter([(Yaml::from(key), value)]));
    let pinned = entry(
        "deploy",
        entry(
            "placement",
            entry(
                "constraints",
                Yaml::Sequence(vec![format!("node.id == {node_id}").into()]),
            ),
        ),
    );
    let mut names = Vec::new();
    let mut overrides = Mapping::new();
    for (name, service) in services {
        let constrained = service
            .get("deploy")
            .and_then(|deploy| deploy.get("placement"))
            .and_then(|placement| placement.get("constraints"))
            .and_then(Yaml::as_sequence)
            .is_some_and(|constraints| !constraints.is_empty());
        if !constrained {
            names.extend(name.as_str().map(str::to_string));
            overrides.insert(name.clone(), pinned.clone());
        }
    }
    if overrides.is_empty() {
        return Ok(None);
    }
    let mut file = Mapping::new();
    // `stack deploy` refuses to merge files that name different versions.
    if let Some(version) = document.get("version") {
        file.insert("version".into(), version.clone());
    }
    file.insert("services".into(), Yaml::Mapping(overrides));
    let yaml = serde_yaml_ng::to_string(&file).map_err(unreadable)?;
    Ok(Some((yaml, names)))
}

/// The `.env` text as process variables.
pub fn stack_env(env_file: &str) -> Vec<(String, String)> {
    parse_env_pairs(env_file)
        .into_iter()
        .filter(|(key, _)| {
            key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .collect()
}

/// Removes the stack left behind when a service switches to `docker compose`, whose network has the
/// same name. A host outside a Swarm has none.
pub(super) async fn remove_previous(docker: &DockerCli, stack: &str, log: &mut DeployLog) -> Result<(), String> {
    let prefix = format!("{stack}_");
    let belongs = |names: &[String]| names.iter().any(|name| name.starts_with(&prefix));
    let services = match stack_services(docker, stack).await {
        Ok(services) => services,
        Err(error) if error.to_string().to_lowercase().contains("not a swarm manager") => return Ok(()),
        Err(error) => return Err(format!("Could not check for the Swarm stack {stack}: {error}")),
    };
    if !belongs(&services) {
        return Ok(());
    }
    log.step(format!("Removing the Swarm stack {stack}")).await;
    docker
        .stacks()
        .remove(stack)
        .run()
        .await
        .map_err(|e| format!("docker stack rm failed: {e}"))?;
    // Swarm tears down tasks and networks after the command returns.
    let mut left = String::new();
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        match stack_containers(docker, stack, None).await {
            Ok(names) if !belongs(&names) => return Ok(()),
            Ok(_) => left = "its tasks are still running".to_string(),
            Err(error) => left = format!("its tasks could not be listed ({error})"),
        }
    }
    Err(format!("The Swarm stack {stack} was removed, but after 30s {left}."))
}

/// `docker compose up` reuses an existing container as-is, so one still attached to a network that
/// was deleted and recreated under the same name fails with this daemon error.
pub fn is_stale_network_error(message: &str) -> bool {
    message.contains("Could not attach to network") && message.contains("not found")
}

/// A locally built image exists on the manager only, so other nodes could not start its tasks.
pub(super) async fn require_single_node(docker: &DockerCli) -> Result<(), String> {
    if swarm::nodes(docker, None).await?.len() > 1 {
        return Err(
            "This stack builds images and its cluster has more than one node, but the service has no \
                    registry to share them through. Select a registry for the service, or replace `build:` \
                    with an image every node can pull."
                .to_string(),
        );
    }
    Ok(())
}

/// `overrides` are compose files merged over the plan's, in order.
pub(super) async fn deploy(
    docker: &DockerCli,
    plan: &ComposePlan,
    overrides: &[String],
    log: &mut DeployLog,
) -> Result<(), String> {
    // Containers and networks left by `docker compose` would clash with the stack's.
    docker
        .compose()
        .down()
        .project(&plan.project)
        .run()
        .await
        .map_err(|e| format!("docker compose down failed: {e}"))?;
    let before = observe_previous(docker, &plan.project)
        .await
        .map_err(|e| format!("Could not read the stack's current state: {e}"))?;
    log.step(format!("Running docker stack deploy {}", plan.project)).await;
    let mut deploy = docker.stacks().deploy(&plan.project).compose_file(&plan.file);
    for file in overrides {
        deploy = deploy.compose_file(file);
    }
    let mut deploy = deploy.prune().with_registry_auth().flags(plan.command.iter().cloned());
    for (key, value) in stack_env(&plan.env_file) {
        deploy = deploy.env(key, value);
    }
    let out = deploy
        .run()
        .await
        .map_err(|e| format!("docker stack deploy failed: {e}"))?;
    log.output(&out.stdout);
    log.output(&out.stderr);

    let converged = wait(docker, &plan.project, before, log).await;

    log.step("Service status").await;
    match docker.stacks().services(&plan.project).run().await {
        Ok(out) => log.output(&out.stdout),
        Err(error) => log.output(&format!("Could not read service status: {error}")),
    }
    converged?;
    log.step("Stack deployed and every service converged").await;
    Ok(())
}

/// What a service of the stack looked like before this deployment.
#[derive(Default)]
struct Before {
    update_started_at: Option<String>,
    task_ids: BTreeSet<String>,
}

async fn observe_previous(docker: &DockerCli, stack: &str) -> Result<BTreeMap<String, Before>, String> {
    let mut before = BTreeMap::new();
    let names = stack_services(docker, stack)
        .await
        .map_err(|e| format!("docker stack services failed: {e}"))?;
    for name in names {
        // A service removed since the listing has no previous state; any other failure is unknown state.
        let raw = match docker.services().inspect_raw(&name).await {
            Ok(raw) => raw,
            Err(error) if is_missing(&error, DockerObject::Service, &name) => continue,
            Err(error) => return Err(format!("docker service inspect of {name} failed: {error}")),
        };
        let update_started_at = ServiceSnapshot::from_inspect(first(&raw)).update_started_at;
        let tasks = match rollout::tasks(docker, &name).await {
            Ok(tasks) => tasks,
            Err(error) if message_is_missing(&error, DockerObject::Service, &name) => continue,
            Err(error) => return Err(error),
        };
        let task_ids = tasks.into_iter().map(|task| task.id).collect();
        before.insert(
            name,
            Before {
                update_started_at,
                task_ids,
            },
        );
    }
    Ok(before)
}

fn first(inspect: &Value) -> &Value {
    inspect.get(0).unwrap_or(inspect)
}

/// How long `docker service inspect` says a rollout of this service may take.
fn rollout_timeout(spec: &Value, replicas: u64) -> u64 {
    let config = |key: &str| {
        spec.get(key).map(|config| UpdateConfig {
            parallelism: config["Parallelism"].as_u64(),
            delay: config["Delay"].as_u64(),
            monitor: config["Monitor"].as_u64(),
            ..UpdateConfig::default()
        })
    };
    update_timeout_ms(
        config("UpdateConfig").as_ref(),
        config("RollbackConfig").as_ref(),
        replicas,
    )
}

#[derive(Default)]
struct Watched {
    failed: BTreeSet<String>,
    stuck: u32,
    last_error: Option<String>,
}

/// One poll of one service.
struct Health {
    converged: bool,
    summary: String,
    /// Why waiting longer is pointless.
    fatal: Option<String>,
    timeout_ms: u64,
}

async fn health(docker: &DockerCli, name: &str, before: &Before, watched: &mut Watched) -> Result<Health, String> {
    let raw = retry::transient(|| async { docker.services().inspect_raw(name).await })
        .await
        .map_err(|source| DeployError::NamedServiceInspect {
            name: name.to_string(),
            source,
        })?;
    let inspect = first(&raw);
    let spec = &inspect["Spec"];
    let snapshot = ServiceSnapshot::from_inspect(inspect);
    // A failed state left by an earlier deployment says nothing about this one.
    let state = snapshot
        .update_state
        .as_deref()
        .map(UpdateState::parse)
        .filter(|_| before.update_started_at.is_none() || before.update_started_at != snapshot.update_started_at);

    let tasks = rollout::tasks(docker, name).await.unwrap_or_default();
    for task in &tasks {
        if matches!(
            TaskState::parse(&task.current_state),
            TaskState::Failed | TaskState::Rejected
        ) && !before.task_ids.contains(&task.id)
        {
            watched.failed.insert(task.id.clone());
            let error = task.error.trim();
            if !error.is_empty() {
                watched.last_error = Some(error.to_string());
            }
        }
    }
    let wanted: Vec<&Task> = tasks
        .iter()
        .filter(|task| task.desired_state.eq_ignore_ascii_case("running"))
        .collect();
    let running = wanted
        .iter()
        .filter(|task| TaskState::parse(&task.current_state) == TaskState::Running)
        .count() as u64;
    let completed = tasks
        .iter()
        .filter(|task| TaskState::parse(&task.current_state) == TaskState::Complete)
        .map(|task| task.name.as_str())
        .collect::<BTreeSet<_>>()
        .len() as u64;

    let mode = &spec["Mode"];
    let replicas = mode["Replicated"]["Replicas"]
        .as_u64()
        .or_else(|| mode["ReplicatedJob"]["TotalCompletions"].as_u64());
    // These may finish and stay finished, such as a migration.
    let may_complete = mode.get("ReplicatedJob").is_some()
        || mode.get("GlobalJob").is_some()
        || matches!(
            spec["TaskTemplate"]["RestartPolicy"]["Condition"].as_str(),
            Some("none" | "on-failure")
        );
    let done = if may_complete { completed } else { 0 };
    let all_running = running == wanted.len() as u64;
    let enough = match replicas {
        Some(replicas) if may_complete => all_running && running + done >= replicas,
        Some(replicas) => all_running && running == replicas,
        None => all_running && running + done > 0,
    };
    let in_progress = state.as_ref().is_some_and(UpdateState::is_in_progress);
    let converged = enough && !in_progress;

    let count = match replicas {
        Some(replicas) => format!("{running}/{replicas}"),
        None => format!("{running}/{}", wanted.len()),
    };
    let mut summary = format!("{name}: {count} tasks running");
    if done > 0 {
        summary.push_str(&format!(", {done} completed"));
    }

    let unplaceable = wanted.iter().find(|task| task.error.contains("no suitable node"));
    let gave_up = wanted.is_empty() && !watched.failed.is_empty() && !in_progress;
    if !converged && (unplaceable.is_some() || gave_up) {
        watched.stuck += 1;
    } else {
        watched.stuck = 0;
    }
    if let Some(task) = unplaceable {
        watched.last_error = Some(task.error.trim().to_string());
    }

    let fatal = match &state {
        Some(state) if state.is_failure() => Some(failure_message(
            state,
            snapshot.update_message.as_deref(),
            watched.last_error.as_deref(),
        )),
        _ if converged => None,
        _ if watched.failed.len() >= MAX_FAILED_TASKS || watched.stuck >= STUCK_POLLS => Some(format!(
            "{count} tasks running, {} failed. Last task error: {}",
            watched.failed.len(),
            watched.last_error.as_deref().unwrap_or("none reported")
        )),
        _ => None,
    };
    if !converged && let Some(error) = &watched.last_error {
        summary.push_str(&format!(" (last task error: {error})"));
    }

    Ok(Health {
        converged,
        summary,
        fatal,
        timeout_ms: rollout_timeout(spec, replicas.unwrap_or(1)),
    })
}

/// Blocks until every service of the stack runs its tasks, naming the ones that do not.
async fn wait(
    docker: &DockerCli,
    stack: &str,
    before: BTreeMap<String, Before>,
    log: &mut DeployLog,
) -> Result<(), String> {
    let names = stack_services(docker, stack)
        .await
        .map_err(|e| format!("docker stack services failed: {e}"))?;
    if names.is_empty() {
        return Err(format!("The stack {stack} has no services after the deploy."));
    }
    let fresh = Before::default();
    let mut watched: BTreeMap<&str, Watched> = BTreeMap::new();
    let (started, mut settled, mut reported) = (Instant::now(), 0, String::new());

    loop {
        let (mut fatal, mut waiting, mut summaries) = (Vec::new(), Vec::new(), Vec::new());
        let mut timeout_ms = 0;
        for name in &names {
            let previous = before.get(name).unwrap_or(&fresh);
            let health = health(docker, name, previous, watched.entry(name).or_default()).await?;
            timeout_ms = timeout_ms.max(health.timeout_ms);
            if let Some(reason) = health.fatal {
                fatal.push(format!("{name}: {reason}"));
            }
            if !health.converged {
                waiting.push(health.summary.clone());
            }
            summaries.push(health.summary);
        }
        let progress = summaries.join("; ");
        if progress != reported {
            log.step(format!("Convergence {progress}")).await;
            reported = progress;
        }
        if !fatal.is_empty() {
            return Err(format!("The stack failed to start. {}", fatal.join("; ")));
        }
        settled = if waiting.is_empty() { settled + 1 } else { 0 };
        if settled >= SETTLED_POLLS {
            return Ok(());
        }
        if started.elapsed() >= Duration::from_millis(timeout_ms) {
            return Err(format!(
                "The stack did not converge within {} seconds. {}",
                timeout_ms / 1_000,
                waiting.join("; ")
            ));
        }
        tokio::time::sleep(Duration::from_millis(DEFAULT_POLL_INTERVAL_MS)).await;
    }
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

pub async fn stack_logs(docker: &DockerCli, stack: &str, lines: usize) -> Result<String, ExecError> {
    let mut logs = String::new();
    for name in stack_services(docker, stack).await? {
        let out = docker.services().logs(name).tail(lines.to_string()).run().await?;
        logs.push_str(&out.stdout);
        logs.push_str(&out.stderr);
    }
    Ok(logs)
}

/// Names of the running task containers on this node, of one service or the whole stack.
pub async fn stack_containers(
    docker: &DockerCli,
    stack: &str,
    service: Option<&str>,
) -> Result<Vec<String>, ExecError> {
    let (key, value) = match service {
        Some(service) => ("com.docker.swarm.service.name", format!("{stack}_{service}")),
        None => ("com.docker.stack.namespace", stack.to_string()),
    };
    let out = docker
        .containers()
        .ps()
        .filter(ContainerFilter::Label(key.into(), value))
        .format("{{.Names}}")
        .run()
        .await?;
    Ok(out
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect())
}

/// `docker service logs` of one Swarm service, which the manager gathers from every node. Lines are
/// prefixed `service.slot.taskid |`, which [`replica_lines`] reads.
pub async fn service_logs(docker: &DockerCli, service: &str, lines: usize) -> Result<String, ExecError> {
    let out = docker
        .services()
        .logs(service)
        .timestamps()
        .tail(lines.to_string())
        .run()
        .await?;
    Ok(out.stdout + &out.stderr)
}

/// The lines of one replica: `replica` is a slot number (`2`) or a task id (or its prefix).
pub fn replica_lines(logs: &str, replica: &str) -> String {
    let replica = replica.trim();
    if replica.is_empty() {
        return logs.to_owned();
    }
    let mut kept = String::new();
    for line in logs.lines() {
        let Some((prefix, _)) = line.split_once(" | ") else {
            continue;
        };
        // `openoxide-svc-3_app.2.abcdef |`
        let mut parts = prefix.trim().rsplitn(3, '.');
        let (task, slot) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        if slot == replica || (!task.is_empty() && task.starts_with(replica)) {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}
