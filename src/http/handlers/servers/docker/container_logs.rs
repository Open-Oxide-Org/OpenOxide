use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, Query};

use super::administered;
use crate::http::dto::docker::{ContainerLogs, ContainerLogsQuery, docker_error, inspected};
use crate::models::User;
use crate::services::server::docker::{self, DockerObjectId, containers};
use crate::services::server::inspection::Inspected;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Query(query): Query<ContainerLogsQuery>,
) -> laravel::Result<Json<Inspected<ContainerLogs>>> {
    let server = administered(&user, server_id).await?;
    let id = DockerObjectId::parse(&container).map_err(docker_error)?;
    let read = async {
        let docker = docker::cli(&server, docker::LIST_TIMEOUT)?;
        let logs = containers::logs(&docker, &id, query.tail.unwrap_or(containers::DEFAULT_LOG_LINES)).await?;
        Ok(ContainerLogs { logs })
    }
    .await;
    Ok(Json(inspected(read)?))
}
