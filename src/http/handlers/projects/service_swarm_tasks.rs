//! The tasks of a Swarm service or STACK and the nodes they run on.

use std::collections::HashSet;
use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};

use crate::http::dto::errors::ApiError;
use crate::http::dto::swarm_settings::SwarmTaskView;
use crate::http::handlers::projects::services::load_authorized_service;
use crate::models::{Server, Service, ServicePolicy, User, Workspace};
use crate::services::deploy::swarm::task_location::{Cluster, runs_tasks, service_tasks, stack_of};
use crate::services::swarm;

const TIMEOUT: Duration = Duration::from_secs(30);

/// The servers of the user's workspace, which are the only ones a task is linked to.
async fn workspace_server_ids(user: &User) -> HashSet<u64> {
    let Ok(workspace) = Workspace::active(user).await else {
        return HashSet::new();
    };
    let scope = workspace.scope();
    let servers = Server::query().filter(crate::workspace_servers!(scope)).get().await;
    servers.into_iter().flatten().map(|server| server.id).collect()
}

pub async fn index(
    Authenticated(user): Authenticated<User>,
    service: Service,
) -> laravel::Result<Json<Vec<SwarmTaskView>>> {
    let (service, executor) = load_authorized_service(&user, service.id, ServicePolicy::view).await?;
    if !runs_tasks(&service) {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "not_swarm",
            "This service runs standalone.",
        ));
    }
    let docker = executor.docker(TIMEOUT);
    let tasks = service_tasks(&docker, &service, None)
        .await
        .map_err(|error| ApiError::response(StatusCode::BAD_GATEWAY, "remote_failed", error))?;

    // Without the node list the tasks still show; they are just not linked to servers.
    // The nodes are matched from the manager `docker` talks to, which the service's server may not be.
    let cluster = match service.server.try_loaded().and_then(|server| server.as_ref()) {
        Some(server) if !tasks.is_empty() => match swarm::resolve(server).await {
            Ok(route) => Cluster::read(&docker, &route.control).await.ok(),
            Err(_) => None,
        },
        _ => None,
    };
    let visible = workspace_server_ids(&user).await;
    let stack = stack_of(&service);
    let mut views = Vec::with_capacity(tasks.len());
    for task in tasks {
        let server_id = match &cluster {
            Some(cluster) => cluster.locate(&stack, &task).await.server.map(|server| server.id),
            None => None,
        };
        views.push(SwarmTaskView {
            server_id: server_id.filter(|id| visible.contains(id)),
            task,
        });
    }

    Ok(Json(views))
}
