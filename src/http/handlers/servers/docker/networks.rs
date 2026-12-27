use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use serde_json::Value;

use super::{administered, audited};
use crate::http::dto::docker::{DockerChanged, DockerList, DockerNetwork, StoreNetwork, docker_error, inspected};
use crate::models::User;
use crate::services::server::docker::{DockerObjectId, networks};
use crate::services::server::inspection::Inspected;

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
) -> laravel::Result<Json<Inspected<DockerList<DockerNetwork>>>> {
    let server = administered(&user, server_id).await?;
    let read = networks::list(&server).await.map(|items| DockerList { items });
    Ok(Json(inspected(read)?))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, network)): Path<(u64, String)>,
) -> laravel::Result<Json<Value>> {
    let server = administered(&user, server_id).await?;
    let id = DockerObjectId::parse(&network).map_err(docker_error)?;
    Ok(Json(networks::inspect(&server, &id).await.map_err(docker_error)?))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
    Valid(form): Valid<StoreNetwork>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let host = server.clone();
    audited(user, server, "server.docker_network_created", async move {
        let created = networks::create(&host, &form).await;
        let message = format!("Created {}.", form.name);
        (form.name.clone(), created.map(|()| message))
    })
    .await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((server_id, network)): Path<(u64, String)>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let id = DockerObjectId::parse(&network).map_err(docker_error)?;
    let host = server.clone();
    audited(user, server, "server.docker_network_removed", async move {
        let mut subject = id.to_string();
        let removed = networks::remove(&host, &id, &mut subject).await;
        (subject, removed.map(|()| "Removed the network.".to_string()))
    })
    .await
}
