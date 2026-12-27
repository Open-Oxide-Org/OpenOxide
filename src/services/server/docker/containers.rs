//! Containers: every one on the host, whether or not the panel started it.

use std::collections::{BTreeMap, HashMap};

use os::docker::DockerCli;
use serde::Deserialize;
use serde_json::Value;

use super::ownership::{ContainerLock, Facts, Ownership};
use super::{DockerFailure, DockerObjectId, IDS_PER_COMMAND, mask_env};
use crate::http::dto::docker::{
    ContainerHealth, ContainerOperation, ContainerState, ContainerStats, DockerContainer, DockerItem,
};
use crate::models::Server;

pub const DEFAULT_LOG_LINES: usize = 500;
pub const MAX_LOG_LINES: usize = 2_000;
/// Only what a row shows: a whole inspect report would be cut by the agent mailbox.
const ROW_FORMAT: &str = r#"{"id":{{json .ID}},"name":{{json .Name}},"state":{{json .State.Status}},"health":{{with .State.Health}}{{json .Status}}{{else}}""{{end}},"image":{{json .Config.Image}},"started_at":{{json .State.StartedAt}},"ports":{{json .NetworkSettings.Ports}},"service_label":{{json (index .Config.Labels "openoxide.service_id")}},"project":{{json (index .Config.Labels "com.docker.compose.project")}},"working_dir":{{json (index .Config.Labels "com.docker.compose.project.working_dir")}},"stack":{{json (index .Config.Labels "com.docker.stack.namespace")}},"swarm_task":{{json (index .Config.Labels "com.docker.swarm.task.id")}}}"#;
const MEMORY_FORMAT: &str = "{{.ID}}|{{.HostConfig.Memory}}";

#[derive(Debug, Deserialize)]
struct Row {
    id: String,
    state: ContainerState,
    health: String,
    image: String,
    started_at: String,
    ports: Option<BTreeMap<String, Option<Vec<Binding>>>>,
    #[serde(flatten)]
    facts: Facts,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Binding {
    host_ip: String,
    host_port: String,
}

impl Row {
    fn parse(line: &str) -> Option<Self> {
        let mut row: Self = serde_json::from_str(line)
            .inspect_err(|error| tracing::warn!(%error, "Could not read a container row"))
            .ok()?;
        row.facts.name = row.facts.name.trim_start_matches('/').to_string();
        Some(row)
    }

    fn view(self, ownership: &Ownership) -> DockerContainer {
        DockerContainer {
            item: DockerItem {
                owner: ownership.owner(&self.facts),
                locked: ownership
                    .container_lock(&self.facts)
                    .map(|lock| lock.reason().to_string()),
                used_by: Vec::new(),
                id: self.id,
                name: self.facts.name,
            },
            health: ContainerHealth::parse(&self.health),
            image: self.image,
            ports: ports(self.ports.unwrap_or_default()),
            // Docker keeps the last start time of a stopped container.
            started_at: (self.state == ContainerState::Running).then_some(self.started_at),
            state: self.state,
        }
    }
}

/// As `docker ps` writes them.
fn ports(ports: BTreeMap<String, Option<Vec<Binding>>>) -> Vec<String> {
    ports
        .into_iter()
        .flat_map(
            |(port, bindings)| match bindings.filter(|bindings| !bindings.is_empty()) {
                None => vec![port],
                Some(bindings) => bindings
                    .into_iter()
                    .map(|binding| match binding.host_ip.contains(':') {
                        true => format!("[{}]:{}->{port}", binding.host_ip, binding.host_port),
                        false => format!("{}:{}->{port}", binding.host_ip, binding.host_port),
                    })
                    .collect(),
            },
        )
        .collect()
}

async fn ids(docker: &DockerCli, all: bool) -> Result<Vec<String>, DockerFailure> {
    let containers = docker.containers();
    let query = containers.ps();
    let query = if all { query.all() } else { query };
    let listed = query.quiet().run().await?.stdout;
    Ok(listed.split_whitespace().map(str::to_string).collect())
}

/// One output line per container, a hundred containers per command.
async fn inspect_lines(docker: &DockerCli, ids: &[String], format: &str) -> Result<Vec<String>, DockerFailure> {
    let mut lines = Vec::new();
    for chunk in ids.chunks(IDS_PER_COMMAND) {
        let output = docker
            .containers()
            .inspect_cmd(chunk[0].as_str())
            .containers(chunk[1..].iter().map(String::as_str))
            .format(format)
            .run()
            .await?;
        lines.extend(output.stdout.lines().map(str::to_string));
    }
    Ok(lines)
}

async fn rows(docker: &DockerCli) -> Result<Vec<Row>, DockerFailure> {
    let ids = ids(docker, true).await?;
    let lines = inspect_lines(docker, &ids, ROW_FORMAT).await?;
    Ok(lines.iter().filter_map(|line| Row::parse(line)).collect())
}

pub async fn list(server: &Server, docker: &DockerCli) -> Result<Vec<DockerContainer>, DockerFailure> {
    // A container can be removed between listing it and reading it, which fails the whole command.
    let rows = match rows(docker).await {
        Err(DockerFailure::NotFound) => rows(docker).await,
        result => result,
    }?;
    let facts: Vec<Facts> = rows.iter().map(|row| row.facts.clone()).collect();
    let ownership = load_ownership(server, &facts).await?;
    Ok(rows.into_iter().map(|row| row.view(&ownership)).collect())
}

async fn load_ownership(server: &Server, facts: &[Facts]) -> Result<Ownership, DockerFailure> {
    Ownership::load(server, facts)
        .await
        .map_err(|error| DockerFailure::Unreachable(error.to_string()))
}

/// One container as a change or a terminal needs it.
#[derive(Debug)]
pub struct Target {
    pub id: DockerObjectId,
    pub name: String,
    pub lock: Option<ContainerLock>,
}

impl Target {
    pub fn ensure_changeable(&self) -> Result<(), DockerFailure> {
        match self.lock {
            None => Ok(()),
            Some(lock @ ContainerLock::System) => Err(DockerFailure::Protected(lock.reason().into())),
            Some(lock @ ContainerLock::SwarmTask) => Err(DockerFailure::SwarmTask(lock.reason().into())),
        }
    }
}

/// Protection is decided from what Docker reports, never from the name the request used.
pub async fn find(server: &Server, docker: &DockerCli, id: &DockerObjectId) -> Result<Target, DockerFailure> {
    let lines = inspect_lines(docker, &[id.to_string()], ROW_FORMAT).await?;
    let row = lines
        .first()
        .and_then(|line| Row::parse(line))
        .ok_or(DockerFailure::NotFound)?;
    let ownership = load_ownership(server, std::slice::from_ref(&row.facts)).await?;
    Ok(Target {
        id: DockerObjectId::parse(&row.id)?,
        lock: ownership.container_lock(&row.facts),
        name: row.facts.name,
    })
}

pub async fn operate(docker: &DockerCli, target: &Target, operation: ContainerOperation) -> Result<(), DockerFailure> {
    target.ensure_changeable()?;
    let containers = docker.containers();
    let id = target.id.as_str();
    match operation {
        ContainerOperation::Start => containers.start(id).run().await,
        ContainerOperation::Stop => containers.stop(id).run().await,
        ContainerOperation::Restart => containers.restart(id).run().await,
        ContainerOperation::Pause => containers.pause(id).run().await,
        ContainerOperation::Unpause => containers.unpause(id).run().await,
        ContainerOperation::Kill => containers.kill(id).run().await,
    }?;
    Ok(())
}

/// `volumes` removes the container's anonymous volumes only.
pub async fn remove(docker: &DockerCli, target: &Target, force: bool, volumes: bool) -> Result<(), DockerFailure> {
    target.ensure_changeable()?;
    let containers = docker.containers();
    let mut rm = containers.rm(target.id.as_str());
    if force {
        rm = rm.force();
    }
    if volumes {
        rm = rm.volumes();
    }
    rm.run().await?;
    Ok(())
}

/// Both streams in the order they were written; Docker's timestamps sort as text.
pub async fn logs(docker: &DockerCli, id: &DockerObjectId, tail: usize) -> Result<String, DockerFailure> {
    let output = docker
        .containers()
        .logs(id.as_str())
        .timestamps()
        .tail(tail.clamp(1, MAX_LOG_LINES))
        .output_streams()
        .await?;
    let mut lines: Vec<&str> = output.stdout.lines().chain(output.stderr.lines()).collect();
    lines.sort_by_key(|line| line.split(' ').next());
    let skipped = lines.len().saturating_sub(tail.clamp(1, MAX_LOG_LINES));
    Ok(lines[skipped..].join("\n"))
}

pub async fn inspect(docker: &DockerCli, id: &DockerObjectId) -> Result<Value, DockerFailure> {
    let mut report = docker.containers().inspect_raw(id.as_str()).await?;
    mask_env(&mut report);
    Ok(report)
}

/// Usage of the running containers.
pub async fn stats(docker: &DockerCli) -> Result<Vec<ContainerStats>, DockerFailure> {
    match stats_once(docker).await {
        Err(DockerFailure::NotFound) => stats_once(docker).await,
        result => result,
    }
}

async fn stats_once(docker: &DockerCli) -> Result<Vec<ContainerStats>, DockerFailure> {
    let running = ids(docker, false).await?;
    let limits: HashMap<String, u64> = inspect_lines(docker, &running, MEMORY_FORMAT)
        .await?
        .iter()
        .filter_map(|line| {
            let (id, memory) = line.split_once('|')?;
            Some((id.to_string(), memory.parse().ok()?))
        })
        .collect();
    let mut usage = Vec::new();
    for chunk in running.chunks(IDS_PER_COMMAND) {
        let rows = docker
            .containers()
            .stats(chunk[0].as_str())
            .containers(chunk[1..].iter().map(String::as_str))
            .list()
            .await?;
        usage.extend(rows.into_iter().filter_map(|row| {
            // Docker reports the short ID; the list is keyed by the whole one.
            let (id, limit) = limits.iter().find(|(id, _)| id.starts_with(&row.id))?;
            Some(ContainerStats {
                id: id.clone(),
                cpu_percent: row.cpu_percent(),
                mem_used: row.memory_used_bytes(),
                mem_limit: *limit,
            })
        }));
    }
    Ok(usage)
}
