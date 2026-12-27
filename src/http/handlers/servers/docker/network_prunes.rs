use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::{administered, detached, record};
use crate::http::dto::docker::{PrunableResource, PrunePreview, PruneResult, RunPrune, docker_error};
use crate::models::User;
use crate::services::server::docker::prune;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
) -> laravel::Result<Json<PrunePreview>> {
    let server = administered(&user, server_id).await?;
    let preview = prune::preview(&server, PrunableResource::Networks).await;
    Ok(Json(preview.map_err(docker_error)?))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
    Valid(form): Valid<RunPrune>,
) -> laravel::Result<Json<PruneResult>> {
    let server = administered(&user, server_id).await?;
    detached(async move {
        let pruned = prune::run(&server, PrunableResource::Networks, &form.ids).await;
        let (subject, error) = match &pruned {
            Ok(result) => (result.summary(), None),
            Err(failure) => (form.ids.join(", "), Some(failure.to_string())),
        };
        record(&user, &server, "server.docker_networks_pruned", &subject, error).await;
        Ok(Json(pruned.map_err(docker_error)?))
    })
    .await?
}
