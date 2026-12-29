//! Compose services of type `STACK`, which run as Swarm services rather than containers.

use os::docker::DockerCli;
use os::docker::query::filter::ContainerFilter;
use os::exec::{CommandExecutor, ExecError};
use serde_yaml_ng::{Mapping, Value as Yaml};

use super::plan::ComposePlan;
use super::rollout::Swap;
use super::rollout_task;
use super::secrets::parse_env_pairs;
use super::swarm::execute::in_cluster;
use crate::jobs::deploy_log::DeployLog;
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm::{ClusterRoute, PlacementTarget};
pub use host_tasks::stack_services;
use host_tasks::{ControlServer, DeployStack, PreflightStack, Secret, StackTarget};

/// Refuses, before anything is written, a control server that cannot deploy stacks and a target
/// node that would leave every task pending.
pub(super) async fn preflight(
    link: &ServerExecutor,
    commands: &CommandExecutor,
    cluster: &ClusterRoute,
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let control = &cluster.control;
    let target = match &cluster.target {
        PlacementTarget::Node { server, node_id } => Some(StackTarget {
            name: server.name.clone(),
            node_id: node_id.clone(),
        }),
        PlacementTarget::Anywhere => None,
    };
    let task = PreflightStack {
        control: ControlServer {
            name: control.name.clone(),
            recorded: in_cluster(control),
        },
        target,
    };
    rollout_task::step(link, commands, task, swap, log).await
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

/// Removes the stack left behind when a service switches to `docker compose`.
pub(super) async fn remove_previous(docker: &DockerCli, stack: &str) -> Result<(), String> {
    if host_tasks::has_stack(docker, stack).await? {
        host_tasks::remove_stack(docker, stack).await?;
    }
    Ok(())
}

/// `overrides` are compose files merged over the plan's, in order.
pub(super) async fn deploy(
    link: &ServerExecutor,
    commands: &CommandExecutor,
    plan: &ComposePlan,
    overrides: &[String],
    swap: &Swap,
    log: &mut DeployLog,
) -> Result<(), String> {
    let task = DeployStack {
        project: plan.project.clone(),
        file: plan.file.clone(),
        overrides: overrides.to_vec(),
        flags: plan.command.clone(),
        env: stack_env(&plan.env_file)
            .into_iter()
            .map(|(key, value)| (key, Secret::new(value)))
            .collect(),
    };
    let deployed = rollout_task::hand_over(link, commands, task, swap, log).await;
    // A host that lost the link may still be deploying.
    if deployed.is_err()
        && let Err(error) = swap.stop_host_task().await
    {
        log.step(format!("Could not stop the stack deployment on the host: {error}"))
            .await;
    }
    deployed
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
