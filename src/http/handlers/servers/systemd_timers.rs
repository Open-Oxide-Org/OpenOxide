use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::servers::UnitsQuery;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::inspection::Inspected;
use crate::services::server::systemd::{self, Timers};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<UnitsQuery>,
) -> laravel::Result<Json<Inspected<Timers>>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    Ok(Json(
        systemd::timers(&server, query.detail.map(Into::into).unwrap_or_default()).await,
    ))
}
