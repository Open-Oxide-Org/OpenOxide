use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, Query};
use laravel::prelude::*;
use serde_json::Value;

use super::{administered, audited};
use crate::http::dto::docker::{
    DockerChanged, DockerImage, DockerList, PullImage, RemoveImageQuery, docker_error, inspected,
};
use crate::models::User;
use crate::services::server::docker::{DockerObjectId, ImageReference, images};
use crate::services::server::inspection::Inspected;

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
) -> laravel::Result<Json<Inspected<DockerList<DockerImage>>>> {
    let server = administered(&user, server_id).await?;
    let read = images::list(&server).await.map(|items| DockerList { items });
    Ok(Json(inspected(read)?))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, image)): Path<(u64, String)>,
) -> laravel::Result<Json<Value>> {
    let server = administered(&user, server_id).await?;
    let id = DockerObjectId::parse(&image).map_err(docker_error)?;
    Ok(Json(images::inspect(&server, &id).await.map_err(docker_error)?))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
    Valid(form): Valid<PullImage>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let reference = ImageReference::parse(&form.reference).map_err(docker_error)?;
    let platform = form.platform.unwrap_or_default();
    let host = server.clone();
    audited(user, server, "server.docker_image_pulled", async move {
        let pulled = images::pull(&host, &reference, platform).await;
        let subject = reference.as_str().to_string();
        let message = format!("Pulled {subject}.");
        (subject, pulled.map(|()| message))
    })
    .await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((server_id, image)): Path<(u64, String)>,
    Query(query): Query<RemoveImageQuery>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let id = DockerObjectId::parse(&image).map_err(docker_error)?;
    let reference = query
        .reference
        .as_deref()
        .map(ImageReference::parse)
        .transpose()
        .map_err(docker_error)?;
    let host = server.clone();
    audited(user, server, "server.docker_image_removed", async move {
        let removed = images::remove(&host, &id, reference.as_ref()).await;
        let subject = reference.map_or_else(|| id.to_string(), |reference| reference.as_str().to_string());
        (subject, removed.map(|()| "Removed the image.".to_string()))
    })
    .await
}
