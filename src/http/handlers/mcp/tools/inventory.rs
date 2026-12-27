//! Read tools over projects, backups, servers, containers and Swarm.

use laravel::http::StatusCode;
use laravel::prelude::*;
use serde_json::{Value, json};

use super::{Caller, MAX_LOG_BYTES, Refusal, encode};
use crate::actions::services::CONTAINER_TIMEOUT;
use crate::http::dto::errors::ApiError;
use crate::http::dto::mcp::{
    BackupView, ContainerInput, EnvironmentView, ListBackupsInput, ProjectDetailView, ProjectInput, ProjectView,
    ServerInput, ServerView, ServiceView, SwarmNodeView, UsageView,
};
use crate::models::{Environment, Project, Server, ServerMetric, Service, ServiceBackup, ServicePolicy};
use crate::services::deploy::mask_container_logs;
use crate::services::server::containers::{self, LiveContainer};
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm;

pub(super) async fn list_projects(caller: &Caller<'_>) -> Result<Value, Refusal> {
    let projects = Project::query()
        .filter(crate::in_workspace!(Project, caller.scope))
        .order_by(Project::id.desc())
        .get()
        .await?;
    let projects: Vec<ProjectView> = projects
        .into_iter()
        .map(|project| ProjectView {
            id: project.id,
            name: project.name,
        })
        .collect();
    Ok(json!({ "projects": encode(projects)? }))
}

pub(super) async fn get_project(caller: &Caller<'_>, input: ProjectInput) -> Result<Value, Refusal> {
    let project = caller.project(input.project_id).await?;
    let environments = Environment::query()
        .filter(Environment::project_id.eq(project.id))
        .order_by(Environment::id.asc())
        .get()
        .await?;
    let services = Service::query()
        .filter(Service::project_id.eq(project.id))
        .order_by(Service::id.asc())
        .get()
        .await?;
    let services = services
        .iter()
        .map(|service| ServiceView::new(service, &project))
        .collect();

    encode(ProjectDetailView {
        id: project.id,
        name: project.name,
        description: project.description,
        environments: environments
            .into_iter()
            .map(|environment| EnvironmentView {
                id: environment.id,
                name: environment.name,
            })
            .collect(),
        services,
    })
}

/// The ids of the workspace's services among `ids`, or all of them when `ids` is `None`.
async fn workspace_service_ids(caller: &Caller<'_>, ids: Option<Vec<u64>>) -> laravel::Result<Vec<u64>> {
    let mut query = Service::query().filter(Service::project.exists_where(crate::in_workspace!(Project, caller.scope)));
    if let Some(ids) = ids {
        query = query.filter(Service::id.is_in(ids));
    }
    Ok(query.get().await?.into_iter().map(|service| service.id).collect())
}

pub(super) async fn list_backups(caller: &Caller<'_>, input: ListBackupsInput) -> Result<Value, Refusal> {
    let services = match input.service_id {
        Some(id) => vec![caller.service(id, ServicePolicy::view).await?.id],
        None => workspace_service_ids(caller, None).await?,
    };
    let backups = ServiceBackup::query()
        .filter(ServiceBackup::service_id.is_in(services))
        .order_by(ServiceBackup::id.desc())
        .get()
        .await?;
    let backups: Vec<BackupView> = backups.into_iter().map(Into::into).collect();
    Ok(json!({ "backups": encode(backups)? }))
}

pub(super) async fn get_server_status(caller: &Caller<'_>, input: ServerInput) -> Result<Value, Refusal> {
    let server = caller.server(input.server_id).await?;
    let usage = ServerMetric::query()
        .filter(ServerMetric::server_id.eq(server.id))
        .order_by(ServerMetric::recorded_at.desc())
        .first()
        .await?
        .map(UsageView::from);
    let last_heartbeat_at = server.last_heartbeat_at;

    Ok(json!({
        "server": encode(ServerView::from(server))?,
        "last_heartbeat_at": last_heartbeat_at,
        "usage": encode(usage)?,
    }))
}

/// Panel containers on the server that belong to this workspace. A host also runs other
/// workspaces' and unmanaged containers, which are never named.
async fn containers_on(caller: &Caller<'_>, server: &Server) -> Result<(Vec<LiveContainer>, ServerExecutor), Refusal> {
    let unavailable = |error| ApiError::response(StatusCode::CONFLICT, "host_unavailable", error);
    let executor = ServerExecutor::new(server).map_err(unavailable)?;
    let mut found = containers::sample(&executor)
        .await
        .map_err(|error| ApiError::response(StatusCode::BAD_GATEWAY, "remote_failed", error))?;
    let ids = found.iter().map(|container| container.service_id).collect();
    let ours = workspace_service_ids(caller, Some(ids)).await?;
    found.retain(|container| ours.contains(&container.service_id));
    Ok((found, executor))
}

pub(super) async fn list_containers(caller: &Caller<'_>, input: ServerInput) -> Result<Value, Refusal> {
    let server = caller.server(input.server_id).await?;
    let (containers, _) = containers_on(caller, &server).await?;
    Ok(json!({ "server_id": server.id, "containers": encode(containers)? }))
}

pub(super) async fn get_container_logs(caller: &Caller<'_>, input: ContainerInput) -> Result<Value, Refusal> {
    let server = caller.server(input.server_id).await?;
    let (containers, executor) = containers_on(caller, &server).await?;
    // Only a listed name reaches the host.
    let container = containers
        .into_iter()
        .find(|container| container.name == input.container)
        .ok_or_else(ApiError::not_found)?;
    let service = caller.service(container.service_id, ServicePolicy::view).await?;
    let raw = executor
        .docker(CONTAINER_TIMEOUT)
        .container(container.name.as_str())
        .logs()
        .tail(200)
        .output()
        .await
        .map_err(|error| ApiError::response(StatusCode::BAD_GATEWAY, "remote_failed", error.to_string()))?;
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

    Ok(json!({ "container": container.name, "service_id": service.id, "truncated": truncated, "text": text }))
}

/// The stored snapshot, narrowed to what this workspace may see: nodes that are another
/// workspace's server are dropped, and no Swarm service names are returned.
pub(super) async fn get_swarm_overview(caller: &Caller<'_>, input: ServerInput) -> Result<Value, Refusal> {
    let server = caller.server(input.server_id).await?;
    swarm::snapshots::request(server.id, false).await?;
    let visible = Server::query()
        .filter(crate::workspace_servers!(caller.scope))
        .get()
        .await?;
    let hidden: Vec<Server> = Server::query()
        .get()
        .await?
        .into_iter()
        .filter(|other| !visible.iter().any(|server| server.id == other.id))
        // The same machine may be registered in both.
        .filter(|other| !visible.iter().any(|server| server.host == other.host))
        .collect();
    let snapshot = swarm::snapshots::cached(&[server.id])
        .await?
        .into_iter()
        .next()
        .map(|snapshot| swarm::snapshots::annotate(swarm::snapshots::conceal_nodes(snapshot, &hidden), &visible));
    let Some(snapshot) = snapshot else {
        return Ok(json!({ "server_id": server.id, "syncing": true }));
    };
    let (active, nodes): (bool, Vec<SwarmNodeView>) = snapshot.overview.map_or_else(Default::default, |overview| {
        (
            overview.status.active,
            overview.nodes.into_iter().map(Into::into).collect(),
        )
    });

    Ok(json!({
        "server_id": server.id,
        "active": active,
        "manager_reachable": snapshot.manager_reachable,
        "synced_at": snapshot.synced_at,
        "nodes": encode(nodes)?,
    }))
}
