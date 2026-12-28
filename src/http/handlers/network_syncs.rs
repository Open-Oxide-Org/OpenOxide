use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::StatusCode;

use super::networks::network;
use crate::actions::wireguard;
use crate::models::User;

pub async fn store(Authenticated(user): Authenticated<User>, Path(id): Path<u64>) -> laravel::Result<StatusCode> {
    wireguard::retry(&user, &network(id).await?).await?;

    Ok(StatusCode::ACCEPTED)
}
