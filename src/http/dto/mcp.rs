use serde::{Deserialize, Serialize};

use crate::http::dto::deployments::DeploymentSummary;
use crate::models::{
    AgentStatus, DeployMode, Deployment, DeploymentStatus, Project, Server, ServerStatus, Service, ServiceKind,
    ServiceStatus,
};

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
