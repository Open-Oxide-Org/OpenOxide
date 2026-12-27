use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;

use super::administered;
use crate::http::dto::docker::{DockerUsage, docker_error};
use crate::models::User;
use crate::services::server::docker::usage;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
) -> laravel::Result<Json<DockerUsage>> {
    let server = administered(&user, server_id).await?;
    Ok(Json(usage::measure(&server).await.map_err(docker_error)?))
}
