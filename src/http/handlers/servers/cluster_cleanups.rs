use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use laravel::task;
use serde::Serialize;

use crate::http::dto::errors::ApiError;
use crate::http::dto::server_cleanups::RunCleanup;
use crate::models::server_cleanup::CleanupTrigger;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server_cleanup::{self, CleanupError, NodeCleanup};

#[derive(Serialize)]
pub struct ClusterCleanupRan {
    reclaimed_bytes: i64,
    nodes: Vec<NodeCleanup>,
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<RunCleanup>,
) -> laravel::Result<Json<ClusterCleanupRan>> {
    user.authorize(ServerPolicy::update, &server).await?;
    if server.swarm_role.is_none() {
        return Err(ApiError::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_in_swarm",
            "This server is not part of a Swarm.".to_string(),
        ));
    }

    let mut members = server_cleanup::cluster_members(&server).await?;
    members.retain(|member| ServerPolicy::update(&user, member));

    // Spawned so leaving the page does not abandon a half-finished run.
    let pruning = task::spawn(async move {
        server_cleanup::run_cluster_cleanup(&members, &form.targets, CleanupTrigger::Manual).await
    });
    let nodes = pruning.await?.map_err(|error| match error {
        CleanupError::Failed(error) => error,
        other => ApiError::response(StatusCode::UNPROCESSABLE_ENTITY, "no_targets", other.to_string()),
    })?;

    Ok(Json(ClusterCleanupRan {
        reclaimed_bytes: nodes
            .iter()
            .filter_map(|node| node.run.as_ref())
            .map(|run| run.reclaimed_bytes)
            .sum(),
        nodes,
    }))
}
