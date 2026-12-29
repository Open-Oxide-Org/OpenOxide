use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::{preview_prune, run_prune};
use crate::http::dto::docker::{PrunableResource, PrunePreview, PruneResult, RunPrune};
use crate::models::User;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
) -> laravel::Result<Json<PrunePreview>> {
    preview_prune(&user, server_id, PrunableResource::Networks).await
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path(server_id): Path<u64>,
    Valid(form): Valid<RunPrune>,
) -> laravel::Result<Json<PruneResult>> {
    let action = "server.docker_networks_pruned";
    run_prune(user, server_id, PrunableResource::Networks, action, form).await
}
