//! Swaps a container for its new release, on the machine the task runs on.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;
use os::docker::core::{Cpu, Memory, Mount, Port};
use os::docker::error::is_already_exists;
use os::docker::handles::RestartPolicy;
use os::docker::query::filter::ContainerFilter;
use os::exec::ExecError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{DeployError, emit, retry};

const READY_POLL: Duration = Duration::from_secs(2);
/// Consecutive good polls before a container without a `HEALTHCHECK` counts as up.
const STABLE_POLLS: u32 = 3;
pub const STARTUP_LOG_LINES: usize = 30;
const FAILURE_LOG_LINES: usize = 100;
const INSPECT_FORMAT: &str = "{{.State.Status}}|{{.RestartCount}}|{{if .State.Health}}{{.State.Health.Status}}{{end}}";
/// What a container without a slow healthcheck is given.
const DEFAULT_LIMIT: Duration = Duration::from_secs(180);
/// Docker's own values for healthcheck settings left unset.
const INTERVAL: u64 = 30;
const TIMEOUT: u64 = 30;
const RETRIES: u64 = 3;
/// The `docker inspect` template that prints a container's healthcheck, or nothing.
pub const HEALTHCHECK_FORMAT: &str = "{{if .Config.Healthcheck}}{{json .Config.Healthcheck}}{{end}}";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RolloutStage {
    /// Nothing to undo.
    Idle,
    /// A trial container is running next to the live one, which is untouched.
    Trial,
    /// The live container has been set aside.
    Replacing,
    /// There was none before.
    First,
}

/// `docker run` settings beyond what every container gets.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RuntimeOptions {
    pub ports: Vec<Port>,
    pub mounts: Vec<Mount>,
    /// A volume or bind mount, whose data two containers must not open at once.
    pub stateful: bool,
    /// Host path and content, written before the container starts.
    pub files: Vec<(String, String)>,
    pub restart: Option<RestartPolicy>,
    pub stop_timeout: Option<u32>,
    pub log_driver: Option<String>,
    pub labels: Vec<(String, String)>,
    pub healthcheck: Option<Healthcheck>,
    pub memory_reservation: Option<Memory>,
    pub networks: Vec<String>,
}

// Files, labels and the healthcheck may hold secrets.
impl fmt::Debug for RuntimeOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RuntimeOptions([REDACTED])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Healthcheck {
    pub command: String,
    pub interval: u32,
    pub timeout: u32,
    pub retries: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Publish {
    /// `None` listens on every interface.
    pub host_ip: Option<String>,
    pub host: u16,
    pub container: u16,
}

/// One container, as the host is told to run it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ContainerSpec {
    pub name: String,
    pub service_id: u64,
    pub image: String,
    pub env: BTreeMap<String, String>,
    /// `None` binds no host port; the container is only reachable over its Docker networks.
    pub publish: Option<Publish>,
    /// The proxy network, for containers domains can route to.
    pub network: Option<String>,
    /// Host directory and the path it is mounted at.
    pub mount: Option<(String, String)>,
    pub entrypoint: Option<String>,
    pub command: Vec<String>,
    pub memory: Option<Memory>,
    pub cpus: Option<Cpu>,
    pub options: RuntimeOptions,
}

// Variables and command arguments hold passwords.
impl fmt::Debug for ContainerSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContainerSpec")
            .field("name", &self.name)
            .field("image", &self.image)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    /// The longest any healthcheck is waited for.
    pub ready: Duration,
    /// How long putting the previous container back may take.
    pub restore: Duration,
}

/// Long enough for the start period and every retry to run, at least three minutes and at most
/// `cap`. `healthcheck` is the JSON Docker reports, in nanoseconds.
pub fn ready_limit(healthcheck: &str, cap: Duration) -> Duration {
    let Ok(check) = serde_json::from_str::<Value>(healthcheck) else {
        return DEFAULT_LIMIT;
    };
    let seconds = |key: &str, unset: u64| {
        check[key]
            .as_u64()
            .filter(|nanos| *nanos > 0)
            .map_or(unset, |nanos| nanos.div_ceil(1_000_000_000))
    };
    let retries = check["Retries"].as_u64().filter(|n| *n > 0).unwrap_or(RETRIES);
    let attempt = seconds("Interval", INTERVAL).saturating_add(seconds("Timeout", TIMEOUT));
    let needed = seconds("StartPeriod", 0).saturating_add(attempt.saturating_mul(retries.saturating_add(1)));
    Duration::from_secs(needed)
        .max(DEFAULT_LIMIT)
        .min(cap.max(DEFAULT_LIMIT))
}

pub async fn bounded<T>(limit: Duration, work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(limit, work)
        .await
        .unwrap_or_else(|_| Err(format!("restoring timed out after {}s", limit.as_secs())))
}

pub async fn ensure_dir(cli: &OsCli<'_>, dir: &str) -> Result<(), String> {
    let out = cli
        .dir_api()
        .dir(dir)
        .create()
        .with_parents()
        .run()
        .await
        .map_err(|e| format!("mkdir failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("mkdir failed: {}", out.stderr));
    }
    Ok(())
}

pub async fn ensure_network(docker: &DockerCli, network: &str) -> Result<(), String> {
    let networks = docker.networks();
    match networks.inspect_cmd(network).run().await {
        Ok(_) => Ok(()),
        Err(ExecError::CommandFailed { .. }) => match networks.create(network).run().await {
            Ok(_) => Ok(()),
            // A concurrent deployment created it between the inspect and the create.
            Err(error) if is_already_exists(&error) => Ok(()),
            Err(error) => Err(error.to_string()),
        },
        Err(error) => Err(error.to_string()),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Readiness {
    Healthy,
    /// Up, but with no health check to confirm it.
    Running,
    Starting,
    Failed(String),
}

/// Reads one `docker inspect` line in [`INSPECT_FORMAT`].
pub fn readiness(inspect: &str) -> Readiness {
    let mut fields = inspect.trim().split('|');
    let status = fields.next().unwrap_or_default();
    let restarts: u32 = fields.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    let health = fields.next().unwrap_or_default();

    if matches!(status, "exited" | "dead" | "restarting") || restarts > 0 || health == "unhealthy" {
        return Readiness::Failed(format!("status {status}, {restarts} restarts, health {health:?}"));
    }
    match (status, health) {
        ("running", "healthy") => Readiness::Healthy,
        ("running", "") => Readiness::Running,
        _ => Readiness::Starting,
    }
}

async fn container_exists(docker: &DockerCli, name: &str) -> Result<bool, String> {
    let out = docker
        .containers()
        .ps()
        .all()
        .filter(ContainerFilter::name(format!("^/{name}$")))
        .format("{{.Names}}")
        .run()
        .await
        .map_err(|e| format!("docker ps failed: {e}"))?;
    Ok(out.stdout.lines().any(|line| line.trim() == name))
}

fn previous_name(name: &str) -> String {
    format!("{name}-previous")
}

/// The replaced container on its way out, which is never restored.
fn retired_name(name: &str) -> String {
    format!("{name}-retired")
}

/// Puts back the container an unfinished rollout set aside; `false` when there is none.
pub async fn restore_previous(docker: &DockerCli, name: &str, limit: Duration) -> Result<bool, String> {
    bounded(limit, async {
        let previous = previous_name(name);
        if !container_exists(docker, &previous).await? {
            return Ok(false);
        }
        // There may be no candidate to remove.
        let _ = docker.container(name).remove().force().run().await;
        docker
            .containers()
            .rename(&previous, name)
            .run()
            .await
            .map_err(|e| format!("restoring the previous container failed: {e}"))?;
        start_previous(docker, name).await?;
        Ok(true)
    })
    .await
}

pub async fn start_previous(docker: &DockerCli, name: &str) -> Result<(), String> {
    docker
        .container(name)
        .start()
        .run()
        .await
        .map_err(|e| format!("restarting the previous container failed: {e}"))?;
    Ok(())
}

async fn wait_until_ready(docker: &DockerCli, name: &str, ready_cap: Duration) -> Result<(), String> {
    let mut stable = 0;
    let mut reported = None;
    let mut limit = None;
    let containers = docker.containers();
    let mut attempt = 0_u32;
    loop {
        let out = retry::transient(|| containers.inspect_cmd(name).format(INSPECT_FORMAT).run())
            .await
            .map_err(DeployError::Inspect)?;
        let state = readiness(&out.stdout);
        let progress = match &state {
            Readiness::Healthy => "Health check passed",
            Readiness::Running => "Container is running, no health check; confirming it stays up",
            Readiness::Starting => "Container is starting, waiting for its health check",
            Readiness::Failed(_) => "Container stopped or became unhealthy",
        };
        if reported != Some(progress) {
            emit::step(format!("{progress} ({}s)", u64::from(attempt) * READY_POLL.as_secs()));
            reported = Some(progress);
        }
        match &state {
            Readiness::Healthy => return Ok(()),
            Readiness::Running => stable += 1,
            Readiness::Starting => stable = 0,
            Readiness::Failed(reason) => return Err(format!("Container failed to start: {reason}")),
        }
        if stable >= STABLE_POLLS {
            return Ok(());
        }
        // Asked only of a container still starting, which may have a slow healthcheck.
        if state == Readiness::Starting && limit.is_none() {
            let check = containers.inspect_cmd(name).format(HEALTHCHECK_FORMAT).run().await;
            limit = check.ok().map(|check| ready_limit(check.stdout.trim(), ready_cap));
        }
        attempt += 1;
        if u64::from(attempt) * READY_POLL.as_secs() >= limit.unwrap_or_else(|| ready_limit("", ready_cap)).as_secs() {
            return Err("Container did not become ready in time.".to_string());
        }
        tokio::time::sleep(READY_POLL).await;
    }
}

/// The container is removed after a failed rollout, so its output has to be read first.
async fn append_container_logs(docker: &DockerCli, name: &str, lines: usize) {
    match docker.container(name).logs().tail(lines).output().await {
        Ok(output) => {
            emit::step(format!("Container logs (last {lines} lines)"));
            emit::log(output);
        }
        Err(error) => emit::step(format!("Could not read container logs: {error}")),
    }
}

pub fn trial_name(name: &str) -> String {
    format!("{name}-candidate")
}

/// Runs the new release beside the live container until it is ready. It takes no host ports, which
/// the live one holds, and none of the custom labels, which could route traffic to it.
async fn try_candidate(docker: &DockerCli, plan: &ContainerSpec, limits: Limits) -> Result<(), String> {
    let name = trial_name(&plan.name);
    // There is usually no leftover to remove.
    let _ = docker.container(&name).remove().force().run().await;
    emit::rollout(RolloutStage::Trial).await;
    emit::step(format!(
        "Checking the new release in {name}; {} keeps running meanwhile",
        plan.name
    ));
    let result = start_candidate(docker, plan, &name, true, limits).await;
    let _ = docker.container(&name).remove().force().run().await;
    emit::rollout(RolloutStage::Idle).await;

    result.map_err(|error| format!("{error}\nThe previous container was not touched."))
}

async fn start_candidate(
    docker: &DockerCli,
    plan: &ContainerSpec,
    name: &str,
    trial: bool,
    limits: Limits,
) -> Result<(), String> {
    let containers = docker.containers();
    let mut create = containers
        .create(&plan.image)
        .name(name)
        .detach()
        .restart(match trial {
            true => RestartPolicy::No,
            false => plan.options.restart.clone().unwrap_or(RestartPolicy::UnlessStopped),
        })
        .label("openoxide.service_id", plan.service_id.to_string())
        .envs(plan.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    if let Some(publish) = plan.publish.as_ref().filter(|_| !trial) {
        let mut port = Port::tcp(publish.host, publish.container);
        if let Some(ip) = &publish.host_ip {
            port = port.host_ip(ip);
        }
        create = create.publish(port);
    }
    if let Some(network) = &plan.network {
        create = create.network(network);
    }
    if let Some((source, target)) = &plan.mount {
        create = create.mount(Mount::bind(source, target));
    }
    if let Some(memory) = plan.memory {
        create = create.memory(memory);
    }
    if let Some(cpus) = plan.cpus {
        create = create.cpus(cpus);
    }
    let options = &plan.options;
    for port in options.ports.iter().filter(|_| !trial) {
        create = create.publish(port.clone());
    }
    for mount in &options.mounts {
        create = create.mount(mount.clone());
    }
    for (key, value) in options.labels.iter().filter(|_| !trial) {
        create = create.label(key, value);
    }
    if let Some(seconds) = options.stop_timeout {
        create = create.stop_timeout(seconds);
    }
    if let Some(driver) = &options.log_driver {
        create = create.log_driver(driver);
    }
    if let Some(check) = &options.healthcheck {
        create = create
            .health_cmd(&check.command)
            .health_interval(check.interval)
            .health_timeout(check.timeout)
            .health_retries(check.retries);
    }
    if let Some(memory) = options.memory_reservation {
        create = create.memory_reservation(memory);
    }
    if let Some(entrypoint) = &plan.entrypoint {
        create = create.entrypoint([entrypoint.as_str()]);
    }
    if !plan.command.is_empty() {
        create = create.command(plan.command.clone());
    }
    emit::step(format!(
        "Starting container {} from {} with {} environment variables",
        name,
        plan.image,
        plan.env.len()
    ));
    let out = create
        .run()
        .await
        .map_err(|error| run_error(&error.to_string(), plan.publish.as_ref().map(|publish| publish.host)))?;
    emit::log(out.stderr);
    let id: String = out.stdout.trim().chars().take(12).collect();
    if !id.is_empty() {
        emit::log(format!("Container ID: {id}"));
    }

    // Docker refuses to join a network twice, and `--network` already joined this one.
    for network in plan
        .options
        .networks
        .iter()
        .filter(|network| Some(network.as_str()) != plan.network.as_deref())
    {
        docker
            .networks()
            .connect(network, name)
            .run()
            .await
            .map_err(|e| format!("joining network {network} failed: {e}"))?;
    }

    let ready = wait_until_ready(docker, name, limits.ready).await;
    let lines = if ready.is_ok() {
        STARTUP_LOG_LINES
    } else {
        FAILURE_LOG_LINES
    };
    append_container_logs(docker, name, lines).await;
    ready
}

fn run_error(error: &str, port: Option<u16>) -> String {
    let taken = error.contains("port is already allocated") || error.contains("address already in use");
    match taken {
        true => {
            let current = port.map(|port| format!(" (currently {port})")).unwrap_or_default();
            format!(
                "A host port is already in use on this server. Change the service's published port{current}, then \
                 deploy again.\ndocker run failed: {error}"
            )
        }
        false => format!("docker run failed: {error}"),
    }
}

/// Deletes the replaced container. It is renamed first, so that a failed delete cannot make the
/// next rollout mistake it for an unfinished one and bring the old release back.
async fn retire(docker: &DockerCli, previous: &str, retired: &str) {
    let renamed = docker.containers().rename(previous, retired).run().await;
    let target = if renamed.is_ok() { retired } else { previous };
    // The new release is the one to keep from here on, even if this deployment is cancelled.
    emit::rollout(RolloutStage::Idle).await;
    if let Err(error) = docker.container(target).remove().force().run().await {
        emit::step(format!(
            "Warning: the replaced container {target} could not be removed: {error}"
        ));
    }
}

/// Swaps the running container for the planned one, keeping the old one until the new one is ready.
/// A stateless release is first proven beside the live container, so a broken one causes no outage.
/// The stages it reports say how far it got, for whoever has to undo an abandoned one.
pub(crate) async fn roll_out(docker: &DockerCli, plan: &ContainerSpec, limits: Limits) -> Result<(), String> {
    let name = &plan.name;
    let previous = previous_name(name);
    let retired = retired_name(name);
    // Usually absent; it is deleted here when the last rollout could not.
    let _ = docker.container(&retired).remove().force().run().await;
    restore_previous(docker, name, limits.restore).await?;
    let replacing = container_exists(docker, name).await?;

    let stateless = plan.mount.is_none() && !plan.options.stateful;
    if replacing && stateless {
        try_candidate(docker, plan, limits).await?;
    }

    emit::rollout(if replacing {
        RolloutStage::Replacing
    } else {
        RolloutStage::First
    })
    .await;
    let result = async {
        if replacing {
            emit::step(format!(
                "Stopping the current container {name} (kept until the new one is up)"
            ));
            docker
                .containers()
                .rename(name, &previous)
                .run()
                .await
                .map_err(|e| format!("docker rename failed: {e}"))?;
            docker
                .container(&previous)
                .stop()
                .run()
                .await
                .map_err(|e| format!("docker stop failed: {e}"))?;
        }
        start_candidate(docker, plan, name, false, limits).await
    }
    .await;

    match &result {
        Ok(_) if replacing => retire(docker, &previous, &retired).await,
        Ok(_) => {}
        Err(error) if replacing => {
            emit::step("Restoring the previous container");
            restore_previous(docker, name, limits.restore)
                .await
                .map_err(|restore| format!("{error}\n{restore}"))?;
        }
        Err(_) => {
            let _ = docker.container(name).remove().force().run().await;
        }
    }
    emit::rollout(RolloutStage::Idle).await;

    result
}
