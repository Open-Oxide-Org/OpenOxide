use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use super::networks::network;
use crate::actions::wireguard;
use crate::http::dto::wireguard::{Created, RemovePeer, StorePeer, UpdatePeer};
use crate::models::User;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path(id): Path<u64>,
    Valid(form): Valid<StorePeer>,
) -> laravel::Result<(StatusCode, Json<Created>)> {
    let peer = wireguard::add_peer(&user, &network(id).await?, &form).await?;

    Ok((StatusCode::CREATED, Json(Created { id: peer.id })))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Path((id, peer)): Path<(u64, u64)>,
    Valid(form): Valid<UpdatePeer>,
) -> laravel::Result<StatusCode> {
    wireguard::update_peer(&user, &network(id).await?, peer, &form).await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((id, peer)): Path<(u64, u64)>,
    Query(query): Query<RemovePeer>,
) -> laravel::Result<StatusCode> {
    wireguard::remove_peer(&user, &network(id).await?, peer, query.force == Some(1)).await?;

    Ok(StatusCode::NO_CONTENT)
}
