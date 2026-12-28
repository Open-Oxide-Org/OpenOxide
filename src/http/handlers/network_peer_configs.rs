use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, header};
use laravel::prelude::*;

use super::networks::network;
use crate::actions::wireguard;
use crate::models::User;

/// A device's `.conf`. It carries the private key, so it is never cached.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((id, peer)): Path<(u64, u64)>,
) -> laravel::Result<impl IntoResponse> {
    let config = wireguard::device_config(&user, &network(id).await?, peer).await?;

    Ok(Json(config).with_header(header::CACHE_CONTROL, "no-store"))
}
