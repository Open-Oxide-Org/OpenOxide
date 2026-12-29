use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::models::{Server, ServerPolicy, User};
use crate::services::server::systemd::{self, Text};

use super::systemd_units::{refusal, unit_name};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Path((_, unit)): Path<(u64, String)>,
) -> laravel::Result<Json<Text>> {
    user.authorize(ServerPolicy::administer, &server).await?;
    let unit = unit_name(&unit)?;

    Ok(Json(systemd::logs(&server, &unit).await.map_err(refusal)?))
}
