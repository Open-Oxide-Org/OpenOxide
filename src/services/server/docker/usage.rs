//! What containers hold on to, whose that makes a resource, and the space volumes take.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use laravel::cache;
use os::OsCli;
use os::docker::{DockerCli, parse_docker_size};
use os::exec::CommandExecutor;
use serde::Deserialize;

use super::ownership::{Facts, Ownership};
use super::{DockerFailure, IDS_PER_COMMAND, USAGE_TIMEOUT};
use crate::http::dto::docker::{DockerOwner, DockerUsage};
use crate::models::Server;
use crate::services::server::executor::ServerExecutor;

const SIZES_TTL: Duration = Duration::from_secs(60);
const ATTACHMENT_FORMAT: &str = r#"{"name":{{json .Name}},"image":{{json .Image}},"mounts":{{json .Mounts}},"networks":{{json .NetworkSettings.Networks}},"service_label":{{json (index .Config.Labels "openoxide.service_id")}},"project":{{json (index .Config.Labels "com.docker.compose.project")}},"working_dir":{{json (index .Config.Labels "com.docker.compose.project.working_dir")}},"stack":{{json (index .Config.Labels "com.docker.stack.namespace")}},"swarm_task":{{json (index .Config.Labels "com.docker.swarm.task.id")}}}"#;

/// One container, running or not, and everything it keeps in use.
#[derive(Debug, Deserialize)]
pub struct Attachment {
    image: String,
    mounts: Option<Vec<Mounted>>,
    networks: Option<HashMap<String, Option<Endpoint>>>,
    #[serde(flatten)]
    pub facts: Facts,
}

#[derive(Debug, Deserialize)]
struct Mounted {
    #[serde(rename = "Name", default)]
    volume: String,
}

#[derive(Debug, Deserialize)]
struct Endpoint {
    #[serde(rename = "NetworkID", default)]
    network_id: String,
}

impl Attachment {
    pub fn uses_image(&self, id: &str) -> bool {
        self.image == id
    }

    pub fn mounts_volume(&self, name: &str) -> bool {
        self.mounts.iter().flatten().any(|mount| mount.volume == name)
    }

    pub fn joins_network(&self, id: &str, name: &str) -> bool {
        self.networks.iter().flatten().any(|(joined, endpoint)| {
            joined == name || endpoint.as_ref().is_some_and(|endpoint| endpoint.network_id == id)
        })
    }
}

/// Every container on the host. A report that is cut short is an error, never a shorter list:
/// whatever it left out would look unused.
pub async fn attachments(docker: &DockerCli) -> Result<Vec<Attachment>, DockerFailure> {
    // A container can be removed between listing it and reading it.
    match read_attachments(docker).await {
        Err(DockerFailure::NotFound) => read_attachments(docker).await,
        result => result,
    }
}

async fn read_attachments(docker: &DockerCli) -> Result<Vec<Attachment>, DockerFailure> {
    let listed = docker.containers().ps().all().quiet().run().await?.stdout;
    let ids: Vec<&str> = listed.split_whitespace().collect();
    let mut attachments = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(IDS_PER_COMMAND) {
        let output = docker
            .containers()
            .inspect_cmd(chunk[0])
            .containers(chunk[1..].iter().copied())
            .format(ATTACHMENT_FORMAT)
            .run()
            .await?;
        let before = attachments.len();
        for line in output.stdout.lines().filter(|line| !line.trim().is_empty()) {
            let mut attachment: Attachment = serde_json::from_str(line).map_err(|_| incomplete())?;
            attachment.facts.name = attachment.facts.name.trim_start_matches('/').to_string();
            attachments.push(attachment);
        }
        if attachments.len() - before != chunk.len() {
            return Err(incomplete());
        }
    }
    Ok(attachments)
}

fn incomplete() -> DockerFailure {
    DockerFailure::Unreachable("The server's report of its containers was incomplete.".into())
}

/// The names of the containers that `holds`, sorted.
pub fn users(attachments: &[Attachment], holds: impl Fn(&Attachment) -> bool) -> Vec<String> {
    let mut names: Vec<String> = attachments
        .iter()
        .filter(|attachment| holds(attachment))
        .map(|attachment| attachment.facts.name.clone())
        .collect();
    names.sort();
    names
}

/// A resource without ownership labels of its own belongs to whoever uses it.
pub fn owner_by_use(
    ownership: &Ownership,
    attachments: &[Attachment],
    holds: impl Fn(&Attachment) -> bool,
    own: &Facts,
) -> DockerOwner {
    let owner = ownership.owner(own);
    if owner != DockerOwner::External {
        return owner;
    }
    let mut owners = attachments
        .iter()
        .filter(|attachment| holds(attachment))
        .map(|attachment| ownership.owner(&attachment.facts));
    let first = owners.find(|owner| *owner != DockerOwner::External);
    first.unwrap_or(owner)
}

/// The ownership facts of a volume or network, read from its name and labels.
pub fn labelled(name: &str, labels: &HashMap<String, String>) -> Facts {
    let label = |key: &str| labels.get(key).cloned().unwrap_or_default();
    let project = label("com.docker.compose.project");
    let stack = label("com.docker.stack.namespace");
    // The panel names a service's compose project after its id alone.
    let service_label = [label("openoxide.service_id"), project.clone(), stack.clone()]
        .into_iter()
        .find(|value| value.parse::<u64>().is_ok())
        .unwrap_or_default();
    Facts {
        name: name.to_string(),
        service_label,
        project,
        stack,
        ..Facts::default()
    }
}

pub async fn load_ownership(server: &Server, facts: &[Facts]) -> Result<Ownership, DockerFailure> {
    Ownership::load(server, facts).await.map_err(database_failure)
}

pub fn database_failure(error: impl std::fmt::Display) -> DockerFailure {
    DockerFailure::Unreachable(error.to_string())
}

fn sizes_key(server: &Server) -> String {
    format!("servers.{}.docker.usage", server.id)
}

/// The last measurement, if it is still fresh.
pub async fn measured(server: &Server) -> Option<DockerUsage> {
    cache::get(&sizes_key(server)).await.ok().flatten()
}

pub async fn measure(server: &Server) -> Result<DockerUsage, DockerFailure> {
    if let Some(usage) = measured(server).await {
        return Ok(usage);
    }
    let executor = script_executor(server).await?;
    let docker = OsCli::new(&executor).docker();
    let detail = docker.system().df().verbose().run().await?;
    let volumes: BTreeMap<String, u64> = detail
        .volumes
        .into_iter()
        .filter_map(|volume| Some((volume.name, parse_docker_size(&volume.size)?)))
        .collect();
    let usage = DockerUsage { volumes };
    cache::put(&sizes_key(server), usage.clone(), SIZES_TTL)
        .await
        .map_err(database_failure)?;
    Ok(usage)
}

/// The agent's command allowlist has no `docker system`, so `df` goes the way cleanup's does.
async fn script_executor(server: &Server) -> Result<CommandExecutor, DockerFailure> {
    let executor = ServerExecutor::new(server).map_err(DockerFailure::Unreachable)?;
    tokio::time::timeout(USAGE_TIMEOUT, executor.script_executor())
        .await
        .map_err(|_| DockerFailure::Unreachable("The server did not answer in time.".into()))?
        .map_err(DockerFailure::Unreachable)
}
