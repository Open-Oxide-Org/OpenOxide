//! Read-only Docker on a server: the dashboard's handlers, behind a workspace-scoped lookup. They
//! also require whoever asks to administer the server.

use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::lookup;
use crate::http::dto::docker::{DockerContainer, DockerImage, DockerList, DockerNetwork, DockerVolume};
use crate::http::handlers::servers::docker::{containers, images, networks, volumes};
use crate::models::User;
use crate::services::server::inspection::Inspected;

type Listing<T> = laravel::Result<Json<Inspected<DockerList<T>>>>;

pub async fn containers(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> Listing<DockerContainer> {
    lookup::server(&user, id).await?;
    containers::index(Authenticated(user), Path(id)).await
}

pub async fn images(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> Listing<DockerImage> {
    lookup::server(&user, id).await?;
    images::index(Authenticated(user), Path(id)).await
}

pub async fn volumes(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> Listing<DockerVolume> {
    lookup::server(&user, id).await?;
    volumes::index(Authenticated(user), Path(id)).await
}

pub async fn networks(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> Listing<DockerNetwork> {
    lookup::server(&user, id).await?;
    networks::index(Authenticated(user), Path(id)).await
}
