//! Compose projects and the stacks made from them: starting, waiting for, and reporting on what
//! `docker compose` and `docker stack deploy` run.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use os::docker::core::types::UpdateState;
use os::docker::error::{DockerObject, is_missing};
use os::docker::{ComposeContainer, DockerCli, TaskState, TaskSummary};
use os::exec::{ExecError, ExecResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{HEALTHCHECK_FORMAT, STARTUP_LOG_LINES, Secret, ready_limit};
use crate::runtime::stream::follow;
use crate::{DeployError, emit, retry};

const READY_POLL: Duration = Duration::from_secs(2);
/// Consecutive good polls before a compose project counts as up.
const STABLE_POLLS: u32 = 3;
/// Every stack service has to stay converged this long, so a task that starts and dies is not a success.
const SETTLED_POLLS: u32 = 5;
/// Swarm ignores `depends_on`, so a service may fail a few times while what it needs comes up.
const MAX_FAILED_TASKS: usize = 5;
/// Polls a service may stay unplaceable, or without any task left to run, before it is given up.
const STUCK_POLLS: u32 = 8;

pub const SWARM_POLL_MS: u64 = 1_000;
pub const SWARM_DEFAULT_MONITOR_NS: u64 = 30_000_000_000;
pub const SWARM_MIN_UPDATE_TIMEOUT_MS: u64 = 10 * 60 * 1_000;
pub const SWARM_UPDATE_TIMEOUT_BUFFER_MS: u64 = 60 * 1_000;

/// The files a `docker compose` command is pointed at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComposeFiles {
    pub project: String,
    pub file: String,
    pub env_path: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ComposeState {
    Up,
    Starting,
    /// Every container exited cleanly, so nothing is running.
    Finished,
    Failed(String),
}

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

pub(super) async fn up(
    docker: &DockerCli,
    files: &ComposeFiles,
    custom: &[String],
    build: bool,
    pull: bool,
    ready_cap: Duration,
) -> Result<(), String> {
    let compose = docker.compose();
    if custom.is_empty() {
        emit::step("Running docker compose up");
        let cancel = CancellationToken::new();
        let up = || {
            let mut up = compose
                .up()
                .project(&files.project)
                .file(&files.file)
                .env_file(&files.env_path)
                .detach()
                .remove_orphans()
                .cancel_with(cancel.clone());
            // Images built from the repository would otherwise be reused from the last commit.
            if build {
                up = up.build();
            }
            if pull {
                up = up.pull_always();
            }
            up
        };
        match follow(|sender| up().stream(sender)).await {
            Err(ExecError::CommandFailed { stderr, .. }) if is_stale_network_error(&stderr) => {
                emit::step("Containers are attached to a deleted network; removing them (volumes are kept)");
                compose
                    .down()
                    .project(&files.project)
                    .file(&files.file)
                    .env_file(&files.env_path)
                    .remove_orphans()
                    .run()
                    .await
                    .map_err(|e| format!("docker compose down failed: {e}"))?;
                emit::step("Running docker compose up again");
                follow(|sender| up().stream(sender))
                    .await
                    .map_err(|e| format!("docker compose up failed: {e}"))?;
            }
            result => result.map_err(|e| format!("docker compose up failed: {e}"))?,
        }
    } else {
        emit::step(format!("Running custom command: docker compose {}", custom.join(" ")));
        let out = compose
            .custom(custom.iter().cloned())
            .project(&files.project)
            .file(&files.file)
            .env_file(&files.env_path)
            .run()
            .await
            .map_err(|e| format!("docker compose command failed: {e}"))?;
        output(&out.stdout);
        output(&out.stderr);
    }

    let up = wait_until_up(docker, files, ready_cap).await;
    report(docker, files).await;
    up?;
    emit::step("Compose stack started");
    Ok(())
}

/// A finished command's output, as lines of the log.
fn output(text: &str) {
    let text = text.trim_end();
    if !text.is_empty() {
        emit::log(text);
    }
}

async fn wait_until_up(docker: &DockerCli, files: &ComposeFiles, ready_cap: Duration) -> Result<(), String> {
    emit::step("Checking that the containers stay up");
    let mut stable = 0;
    let mut waiting_on = String::new();
    let mut limit = ready_limit("", ready_cap);
    let mut measured = BTreeSet::new();
    let mut attempt = 0;
    loop {
        let containers = docker
            .compose()
            .ps()
            .project(&files.project)
            .file(&files.file)
            .env_file(&files.env_path)
            .all()
            .list()
            .await;
        match containers {
            // A custom command may start nothing at all.
            Ok(containers) if containers.is_empty() => return Ok(()),
            Ok(containers) => {
                let state = compose_state(&containers);
                match state {
                    ComposeState::Up | ComposeState::Finished => stable += 1,
                    ComposeState::Starting => stable = 0,
                    ComposeState::Failed(reason) => return Err(format!("Health check failed: {reason}")),
                }
                if stable >= STABLE_POLLS {
                    if state == ComposeState::Finished {
                        emit::step("Every container has exited successfully; nothing is left running");
                    }
                    return Ok(());
                }
                for container in containers.iter().filter(|c| c.health == "starting") {
                    if !measured.insert(container.name.clone()) {
                        continue;
                    }
                    let out = docker
                        .containers()
                        .inspect_cmd(&container.name)
                        .format(HEALTHCHECK_FORMAT)
                        .run()
                        .await;
                    if let Ok(out) = out {
                        limit = limit.max(ready_limit(out.stdout.trim(), ready_cap));
                    }
                }
            }
            Err(error) => {
                stable = 0;
                waiting_on = format!(" docker compose ps failed: {error}");
            }
        }
        attempt += 1;
        if attempt * READY_POLL.as_secs() >= limit.as_secs() {
            return Err(format!("The containers did not become healthy in time.{waiting_on}"));
        }
        tokio::time::sleep(READY_POLL).await;
    }
}

async fn report(docker: &DockerCli, files: &ComposeFiles) {
    emit::step("Service status");
    let compose = docker.compose();
    let ps = compose
        .ps()
        .project(&files.project)
        .file(&files.file)
        .env_file(&files.env_path);
    match ps.all().run().await {
        Ok(out) => output(&out.stdout),
        Err(error) => emit::log(format!("Could not read service status: {error}")),
    }

    emit::step(format!("Service logs (last {STARTUP_LOG_LINES} lines each)"));
    let logs = compose
        .logs_all()
        .project(&files.project)
        .file(&files.file)
        .env_file(&files.env_path)
        .no_color()
        .tail(STARTUP_LOG_LINES);
    match logs.output().await {
        Ok(out) => {
            output(&out.stdout);
            output(&out.stderr);
        }
        Err(error) => emit::log(format!("Could not read service logs: {error}")),
    }
}

pub(super) async fn deploy_stack(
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
    output(&out.stdout);
    output(&out.stderr);

    let converged = wait(docker, project, before).await;

    emit::step("Service status");
    match docker.stacks().services(project).run().await {
        Ok(out) => output(&out.stdout),
        Err(error) => emit::log(format!("Could not read service status: {error}")),
    }
    converged?;
    emit::step("Stack deployed and every service converged");
    Ok(())
}

/// How a rolling update or rollback is paced, as Swarm stores it.
#[derive(Clone, Copy, Debug, Default)]
pub struct RolloutPhase {
    /// 0 = all at once.
    pub parallelism: Option<u64>,
    pub delay_ns: Option<u64>,
    pub monitor_ns: Option<u64>,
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
