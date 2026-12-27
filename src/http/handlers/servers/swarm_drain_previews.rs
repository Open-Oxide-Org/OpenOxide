use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use crate::http::dto::errors::ApiError;
use crate::models::{Server, ServerPolicy, User};
use crate::services::swarm;
use crate::services::swarm::drain::DrainPreview;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, node_id)): Path<(u64, String)>,
) -> laravel::Result<Json<DrainPreview>> {
    let server = Server::query().find_or_fail(server_id).await?;
    user.authorize(ServerPolicy::update, &server).await?;
    let refused = |message: String| ApiError::response(StatusCode::UNPROCESSABLE_ENTITY, "drain_preview", message);
    let Some(cluster_id) = server.swarm_cluster_id.as_deref() else {
        return Err(refused("This server is not part of a Swarm.".to_string()));
    };

    let mut preview = swarm::drain::drain_preview(cluster_id, &node_id)
        .await
        .map_err(refused)?;
    let members = Server::query()
        .filter(Server::swarm_cluster_id.eq(cluster_id.to_string()))
        .get()
        .await?;
    if !members.iter().all(|member| ServerPolicy::update(&user, member)) {
        preview.conceal();
    }

    Ok(Json(preview))
}
