use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, Query};
use serde_json::Value;

use super::{administered, detached, record};
use crate::http::dto::docker::{
    ContainerOperation, DockerChanged, DockerContainer, DockerList, RemoveContainerQuery, docker_error, inspected,
};
use crate::models::{Server, User};
use crate::services::server::docker::{self, DockerObjectId, containers};
use crate::services::server::inspection::Inspected;

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
) -> laravel::Result<Json<Inspected<DockerList<DockerContainer>>>> {
    let server = administered(&user, server_id).await?;
    let read = async {
        let docker = docker::cli(&server, docker::LIST_TIMEOUT)?;
        let items = containers::list(&server, &docker).await?;
        Ok(DockerList { items })
    }
    .await;
    Ok(Json(inspected(read)?))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
) -> laravel::Result<Json<Value>> {
    let server = administered(&user, server_id).await?;
    let id = DockerObjectId::parse(&container).map_err(docker_error)?;
    let docker = docker::cli(&server, docker::LIST_TIMEOUT).map_err(docker_error)?;
    Ok(Json(containers::inspect(&docker, &id).await.map_err(docker_error)?))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Query(query): Query<RemoveContainerQuery>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let id = DockerObjectId::parse(&container).map_err(docker_error)?;
    let remove = Change::Remove {
        force: query.force.unwrap_or(false),
        volumes: query.volumes.unwrap_or(false),
    };
    change(user, server, id, remove).await
}

#[derive(Clone, Copy)]
pub(super) enum Change {
    Operate(ContainerOperation),
    Remove { force: bool, volumes: bool },
}

/// Looks the container up, runs one change on it and records how that went.
pub(super) async fn change(
    user: User,
    server: Server,
    id: DockerObjectId,
    change: Change,
) -> laravel::Result<Json<DockerChanged>> {
    let (action, done) = match change {
        Change::Operate(operation) => (operation.audit_action(), operation.done()),
        Change::Remove { .. } => ("server.docker_container_removed", "Removed"),
    };
    detached(async move {
        let mut name = id.to_string();
        let changed = async {
            let docker = docker::cli(&server, docker::CHANGE_TIMEOUT)?;
            let target = containers::find(&server, &docker, &id).await?;
            name.clone_from(&target.name);
            match change {
                Change::Operate(operation) => containers::operate(&docker, &target, operation).await,
                Change::Remove { force, volumes } => containers::remove(&docker, &target, force, volumes).await,
            }
        }
        .await;
        let error = changed.as_ref().err().map(ToString::to_string);
        record(&user, &server, action, &name, error).await;
        changed.map_err(docker_error)?;
        Ok(Json(DockerChanged {
            message: format!("{done} {name}."),
        }))
    })
    .await?
}
