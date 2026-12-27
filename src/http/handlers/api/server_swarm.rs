use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use serde_json::Value;

use super::lookup;
use crate::http::handlers::servers::swarm;
use crate::models::User;

/// The stored snapshot, or 202 while the first one is being read.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<(StatusCode, Json<Value>)> {
    let server = lookup::server(&user, id).await?;
    swarm::show(Authenticated(user), server).await
}
