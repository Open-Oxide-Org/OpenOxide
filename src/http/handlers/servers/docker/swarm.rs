use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;

use super::administered;
use crate::http::dto::docker::{SwarmOverview, inspected};
use crate::models::User;
use crate::services::server::docker::swarm;
use crate::services::server::inspection::Inspected;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
) -> laravel::Result<Json<Inspected<SwarmOverview>>> {
    let server = administered(&user, server_id).await?;
    Ok(Json(inspected(swarm::overview(&server).await)?))
}

pub mod tasks {
    use axum::extract::Path;
    use laravel::auth::Authenticated;
    use laravel::http::Json;

    use super::super::administered;
    use crate::http::dto::docker::{DockerList, SwarmTask, docker_error, inspected};
    use crate::models::User;
    use crate::services::server::docker::{DockerObjectId, swarm};
    use crate::services::server::inspection::Inspected;

    pub async fn index(
        Authenticated(user): Authenticated<User>,
        Path((server_id, service)): Path<(u64, String)>,
    ) -> laravel::Result<Json<Inspected<DockerList<SwarmTask>>>> {
        let server = administered(&user, server_id).await?;
        let service = DockerObjectId::parse(&service).map_err(docker_error)?;
        let read = swarm::tasks(&server, &service).await;
        Ok(Json(inspected(read.map(|items| DockerList { items }))?))
    }
}

pub mod logs {
    use axum::extract::Path;
    use laravel::auth::Authenticated;
    use laravel::http::{Json, Query};

    use super::super::administered;
    use crate::http::dto::docker::{ContainerLogs, SwarmLogsQuery, docker_error, inspected};
    use crate::models::User;
    use crate::services::server::docker::{DockerObjectId, swarm};
    use crate::services::server::inspection::Inspected;

    pub async fn show(
        Authenticated(user): Authenticated<User>,
        Path((server_id, service)): Path<(u64, String)>,
        Query(query): Query<SwarmLogsQuery>,
    ) -> laravel::Result<Json<Inspected<ContainerLogs>>> {
        let server = administered(&user, server_id).await?;
        // `docker service logs` takes a task ID in the service's place.
        let target = DockerObjectId::parse(query.task.as_deref().unwrap_or(&service)).map_err(docker_error)?;
        let read = swarm::logs(&server, &target, query.tail.unwrap_or(swarm::DEFAULT_LOG_LINES)).await;
        Ok(Json(inspected(read.map(|logs| ContainerLogs { logs }))?))
    }
}
