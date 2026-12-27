use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::http::dto::deployments::DeploymentSummary;
use crate::models::{
    AgentStatus, DeployMode, Deployment, DeploymentStatus, Project, ScheduleStatus, Server, ServerMetric, ServerStatus,
    Service, ServiceBackup, ServiceKind, ServiceStatus,
};
use crate::services::swarm::SwarmNode;
use os::docker::core::types::{NodeAvailability, NodeRole, NodeState};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoInput {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListServicesInput {
    pub server_id: Option<u64>,
    pub status: Option<ServiceStatus>,
    pub max_page_size: Option<u64>,
    pub page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceInput {
    pub service_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListDeploymentsInput {
    pub service_id: Option<u64>,
    pub status: Option<DeploymentStatus>,
    pub max_page_size: Option<u64>,
    pub page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeploymentInput {
    pub deployment_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeploymentLogsInput {
    pub deployment_id: u64,
    pub max_bytes: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceLogsInput {
    pub service_id: u64,
    pub container: Option<String>,
    pub replica: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeployServiceInput {
    pub service_id: u64,
    pub request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectInput {
    pub project_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListBackupsInput {
    pub service_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerInput {
    pub server_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerInput {
    pub server_id: u64,
    pub container: String,
}

/// No `Debug`: the values are secrets.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetVariablesInput {
    pub service_id: u64,
    pub variables: BTreeMap<String, Option<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddDomainInput {
    pub service_id: u64,
    pub host: String,
    pub path: Option<String>,
    pub port: Option<i32>,
    pub https: Option<bool>,
    pub service_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateImageServiceInput {
    pub project_id: u64,
    pub name: String,
    pub image: String,
    pub server_id: Option<u64>,
    pub environment_id: Option<u64>,
    pub port: Option<i32>,
    pub request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScaleServiceInput {
    pub service_id: u64,
    pub replicas: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupInput {
    pub backup_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteServiceInput {
    pub service_id: u64,
    pub confirm_name: String,
}

#[derive(Serialize)]
pub struct EnvironmentView {
    pub id: u64,
    pub name: String,
}

#[derive(Serialize)]
pub struct ProjectDetailView {
    pub id: u64,
    pub name: String,
    pub description: Option<String>,
    pub environments: Vec<EnvironmentView>,
    pub services: Vec<ServiceView>,
}

/// Leaves out the run output and object keys, which may quote credentials or bucket layout.
#[derive(Serialize)]
pub struct BackupView {
    pub id: u64,
    pub service_id: u64,
    pub name: String,
    pub enabled: bool,
    pub cron_expression: String,
    pub keep_latest: i32,
    pub last_status: Option<ScheduleStatus>,
    pub last_run_at: Option<laravel::time::Timestamp>,
}

impl From<ServiceBackup> for BackupView {
    fn from(backup: ServiceBackup) -> Self {
        Self {
            id: backup.id,
            service_id: backup.service_id,
            name: backup.name,
            enabled: backup.enabled,
            cron_expression: backup.cron_expression,
            keep_latest: backup.keep_latest,
            last_status: backup.last_status,
            last_run_at: backup.last_run_at,
        }
    }
}

#[derive(Serialize)]
pub struct UsageView {
    pub cpu_percent: f64,
    pub mem_used: i64,
    pub mem_total: i64,
    pub disk_used: i64,
    pub disk_total: i64,
    pub load1: f64,
    pub containers_running: i32,
    pub recorded_at: laravel::time::Timestamp,
}

impl From<ServerMetric> for UsageView {
    fn from(metric: ServerMetric) -> Self {
        Self {
            cpu_percent: metric.cpu_percent,
            mem_used: metric.mem_used,
            mem_total: metric.mem_total,
            disk_used: metric.disk_used,
            disk_total: metric.disk_total,
            load1: metric.load1,
            containers_running: metric.containers_running,
            recorded_at: metric.recorded_at,
        }
    }
}

#[derive(Serialize)]
pub struct SwarmNodeView {
    pub hostname: String,
    pub role: NodeRole,
    pub availability: NodeAvailability,
    pub status: NodeState,
    pub leader: bool,
}

impl From<SwarmNode> for SwarmNodeView {
    fn from(node: SwarmNode) -> Self {
        Self {
            hostname: node.hostname,
            role: node.role,
            availability: node.availability,
            status: node.status,
            leader: node.leader,
        }
    }
}

/// What an AI client sees of a server: no credentials, fingerprints or agent internals.
#[derive(Serialize)]
pub struct ServerView {
    pub id: u64,
    pub name: String,
    pub host: String,
    pub status: ServerStatus,
    pub agent_status: AgentStatus,
    pub is_local: bool,
    pub os_info: Option<String>,
    pub docker_version: Option<String>,
    pub swarm_role: Option<String>,
}

impl From<Server> for ServerView {
    fn from(server: Server) -> Self {
        Self {
            id: server.id,
            name: server.name,
            host: server.host,
            status: server.status,
            agent_status: server.agent_status,
            is_local: server.is_local == Some(true),
            os_info: server.os_info,
            docker_version: server.docker_version,
            swarm_role: server.swarm_role,
        }
    }
}

#[derive(Serialize)]
pub struct ProjectView {
    pub id: u64,
    pub name: String,
}

#[derive(Serialize)]
pub struct ServiceView {
    pub id: u64,
    pub name: String,
    pub kind: ServiceKind,
    pub status: ServiceStatus,
    pub deploy_mode: DeployMode,
    pub project: ProjectView,
    pub server_id: Option<u64>,
    pub last_deployed_at: Option<laravel::time::Timestamp>,
}

impl ServiceView {
    pub fn new(service: &Service, project: &Project) -> Self {
        Self {
            id: service.id,
            name: service.name.clone(),
            kind: service.kind,
            status: service.status,
            deploy_mode: service.deploy_mode,
            project: ProjectView {
                id: project.id,
                name: project.name.clone(),
            },
            server_id: service.server_id,
            last_deployed_at: service.last_deployed_at,
        }
    }
}

#[derive(Serialize)]
pub struct DomainView {
    pub host: String,
    pub path: String,
    pub https: bool,
}

/// Hand-picked: the model also carries compose text, commands, labels and repository URLs.
#[derive(Serialize)]
pub struct ServiceDetailView {
    #[serde(flatten)]
    pub service: ServiceView,
    pub image: Option<String>,
    pub branch: String,
    pub replicas: u64,
    pub auto_deploy: bool,
    pub domains: Vec<DomainView>,
    pub env_names: Vec<String>,
    pub active_deployment_id: Option<u64>,
}

#[derive(Serialize)]
pub struct DeploymentView {
    #[serde(flatten)]
    pub summary: DeploymentSummary,
    pub commit_sha: Option<String>,
    pub rollbackable: bool,
    pub rollback_of_id: Option<u64>,
}

impl From<Deployment> for DeploymentView {
    fn from(deployment: Deployment) -> Self {
        Self {
            commit_sha: deployment.commit_sha.clone(),
            rollbackable: deployment.rollbackable,
            rollback_of_id: deployment.rollback_of_id,
            summary: deployment.into(),
        }
    }
}
