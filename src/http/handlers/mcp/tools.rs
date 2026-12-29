mod changes;
mod inventory;

use std::pin::Pin;

use laravel::http::StatusCode;
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit, TooManyAttempts};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::deployments::DeploymentSummary;
use crate::http::dto::errors::ApiError;
use crate::http::dto::mcp::{
    DeployServiceInput, DeploymentInput, DeploymentLogsInput, DeploymentView, DomainView, ListDeploymentsInput,
    ListServicesInput, NoInput, ServerInput, ServerView, ServiceDetailView, ServiceInput, ServiceLogsInput,
    ServiceView,
};
use crate::http::dto::pagination::{ResultList, page_size};
use crate::http::dto::services::ContainerLogsQuery;
use crate::http::guards::McpAccess;
use crate::http::handlers::deployments::owned_by;
use crate::http::handlers::projects::service_bulk_actions::operate;
use crate::http::handlers::projects::services::{ContainerOperation, container_logs, load_authorized_service};
use crate::models::{
    Deployment, DeploymentStatus, Project, ProjectPolicy, Scope, Server, ServerPolicy, Service, ServiceDomain,
    ServicePolicy, ServiceStatus, TokenScope, User, Workspace,
};
use crate::services::deploy::{mask_container_logs, named_env_values};
use crate::services::log_files;

const LOG_BYTES: u64 = 16 * 1024;
const MAX_LOG_BYTES: u64 = 64 * 1024;
const CHANGES_PER_MINUTE: u32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    ListServers,
    ListServices,
    GetService,
    ListDeployments,
    GetDeployment,
    GetDeploymentLogs,
    GetServiceLogs,
    DeployService,
    CancelDeployment,
    RollbackDeployment,
    RestartService,
    StopService,
    ListProjects,
    GetProject,
    ListBackups,
    GetServerStatus,
    ListContainers,
    GetSwarmOverview,
    GetContainerLogs,
    SetServiceVariables,
    AddDomain,
    CreateServiceFromImage,
    ScaleService,
    RunBackup,
    DeleteService,
}

type ToolFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, Refusal>> + Send + 'a>>;

/// Why a call produced no result.
pub enum Refusal {
    Arguments(String),
    /// A failure the model can act on, returned as a tool result with `isError`.
    Failed {
        code: &'static str,
        message: String,
    },
    Internal,
}

impl Refusal {
    fn code(&self) -> &'static str {
        match self {
            Self::Arguments(_) => "invalid_params",
            Self::Failed { code, .. } => code,
            Self::Internal => "internal_error",
        }
    }
}

impl From<laravel::Error> for Refusal {
    fn from(error: laravel::Error) -> Self {
        let failed = |code, message: &str| Self::Failed {
            code,
            message: message.to_string(),
        };
        let status = error.status();
        // Absent and out of reach read the same, so ids cannot be probed.
        if status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN {
            return failed("not_found", "Not found");
        }
        if error.is::<TooManyAttempts>() {
            return failed("rate_limited", "Too many changes; wait a minute and try again.");
        }
        if let Some(api) = error.downcast_ref::<ApiError>() {
            if status == StatusCode::BAD_GATEWAY {
                // The remote output may quote secrets.
                return failed(api.code, "The server could not run this command.");
            }
            if status.is_client_error() {
                return failed(api.code, &api.message);
            }
        } else if status.is_client_error() {
            return failed("invalid_request", &error.to_string());
        }
        tracing::error!(%error, "MCP tool failed");
        Self::Internal
    }
}

/// The signed-in token's view: every row is looked up inside its workspace before a policy is asked,
/// because policies also pass an owner's rows from their other workspaces.
struct Caller<'a> {
    user: &'a User,
    scope: Scope,
}

impl<'a> Caller<'a> {
    async fn new(user: &'a User, access: &McpAccess) -> laravel::Result<Self> {
        let workspace = Workspace::active(user).await?;
        if workspace.id() != access.workspace_id {
            return Err(ApiError::not_found());
        }
        Ok(Self {
            user,
            scope: workspace.scope(),
        })
    }

    async fn service(&self, id: u64, ability: fn(&User, &Service) -> bool) -> laravel::Result<Service> {
        let service = Service::query()
            .filter(Service::id.eq(id))
            .filter(Service::project.exists_where(crate::in_workspace!(Project, self.scope)))
            .with(Service::project)
            .first()
            .await?
            .ok_or_else(ApiError::not_found)?;
        self.user.authorize(ability, &service).await?;
        Ok(service)
    }

    async fn project(&self, id: u64) -> laravel::Result<Project> {
        let project = Project::query()
            .filter(Project::id.eq(id) & crate::in_workspace!(Project, self.scope))
            .first()
            .await?
            .ok_or_else(ApiError::not_found)?;
        self.user.authorize(ProjectPolicy::view, &project).await?;
        Ok(project)
    }

    async fn server(&self, id: u64) -> laravel::Result<Server> {
        let server = Server::query()
            .filter(Server::id.eq(id))
            .filter(crate::workspace_servers!(self.scope))
            .first()
            .await?
            .ok_or_else(ApiError::not_found)?;
        self.user.authorize(ServerPolicy::view, &server).await?;
        Ok(server)
    }

    async fn deployment(&self, id: u64) -> laravel::Result<Deployment> {
        owned_by(self.user)
            .await?
            .filter(Deployment::id.eq(id))
            .first()
            .await?
            .ok_or_else(ApiError::not_found)
    }
}

impl Tool {
    pub const ALL: [Self; 25] = [
        Self::ListServers,
        Self::ListServices,
        Self::GetService,
        Self::ListDeployments,
        Self::GetDeployment,
        Self::GetDeploymentLogs,
        Self::GetServiceLogs,
        Self::DeployService,
        Self::CancelDeployment,
        Self::RollbackDeployment,
        Self::RestartService,
        Self::StopService,
        Self::ListProjects,
        Self::GetProject,
        Self::ListBackups,
        Self::GetServerStatus,
        Self::ListContainers,
        Self::GetSwarmOverview,
        Self::GetContainerLogs,
        Self::SetServiceVariables,
        Self::AddDomain,
        Self::CreateServiceFromImage,
        Self::ScaleService,
        Self::RunBackup,
        Self::DeleteService,
    ];

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ListServers => "list_servers",
            Self::ListServices => "list_services",
            Self::GetService => "get_service",
            Self::ListDeployments => "list_deployments",
            Self::GetDeployment => "get_deployment",
            Self::GetDeploymentLogs => "get_deployment_logs",
            Self::GetServiceLogs => "get_service_logs",
            Self::DeployService => "deploy_service",
            Self::CancelDeployment => "cancel_deployment",
            Self::RollbackDeployment => "rollback_deployment",
            Self::RestartService => "restart_service",
            Self::StopService => "stop_service",
            Self::ListProjects => "list_projects",
            Self::GetProject => "get_project",
            Self::ListBackups => "list_backups",
            Self::GetServerStatus => "get_server_status",
            Self::ListContainers => "list_containers",
            Self::GetSwarmOverview => "get_swarm_overview",
            Self::GetContainerLogs => "get_container_logs",
            Self::SetServiceVariables => "set_service_variables",
            Self::AddDomain => "add_domain",
            Self::CreateServiceFromImage => "create_service_from_image",
            Self::ScaleService => "scale_service",
            Self::RunBackup => "run_backup",
            Self::DeleteService => "delete_service",
        }
    }

    pub fn scope(self) -> TokenScope {
        match self {
            Self::ListServers
            | Self::ListServices
            | Self::GetService
            | Self::ListDeployments
            | Self::GetDeployment
            | Self::ListProjects
            | Self::GetProject
            | Self::ListBackups
            | Self::GetServerStatus
            | Self::ListContainers
            | Self::GetSwarmOverview => TokenScope::Read,
            Self::GetDeploymentLogs | Self::GetServiceLogs | Self::GetContainerLogs => TokenScope::Logs,
            Self::DeployService | Self::CancelDeployment | Self::RollbackDeployment | Self::RunBackup => {
                TokenScope::Deploy
            }
            Self::RestartService
            | Self::SetServiceVariables
            | Self::AddDomain
            | Self::CreateServiceFromImage
            | Self::ScaleService => TokenScope::Write,
            Self::StopService | Self::DeleteService => TokenScope::Dangerous,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::ListServers => "List the servers of this workspace.",
            Self::ListServices => "List services, optionally by server or status.",
            Self::GetService => "Get one service with its domains and environment variable names (never values).",
            Self::ListDeployments => "List deployments, newest first.",
            Self::GetDeployment => "Get one deployment's status.",
            Self::GetDeploymentLogs => "Get the end of a deployment's build log.",
            Self::GetServiceLogs => "Get the last 200 lines a service's containers printed, with known secrets masked.",
            Self::DeployService => "Queue a deployment of a service. Also the way to start a stopped one.",
            Self::CancelDeployment => "Cancel a queued or running deployment.",
            Self::RollbackDeployment => {
                "Roll a service back. Takes the EARLIER successful deployment to return to, not the current one."
            }
            Self::RestartService => "Restart a service's containers.",
            Self::StopService => "Stop a service, taking it offline. On Swarm this removes its stack.",
            Self::ListProjects => "List the projects of this workspace.",
            Self::GetProject => "Get one project with its environments and services.",
            Self::ListBackups => "List backup rules and how their last run went.",
            Self::GetServerStatus => "Get one server's connection status and latest recorded usage.",
            Self::ListContainers => "List the containers a server runs for this workspace's services.",
            Self::GetSwarmOverview => "Get the last read state of the Swarm a server belongs to.",
            Self::GetContainerLogs => {
                "Get the last 200 lines of one container from list_containers, with known secrets masked."
            }
            Self::SetServiceVariables => {
                "Set or remove (null) some of a service's environment variables, keeping the rest. Values are \
                 never returned. Takes effect on the next deployment."
            }
            Self::AddDomain => "Route a host name to a service. DNS records are not created.",
            Self::CreateServiceFromImage => {
                "Create a service that runs a Docker image. It is not started until deploy_service."
            }
            Self::ScaleService => "Change the replica count of a deployed Swarm service.",
            Self::RunBackup => "Queue a run of a backup rule now.",
            Self::DeleteService => {
                "Permanently delete a service and take it off its server; volumes are kept. confirm_name must \
                 be the service's exact name."
            }
        }
    }

    fn input_schema(self) -> Value {
        let id = json!({ "type": "integer", "minimum": 1 });
        let page_size = json!({ "type": "integer", "minimum": 1, "maximum": 100, "default": 20 });
        let text = json!({ "type": "string" });
        let (properties, required): (Value, &[&str]) = match self {
            Self::ListServers | Self::ListProjects => (json!({}), &[]),
            Self::GetProject => (json!({ "project_id": id }), &["project_id"]),
            Self::ListBackups => (json!({ "service_id": id }), &[]),
            Self::GetServerStatus | Self::ListContainers | Self::GetSwarmOverview => {
                (json!({ "server_id": id }), &["server_id"])
            }
            Self::GetContainerLogs => (
                json!({ "server_id": id, "container": { "type": "string", "description": "Container name" } }),
                &["server_id", "container"],
            ),
            Self::SetServiceVariables => (
                json!({
                    "service_id": id,
                    "variables": {
                        "type": "object",
                        "additionalProperties": { "type": ["string", "null"] },
                        "description": "Variable name to new value, or null to remove it",
                    },
                }),
                &["service_id", "variables"],
            ),
            Self::AddDomain => (
                json!({
                    "service_id": id,
                    "host": text,
                    "path": { "type": "string", "default": "/" },
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535, "default": 3000 },
                    "https": { "type": "boolean", "default": false },
                    "service_name": { "type": "string", "description": "One service of a compose stack" },
                }),
                &["service_id", "host"],
            ),
            Self::CreateServiceFromImage => (
                json!({
                    "project_id": id,
                    "name": text,
                    "image": text,
                    "server_id": id,
                    "environment_id": id,
                    "port": { "type": "integer", "minimum": 1, "maximum": 65535, "default": 3000 },
                    "request_id": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 100,
                        "description": "Reuse the same value when retrying, so only one service is created",
                    },
                }),
                &["project_id", "name", "image"],
            ),
            Self::ScaleService => (
                json!({
                    "service_id": id,
                    "replicas": { "type": "integer", "minimum": 1, "default": 1 },
                }),
                &["service_id", "replicas"],
            ),
            Self::RunBackup => (json!({ "backup_id": id }), &["backup_id"]),
            Self::DeleteService => (
                json!({
                    "service_id": id,
                    "confirm_name": { "type": "string", "description": "The exact name of the service" },
                }),
                &["service_id", "confirm_name"],
            ),
            Self::ListServices => (
                json!({
                    "server_id": id,
                    "status": { "type": "string", "enum": ["idle", "building", "running", "failed", "stopped"] },
                    "max_page_size": page_size,
                    "page_token": text,
                }),
                &[],
            ),
            Self::GetService | Self::RestartService | Self::StopService => {
                (json!({ "service_id": id }), &["service_id"])
            }
            Self::ListDeployments => (
                json!({
                    "service_id": id,
                    "status": { "type": "string", "enum": ["queued", "running", "succeeded", "failed", "cancelled"] },
                    "max_page_size": page_size,
                    "page_token": text,
                }),
                &[],
            ),
            Self::GetDeployment | Self::CancelDeployment | Self::RollbackDeployment => {
                (json!({ "deployment_id": id }), &["deployment_id"])
            }
            Self::GetDeploymentLogs => (
                json!({
                    "deployment_id": id,
                    "max_bytes": { "type": "integer", "minimum": 1024, "maximum": MAX_LOG_BYTES, "default": LOG_BYTES },
                }),
                &["deployment_id"],
            ),
            Self::GetServiceLogs => (
                json!({
                    "service_id": id,
                    "container": { "type": "string", "description": "One service of a compose stack" },
                    "replica": { "type": "string", "description": "Swarm replica slot or task ID" },
                }),
                &["service_id"],
            ),
            Self::DeployService => (
                json!({
                    "service_id": id,
                    "request_id": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 64,
                        "description": "Reuse the same value when retrying, so only one deployment is created",
                    },
                }),
                &["service_id"],
            ),
        };
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": properties,
            "required": required,
        })
    }

    fn changes(self) -> bool {
        matches!(
            self.scope(),
            TokenScope::Deploy | TokenScope::Write | TokenScope::Dangerous
        )
    }

    pub fn definition(self) -> Value {
        let destructive = matches!(
            self,
            Self::CancelDeployment
                | Self::RollbackDeployment
                | Self::RestartService
                | Self::StopService
                | Self::SetServiceVariables
                | Self::ScaleService
                | Self::DeleteService
        );
        let mut annotations = json!({ "readOnlyHint": !self.changes(), "openWorldHint": false });
        if self.changes() {
            annotations["destructiveHint"] = json!(destructive);
            annotations["idempotentHint"] = json!(self == Self::StopService);
        }
        json!({
            "name": self.name(),
            "description": self.description(),
            "inputSchema": self.input_schema(),
            "annotations": annotations,
        })
    }

    pub async fn run(self, user: &User, access: &McpAccess, arguments: Value) -> Result<Value, Refusal> {
        // Only numbers are taken from the arguments, so nothing a client wrote reaches the audit log.
        let target = [
            ("service_id", "service"),
            ("deployment_id", "deployment"),
            ("backup_id", "backup"),
            ("project_id", "project"),
            ("server_id", "server"),
        ]
        .into_iter()
        .find_map(|(key, noun)| Some(format!(" {noun} #{}", arguments[key].as_u64()?)));
        let outcome = self.execute(user, access, arguments).await;

        if self.scope() == TokenScope::Read {
            tracing::info!(tool = self.name(), token_id = access.token_id, "MCP tool called");
        } else {
            let result = outcome.as_ref().map_or_else(Refusal::code, |_| "ok");
            let detail = format!("{}{}: {result}", self.name(), target.unwrap_or_default());
            AuditRecorded::emit(
                user,
                "mcp.tool_called",
                "access",
                "api_token",
                Some(&access.token_name),
                Some(&detail),
            )
            .await;
        }
        outcome
    }

    async fn execute(self, user: &User, access: &McpAccess, arguments: Value) -> Result<Value, Refusal> {
        if self.changes() {
            let key = format!("mcp-change:{}", access.token_id);
            rate_limit::attempt(&key, Limit::per_minute(CHANGES_PER_MINUTE))
                .await?
                .map_err(laravel::Error::from)?;
        }
        let caller = Caller::new(user, access).await?;
        self.dispatch(&caller, arguments).await
    }

    /// A plain function returning boxed futures: inside an `async fn`, a debug build keeps room for
    /// every tool's future in one poll frame, which overflows a worker's default stack.
    fn dispatch<'a>(self, caller: &'a Caller<'a>, arguments: Value) -> ToolFuture<'a> {
        match self {
            Self::ListServers => Box::pin(async move {
                let NoInput {} = parse(arguments)?;
                list_servers(caller).await
            }),
            Self::ListServices => Box::pin(async move { list_services(caller, parse(arguments)?).await }),
            Self::GetService => Box::pin(async move { get_service(caller, parse(arguments)?).await }),
            Self::ListDeployments => Box::pin(async move { list_deployments(caller, parse(arguments)?).await }),
            Self::GetDeployment => Box::pin(async move {
                let input: DeploymentInput = parse(arguments)?;
                let deployment = caller.deployment(input.deployment_id).await?;
                encode(DeploymentView::from(deployment))
            }),
            Self::GetDeploymentLogs => Box::pin(async move { get_deployment_logs(caller, parse(arguments)?).await }),
            Self::GetServiceLogs => Box::pin(async move { get_service_logs(caller, parse(arguments)?).await }),
            Self::DeployService => Box::pin(async move { deploy_service(caller, parse(arguments)?).await }),
            Self::CancelDeployment => Box::pin(async move {
                let input: DeploymentInput = parse(arguments)?;
                let deployment = caller.deployment(input.deployment_id).await?;
                let service = caller.service(deployment.service_id, ServicePolicy::update).await?;
                let cancelled = actions::deployments::cancel(caller.user, &service, deployment.id).await?;
                encode(DeploymentView::from(cancelled))
            }),
            Self::RollbackDeployment => Box::pin(async move {
                let input: DeploymentInput = parse(arguments)?;
                let source = caller.deployment(input.deployment_id).await?;
                let service = caller.service(source.service_id, ServicePolicy::update).await?;
                let rollback = actions::deployments::rollback(caller.user, &service, &source).await?;
                encode(DeploymentView::from(rollback))
            }),
            Self::RestartService => Box::pin(async move {
                let (operation, status) = (ContainerOperation::Restart, ServiceStatus::Running);
                operate_service(caller, parse(arguments)?, operation, status).await
            }),
            Self::StopService => Box::pin(async move {
                let (operation, status) = (ContainerOperation::Stop, ServiceStatus::Stopped);
                operate_service(caller, parse(arguments)?, operation, status).await
            }),
            Self::ListProjects => Box::pin(async move {
                let NoInput {} = parse(arguments)?;
                inventory::list_projects(caller).await
            }),
            Self::GetProject => Box::pin(async move { inventory::get_project(caller, parse(arguments)?).await }),
            Self::ListBackups => Box::pin(async move { inventory::list_backups(caller, parse(arguments)?).await }),
            Self::GetServerStatus => Box::pin(async move {
                let input: ServerInput = parse(arguments)?;
                inventory::get_server_status(caller, input).await
            }),
            Self::ListContainers => {
                Box::pin(async move { inventory::list_containers(caller, parse(arguments)?).await })
            }
            Self::GetSwarmOverview => {
                Box::pin(async move { inventory::get_swarm_overview(caller, parse(arguments)?).await })
            }
            Self::GetContainerLogs => {
                Box::pin(async move { inventory::get_container_logs(caller, parse(arguments)?).await })
            }
            // Parse errors quote the value they reject, which here may be a secret.
            Self::SetServiceVariables => Box::pin(async move {
                let input = serde_json::from_value(arguments).map_err(|_| {
                    Refusal::Arguments("Invalid arguments: send service_id and variables of strings or nulls.".into())
                })?;
                changes::set_service_variables(caller, input).await
            }),
            Self::AddDomain => Box::pin(async move { changes::add_domain(caller, parse(arguments)?).await }),
            Self::CreateServiceFromImage => {
                Box::pin(async move { changes::create_service_from_image(caller, parse(arguments)?).await })
            }
            Self::ScaleService => Box::pin(async move { changes::scale_service(caller, parse(arguments)?).await }),
            Self::RunBackup => Box::pin(async move { changes::run_backup(caller, parse(arguments)?).await }),
            Self::DeleteService => Box::pin(async move { changes::delete_service(caller, parse(arguments)?).await }),
        }
    }
}

fn parse<T: DeserializeOwned>(arguments: Value) -> Result<T, Refusal> {
    serde_json::from_value(arguments).map_err(|error| Refusal::Arguments(format!("Invalid arguments: {error}")))
}

fn encode(value: impl Serialize) -> Result<Value, Refusal> {
    serde_json::to_value(value).map_err(|error| laravel::Error::msg(error.to_string()).into())
}

async fn list_servers(caller: &Caller<'_>) -> Result<Value, Refusal> {
    let servers = Server::query()
        .filter(crate::workspace_servers!(caller.scope))
        .order_by(Server::id.desc())
        .get()
        .await?;
    let servers: Vec<ServerView> = servers.into_iter().map(Into::into).collect();
    Ok(json!({ "servers": encode(servers)? }))
}

async fn list_services(caller: &Caller<'_>, input: ListServicesInput) -> Result<Value, Refusal> {
    let mut query = Service::query()
        .filter(Service::project.exists_where(crate::in_workspace!(Project, caller.scope)))
        .with(Service::project);
    if let Some(server_id) = input.server_id {
        query = query.filter(Service::server_id.eq(server_id));
    }
    if let Some(status) = input.status {
        query = query.filter(Service::status.eq(status));
    }
    let page = query
        .order_by(Service::id.desc())
        .cursor_paginate(page_size(input.max_page_size))
        .cursor(input.page_token.as_deref())
        .await?;
    let next_page_token = page.next_cursor().map(|cursor| cursor.to_string());
    let results: Vec<ServiceView> = page
        .into_items()
        .iter()
        .map(|service| ServiceView::new(service, &service.project))
        .collect();
    encode(ResultList {
        results,
        next_page_token,
    })
}

async fn get_service(caller: &Caller<'_>, input: ServiceInput) -> Result<Value, Refusal> {
    let service = caller.service(input.service_id, ServicePolicy::view).await?;
    let domains = ServiceDomain::query()
        .filter(ServiceDomain::service_id.eq(service.id))
        .order_by(ServiceDomain::id.asc())
        .get()
        .await?;
    let active = Deployment::query()
        .filter(Deployment::service_id.eq(service.id) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
        .first()
        .await?;
    let env = service.env_vars_encrypted.as_ref().map(|vars| vars.as_str());

    encode(ServiceDetailView {
        service: ServiceView::new(&service, &service.project),
        image: service.image.as_deref().map(without_credentials),
        branch: service.branch.clone(),
        replicas: service.desired_replicas(),
        auto_deploy: service.auto_deploy,
        domains: domains
            .into_iter()
            .map(|domain| DomainView {
                host: domain.host,
                path: domain.path,
                https: domain.https,
            })
            .collect(),
        env_names: named_env_values(env.unwrap_or_default()).into_keys().collect(),
        active_deployment_id: active.map(|deployment| deployment.id),
    })
}

/// Drops a `user:password@` someone typed into an image reference, keeping a digest.
fn without_credentials(image: &str) -> String {
    let (name, digest) = match image.rsplit_once('@') {
        Some((name, digest)) if digest.starts_with("sha256:") || digest.starts_with("sha512:") => (name, Some(digest)),
        _ => (image, None),
    };
    let name = name.rsplit_once('@').map_or(name, |(_, name)| name);
    match digest {
        Some(digest) => format!("{name}@{digest}"),
        None => name.to_string(),
    }
}

async fn list_deployments(caller: &Caller<'_>, input: ListDeploymentsInput) -> Result<Value, Refusal> {
    let mut query = owned_by(caller.user).await?;
    if let Some(service_id) = input.service_id {
        query = query.filter(Deployment::service_id.eq(service_id));
    }
    if let Some(status) = input.status {
        query = query.filter(Deployment::status.eq(status));
    }
    let page = query
        .order_by(Deployment::id.desc())
        .cursor_paginate(page_size(input.max_page_size))
        .cursor(input.page_token.as_deref())
        .await?;
    encode(ResultList::<DeploymentSummary>::from_page(page))
}

async fn get_deployment_logs(caller: &Caller<'_>, input: DeploymentLogsInput) -> Result<Value, Refusal> {
    let deployment = caller.deployment(input.deployment_id).await?;
    let max = input.max_bytes.unwrap_or(LOG_BYTES).clamp(1024, MAX_LOG_BYTES);
    // Masked when it was saved. One byte more than asked tells whether anything was left out.
    let text = log_files::tail(deployment.log_path.as_deref(), max + 1).await;
    let start = text.ceil_char_boundary(text.len().saturating_sub(max as usize));

    Ok(json!({
        "deployment_id": deployment.id,
        "done": deployment.status.is_finished(),
        "truncated": start > 0,
        "text": &text[start..],
    }))
}

async fn get_service_logs(caller: &Caller<'_>, input: ServiceLogsInput) -> Result<Value, Refusal> {
    let service = caller.service(input.service_id, ServicePolicy::view).await?;
    let (service, executor) = load_authorized_service(caller.user, service.id, ServicePolicy::view).await?;
    let query = ContainerLogsQuery {
        tail: None,
        container: input.container,
        replica: input.replica,
    };
    let raw = container_logs(&service, &executor, &query).await?;
    let (text, truncated) = mask_container_logs(&service, &raw, MAX_LOG_BYTES as usize)
        .await
        .map_err(|error| {
            tracing::warn!(service_id = service.id, %error, "MCP logs withheld: secrets could not be resolved");
            ApiError::response(
                StatusCode::CONFLICT,
                "logs_withheld",
                "The logs are withheld because the service's secrets could not be resolved to mask them.",
            )
        })?;

    Ok(json!({ "service_id": service.id, "truncated": truncated, "text": text }))
}

async fn deploy_service(caller: &Caller<'_>, input: DeployServiceInput) -> Result<Value, Refusal> {
    let request_id = input.request_id.as_deref();
    if request_id.is_some_and(|id| id.is_empty() || id.chars().count() > 64) {
        return Err(Refusal::Arguments("request_id must be 1 to 64 characters".into()));
    }
    let service = caller.service(input.service_id, ServicePolicy::update).await?;
    let deployment = actions::deployments::start(caller.user, &service, request_id).await?;
    encode(DeploymentView::from(deployment))
}

async fn operate_service(
    caller: &Caller<'_>,
    input: ServiceInput,
    operation: ContainerOperation,
    status: ServiceStatus,
) -> Result<Value, Refusal> {
    let service = caller.service(input.service_id, ServicePolicy::update).await?;
    operate(caller.user, &service, operation, status).await?;
    Ok(json!({ "service_id": service.id, "status": status }))
}
