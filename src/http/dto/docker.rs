//! The `/servers/{server}/docker` contract; `docker/types.ts` mirrors it.

use std::collections::BTreeMap;

use laravel::http::StatusCode;
use laravel::prelude::*;
use os::docker::core::types::NodeRole;
use serde::{Deserialize, Serialize};

use crate::http::dto::errors::ApiError;
use crate::services::server::docker::DockerFailure;
use crate::services::server::inspection::Inspected;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DockerOwner {
    Service { id: u64, name: String },
    System,
    Orphan,
    External,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DockerItem {
    pub id: String,
    pub name: String,
    pub owner: DockerOwner,
    pub used_by: Vec<String>,
    /// Why the panel refuses to change it.
    pub locked: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DockerList<T> {
    pub items: Vec<T>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerState {
    Created,
    Running,
    Paused,
    Restarting,
    Removing,
    Exited,
    Dead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerHealth {
    Starting,
    Healthy,
    Unhealthy,
}

impl ContainerHealth {
    /// `None` for a container without a health check.
    pub fn parse(status: &str) -> Option<Self> {
        match status {
            "starting" => Some(Self::Starting),
            "healthy" => Some(Self::Healthy),
            "unhealthy" => Some(Self::Unhealthy),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DockerContainer {
    #[serde(flatten)]
    pub item: DockerItem,
    pub state: ContainerState,
    pub health: Option<ContainerHealth>,
    pub image: String,
    pub ports: Vec<String>,
    pub started_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContainerStats {
    pub id: String,
    pub cpu_percent: Option<f64>,
    pub mem_used: Option<u64>,
    /// `0` when the container is unlimited.
    pub mem_limit: u64,
}

#[derive(Serialize)]
pub struct ContainerLogs {
    pub logs: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ContainerOperation {
    Start,
    Stop,
    Restart,
    Pause,
    Unpause,
    Kill,
}

impl ContainerOperation {
    pub fn audit_action(self) -> &'static str {
        match self {
            Self::Start => "server.docker_container_started",
            Self::Stop => "server.docker_container_stopped",
            Self::Restart => "server.docker_container_restarted",
            Self::Pause => "server.docker_container_paused",
            Self::Unpause => "server.docker_container_unpaused",
            Self::Kill => "server.docker_container_killed",
        }
    }

    pub fn done(self) -> &'static str {
        match self {
            Self::Start => "Started",
            Self::Stop => "Stopped",
            Self::Restart => "Restarted",
            Self::Pause => "Paused",
            Self::Unpause => "Unpaused",
            Self::Kill => "Killed",
        }
    }
}

#[laravel::input]
#[validate(authenticated)]
pub struct OperateContainer {
    pub operation: ContainerOperation,
}

#[laravel::query]
pub struct RemoveContainerQuery {
    pub force: Option<bool>,
    pub volumes: Option<bool>,
}

#[laravel::query]
pub struct ContainerLogsQuery {
    pub tail: Option<usize>,
}

#[laravel::query]
pub struct SwarmLogsQuery {
    pub tail: Option<usize>,
    /// Narrows the service's log to one of its tasks.
    pub task: Option<String>,
}

/// What every change answers.
#[derive(Debug, Serialize)]
pub struct DockerChanged {
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DockerImage {
    #[serde(flatten)]
    pub item: DockerItem,
    /// `repository:tag`; empty for a dangling image.
    pub tags: Vec<String>,
    pub size: u64,
    pub created_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DockerVolume {
    #[serde(flatten)]
    pub item: DockerItem,
    pub driver: String,
    /// `None` until `/usage` has measured it.
    pub size: Option<u64>,
    pub mountpoint: String,
    /// Only a plain `local` volume can be opened in Files.
    pub browsable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DockerNetwork {
    #[serde(flatten)]
    pub item: DockerItem,
    pub driver: String,
    pub scope: String,
    pub subnets: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
pub enum ImagePlatform {
    #[default]
    #[serde(rename = "default")]
    ServerDefault,
    #[serde(rename = "linux/amd64")]
    LinuxAmd64,
    #[serde(rename = "linux/arm64")]
    LinuxArm64,
    #[serde(rename = "linux/arm/v7")]
    LinuxArmV7,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum NetworkDriver {
    Bridge,
    Overlay,
}

#[laravel::input]
#[validate(authenticated)]
pub struct PullImage {
    #[validate(required, max_length(512))]
    pub reference: String,
    pub platform: Option<ImagePlatform>,
}

#[laravel::query]
pub struct RemoveImageQuery {
    pub reference: Option<String>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct StoreVolume {
    #[validate(required, max_length(255))]
    pub name: String,
    pub labels: Option<BTreeMap<String, String>>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct StoreNetwork {
    #[validate(required, max_length(255))]
    pub name: String,
    pub driver: NetworkDriver,
    pub subnet: Option<String>,
    pub gateway: Option<String>,
    #[serde(default)]
    pub internal: bool,
    #[serde(default)]
    pub attachable: bool,
}

#[laravel::input]
#[validate(authenticated)]
pub struct ConnectContainer {
    #[validate(required, max_length(255))]
    pub container: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrunableResource {
    Images,
    Volumes,
    Networks,
}

#[laravel::input]
#[validate(authenticated)]
pub struct RunPrune {
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PruneSkip {
    pub id: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PrunePreview {
    pub items: Vec<DockerItem>,
    pub skipped: Vec<PruneSkip>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PruneResult {
    pub removed: Vec<String>,
    pub skipped: Vec<PruneSkip>,
}

impl PruneResult {
    /// What the audit log says about a prune.
    pub fn summary(&self) -> String {
        format!(
            "removed {}, skipped {}: {}",
            self.removed.len(),
            self.skipped.len(),
            self.removed.join(", ")
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DockerUsage {
    /// Bytes by volume name.
    pub volumes: BTreeMap<String, u64>,
}

/// Whose a Swarm service is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SwarmOwner {
    Service { id: u64, name: String },
    System,
    External,
}

impl From<DockerOwner> for SwarmOwner {
    fn from(owner: DockerOwner) -> Self {
        match owner {
            DockerOwner::Service { id, name } => Self::Service { id, name },
            DockerOwner::System => Self::System,
            DockerOwner::Orphan | DockerOwner::External => Self::External,
        }
    }
}

/// `nodes` and `services` are listed only on a manager.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SwarmOverview {
    pub active: bool,
    pub is_manager: bool,
    pub nodes: Vec<SwarmNodeRow>,
    pub services: Vec<SwarmServiceRow>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwarmNodeRow {
    pub id: String,
    pub hostname: String,
    pub role: NodeRole,
    pub status: String,
    pub availability: String,
    pub manager_status: Option<String>,
    pub engine_version: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwarmServiceRow {
    pub id: String,
    pub name: String,
    pub image: String,
    pub mode: String,
    /// `running/desired`, or `global`.
    pub replicas: String,
    pub ports: String,
    pub owner: SwarmOwner,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwarmTask {
    pub id: String,
    pub name: String,
    pub node: String,
    pub image: String,
    pub desired_state: String,
    pub current_state: String,
    pub error: Option<String>,
    pub ports: String,
}

pub fn docker_error(failure: DockerFailure) -> laravel::Error {
    let (status, code) = match &failure {
        DockerFailure::Unreachable(_) => (StatusCode::BAD_GATEWAY, "server_unreachable"),
        DockerFailure::Refused(_) => (StatusCode::CONFLICT, "docker_refused"),
        DockerFailure::NotFound => (StatusCode::NOT_FOUND, "not_found"),
        DockerFailure::InvalidId => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_input"),
        DockerFailure::Protected(_) => (StatusCode::CONFLICT, "protected_resource"),
        DockerFailure::SwarmTask(_) => (StatusCode::CONFLICT, "swarm_task"),
        DockerFailure::InUse(_) => (StatusCode::CONFLICT, "in_use"),
        DockerFailure::ManagedByService(_) => (StatusCode::CONFLICT, "managed_by_service"),
        DockerFailure::Busy(_) => (StatusCode::CONFLICT, "busy"),
        DockerFailure::Invalid(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_input"),
    };
    ApiError::response(status, code, failure.to_string())
}

/// A read that the host could not answer is shown on the page rather than failing the request.
pub fn inspected<T>(read: Result<T, DockerFailure>) -> laravel::Result<Inspected<T>> {
    match read {
        Ok(report) => Ok(Inspected::Ready { report }),
        Err(failure @ DockerFailure::InvalidId) => Err(docker_error(failure)),
        Err(failure) => Ok(Inspected::Unavailable {
            reason: failure.to_string(),
        }),
    }
}
