//! `docker stack deploy` of a compose file, then waiting for every service to converge.

use crate::services::deploy::compose::{rollout_window_ms, stack_services, swarm_failure_message};
use crate::tasks::deploy::common::Secret;
use crate::tasks::deploy::compose::{RolloutPhase, SWARM_POLL_MS};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use os::docker::core::types::UpdateState;
use os::docker::error::{DockerObject, is_missing};
use os::docker::{DockerCli, TaskState, TaskSummary};
use os::exec::ExecResult;
use serde_json::Value;
use tokio::time::Instant;

use crate::prelude::*;
use crate::{DeployError, retry};

/// Every stack service has to stay converged this long, so a task that starts and dies is not a success.
const SETTLED_POLLS: u32 = 5;

/// Swarm ignores `depends_on`, so a service may fail a few times while what it needs comes up.
const MAX_FAILED_TASKS: usize = 5;

/// Polls a service may stay unplaceable, or without any task left to run, before it is given up.
const STUCK_POLLS: u32 = 8;

pub(crate) async fn deploy(
    docker: &DockerCli,
    project: &str,
    file: &str,
    overrides: &[String],
    flags: &[String],
    env: &[(String, Secret)],
) -> Result<(), String> {
    // Containers and networks left by `docker compose` would clash with the stack's.
    docker
        .compose()
        .down()
        .project(project)
        .run()
        .await
        .map_err(|e| format!("docker compose down failed: {e}"))?;
    let before = observe_previous(docker, project)
        .await
        .map_err(|e| format!("Could not read the stack's current state: {e}"))?;
    emit::step(format!("Running docker stack deploy {project}"));
    let mut deploy = docker.stacks().deploy(project).compose_file(file);
    for file in overrides {
        deploy = deploy.compose_file(file);
    }
    let mut deploy = deploy.prune().with_registry_auth().flags(flags.iter().cloned());
    for (key, value) in env {
        deploy = deploy.env(key, value.expose());
    }
    let out = deploy
        .run()
        .await
        .map_err(|e| format!("docker stack deploy failed: {e}"))?;
    emit::output(&out.stdout);
    emit::output(&out.stderr);

    let converged = wait(docker, project, before).await;

    emit::step("Service status");
    match docker.stacks().services(project).run().await {
        Ok(out) => emit::output(&out.stdout),
        Err(error) => emit::log(format!("Could not read service status: {error}")),
    }
    converged?;
    emit::step("Stack deployed and every service converged");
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
        let update_started_at = text(first(&raw), "/UpdateStatus/StartedAt");
        let tasks = match tasks(docker, &name).await {
            Ok(tasks) => tasks,
            Err(error) if is_missing(&error, DockerObject::Service, &name) => continue,
            Err(error) => return Err(format!("docker service ps failed: {error}")),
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

fn text(inspect: &Value, pointer: &str) -> Option<String> {
    inspect.pointer(pointer).and_then(Value::as_str).map(str::to_owned)
}

async fn tasks(docker: &DockerCli, service: &str) -> ExecResult<Vec<TaskSummary>> {
    docker.services().ps(service).no_trunc().run_json().await
}

/// How long `docker service inspect` says a rollout of this service may take.
fn rollout_timeout(spec: &Value, replicas: u64) -> u64 {
    let phase = |key: &str| {
        spec.get(key).map(|config| RolloutPhase {
            parallelism: config["Parallelism"].as_u64(),
            delay_ns: config["Delay"].as_u64(),
            monitor_ns: config["Monitor"].as_u64(),
        })
    };
    rollout_window_ms(
        phase("UpdateConfig").as_ref(),
        phase("RollbackConfig").as_ref(),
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
    let started_at = text(inspect, "/UpdateStatus/StartedAt");
    // A failed state left by an earlier deployment says nothing about this one.
    let state = text(inspect, "/UpdateStatus/State")
        .map(|state| UpdateState::parse(&state))
        .filter(|_| before.update_started_at.is_none() || before.update_started_at != started_at);

    let tasks = tasks(docker, name).await.unwrap_or_default();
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
    let wanted: Vec<&TaskSummary> = tasks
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
        Some(state) if state.is_failure() => Some(swarm_failure_message(
            state,
            text(inspect, "/UpdateStatus/Message").as_deref(),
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
async fn wait(docker: &DockerCli, stack: &str, before: BTreeMap<String, Before>) -> Result<(), String> {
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
            emit::step(format!("Convergence {progress}"));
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
        tokio::time::sleep(Duration::from_millis(SWARM_POLL_MS)).await;
    }
}
