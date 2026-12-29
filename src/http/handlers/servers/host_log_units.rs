use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::host_logs::refusal;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::host_logs;

/// The units that have logs to read.
pub async fn index(Authenticated(user): Authenticated<User>, server: Server) -> laravel::Result<Json<Vec<String>>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    Ok(Json(host_logs::units(&server).await.map_err(refusal)?))
}
