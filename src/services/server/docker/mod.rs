//! Every Docker object on a server, for the server page's Docker tab. All commands are CLI builders,
//! which run over the host agent and over SSH alike.

pub mod containers;
pub mod images;
pub mod networks;
pub mod ownership;
pub mod prune;
pub mod swarm;
pub mod usage;
pub mod volumes;

use agent_proto::message::StreamKind;
use std::fmt;
use std::time::Duration;

use agent_proto::rpc::ReadDockerRequest;
use agent_proto::{Code, Status};
use os::docker::DockerCli;
use os::docker::inventory::{self, Inventory, InventoryKind};
use os::exec::ExecError;
use serde_json::Value;

use crate::models::Server;
use crate::services::server::executor::ServerExecutor;

pub const LIST_TIMEOUT: Duration = Duration::from_secs(30);
pub const CHANGE_TIMEOUT: Duration = Duration::from_secs(90);
pub const PULL_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub const PRUNE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
pub const USAGE_TIMEOUT: Duration = Duration::from_secs(2 * 60);
pub use os::docker::inventory::IDS_PER_COMMAND;
const MASKED: &str = "********";

#[derive(Debug, thiserror::Error)]
pub enum DockerFailure {
    #[error("{0}")]
    Unreachable(String),
    #[error("{0}")]
    Refused(String),
    #[error("Docker has no such object on this server.")]
    NotFound,
    #[error("That is not a Docker ID or name.")]
    InvalidId,
    #[error("{0}")]
    Protected(String),
    #[error("{0}")]
    SwarmTask(String),
    #[error("{0}")]
    InUse(String),
    #[error("{0}")]
    ManagedByService(String),
    #[error("{0}")]
    Busy(String),
    #[error("{0}")]
    Invalid(String),
}

impl From<ExecError> for DockerFailure {
    fn from(error: ExecError) -> Self {
        let ExecError::CommandFailed { stderr, .. } = &error else {
            return Self::Unreachable(error.to_string());
        };
        let said = match stderr.trim() {
            "" => error.to_string(),
            stderr => stderr.to_string(),
        };
        match said.contains("No such ") {
            true => Self::NotFound,
            false => Self::Refused(said),
        }
    }
}

/// An ID or name that is safe as a command argument: it cannot be read as a flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockerObjectId(String);

impl DockerObjectId {
    pub fn parse(text: &str) -> Result<Self, DockerFailure> {
        let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ':');
        let starts_well = text.starts_with(|c: char| c.is_ascii_alphanumeric());
        (starts_well && text.len() <= 255 && text.chars().all(allowed))
            .then(|| Self(text.to_string()))
            .ok_or(DockerFailure::InvalidId)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DockerObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An image reference such as `registry:5000/team/app:v1` or `app@sha256:…`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageReference(String);

impl ImageReference {
    pub fn parse(text: &str) -> Result<Self, DockerFailure> {
        let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ':' | '/' | '@');
        let starts_well = text.starts_with(|c: char| c.is_ascii_alphanumeric());
        (starts_well && text.len() <= 512 && text.chars().all(allowed))
            .then(|| Self(text.to_string()))
            .ok_or(DockerFailure::InvalidId)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub fn cli(server: &Server, timeout: Duration) -> Result<DockerCli, DockerFailure> {
    let executor = ServerExecutor::new(server).map_err(DockerFailure::Unreachable)?;
    Ok(executor.docker(timeout))
}

/// What one view reads: in one call where the host can gather it, else a command at a time.
pub(super) async fn read_inventory(
    server: &Server,
    docker: &DockerCli,
    kind: InventoryKind,
) -> Result<Inventory, DockerFailure> {
    let executor = ServerExecutor::new(server).map_err(DockerFailure::Unreachable)?;
    let request = ReadDockerRequest { kind };
    let call = executor.typed(StreamKind::ReadDocker, async |client| client.read_docker(request).await);
    match tokio::time::timeout(LIST_TIMEOUT, call)
        .await
        .map_err(|_| DockerFailure::Unreachable("The server did not answer in time.".into()))?
    {
        Some(reply) => reply.map_err(host_failure),
        None => Ok(inventory::read(docker, kind).await?),
    }
}

fn host_failure(status: Status) -> DockerFailure {
    match status.code() {
        Code::NotFound => DockerFailure::NotFound,
        Code::FailedPrecondition => DockerFailure::Refused(status.message().to_owned()),
        _ => DockerFailure::Unreachable(status.message().to_owned()),
    }
}

/// Hides the value of every variable in each `Env` list of an inspect report.
pub fn mask_env(report: &mut Value) {
    match report {
        Value::Object(fields) => {
            for (name, value) in fields {
                match value {
                    Value::Array(variables) if name == "Env" => variables.iter_mut().for_each(mask_variable),
                    other => mask_env(other),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_env),
        _ => {}
    }
}

fn mask_variable(variable: &mut Value) {
    if let Some((name, _)) = variable.as_str().and_then(|text| text.split_once('=')) {
        *variable = Value::String(format!("{name}={MASKED}"));
    }
}
