use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use serde_json::Value;

use super::{administered, audited};
use crate::http::dto::docker::{DockerChanged, DockerList, DockerVolume, StoreVolume, docker_error, inspected};
use crate::models::User;
use crate::services::server::docker::{DockerObjectId, volumes};
use crate::services::server::inspection::Inspected;

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
) -> laravel::Result<Json<Inspected<DockerList<DockerVolume>>>> {
    let server = administered(&user, server_id).await?;
    let read = volumes::list(&server).await.map(|items| DockerList { items });
    Ok(Json(inspected(read)?))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, volume)): Path<(u64, String)>,
) -> laravel::Result<Json<Value>> {
    let server = administered(&user, server_id).await?;
    let name = DockerObjectId::parse(&volume).map_err(docker_error)?;
    Ok(Json(volumes::inspect(&server, &name).await.map_err(docker_error)?))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
    Valid(form): Valid<StoreVolume>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let host = server.clone();
    audited(user, server, "server.docker_volume_created", async move {
        let created = volumes::create(&host, &form).await;
        let message = format!("Created {}.", form.name);
        (form.name.clone(), created.map(|()| message))
    })
    .await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((server_id, volume)): Path<(u64, String)>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let name = DockerObjectId::parse(&volume).map_err(docker_error)?;
    let host = server.clone();
    audited(user, server, "server.docker_volume_removed", async move {
        let removed = volumes::remove(&host, &name).await;
        (name.to_string(), removed.map(|()| "Removed the volume.".to_string()))
    })
    .await
}
