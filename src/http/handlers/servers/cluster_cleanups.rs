use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use laravel::task;
use serde::Serialize;

use crate::http::dto::errors::ApiError;
use crate::http::dto::server_cleanups::RunCleanup;
use crate::models::server_cleanup::CleanupTrigger;
use crate::models::{Server, ServerPolicy, ServerStatus, User};
use crate::services::server;
use crate::services::server::cleanup::{CleanupError, NodeCleanup};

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
    user.authorize(ServerPolicy::administer, &server).await?;
    if server.swarm_role.is_none() {
        return Err(ApiError::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_in_swarm",
            "This server is not part of a Swarm.".to_string(),
        ));
    }

    let members = server::cleanup::cluster_members(&server).await?;
    // Peers can belong to other workspaces, so each one is checked, not just the server asked.
    let mut administered = Vec::with_capacity(members.len());
    for member in members {
        if ServerPolicy::administer(&user, &member).await? {
            administered.push(member);
        }
    }

    // Spawned so leaving the page does not abandon a half-finished run or its audit records.
    let pruning = task::spawn(async move {
        let outcome = server::cleanup::run_cluster_cleanup(&administered, &form.targets, CleanupTrigger::Manual).await;
        if let Ok(nodes) = &outcome {
            for (member, node) in administered.iter().zip(nodes) {
                // A node that was skipped had nothing run on it.
                if member.status == ServerStatus::Online {
                    let run = node.run.as_ref().ok_or(node.warning.as_deref().unwrap_or_default());
                    server::cleanup::audit_manual_run(&user, member, run).await;
                }
            }
        }
        outcome
    });
    let nodes = pruning.await?.map_err(|error| match error {
        CleanupError::Failed(error) => error,
        other => ApiError::response(StatusCode::UNPROCESSABLE_ENTITY, "no_targets", other.to_string()),
    })?;

    Ok(Json(ClusterCleanupRan {
        reclaimed_bytes: nodes
            .iter()
            .filter_map(|node| node.run.as_ref())
            .map(|record| record.run.reclaimed_bytes)
            .sum(),
        nodes,
    }))
}
