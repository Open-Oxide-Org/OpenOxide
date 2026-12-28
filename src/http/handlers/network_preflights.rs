use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::networks::network;
use crate::actions::wireguard;
use crate::http::dto::wireguard::PreflightNetwork;
use crate::models::User;
use crate::services::wireguard::preflight::Preflight;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path(id): Path<u64>,
    Valid(form): Valid<PreflightNetwork>,
) -> laravel::Result<Json<Preflight>> {
    let network = network(id).await?;
    let report = wireguard::preflight_server(&user, &network, form.server_id, form.listen_port).await?;

    Ok(Json(report))
}
