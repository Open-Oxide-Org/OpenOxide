use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::packages::SearchPackages;
use crate::models::{Server, ServerPolicy, User};
use crate::services::package_control::{self, InstalledList};
use crate::services::server_inspection::Inspected;

pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(search): Query<SearchPackages>,
) -> laravel::Result<Json<Inspected<InstalledList>>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let query = search.query.unwrap_or_default();
    Ok(Json(match package_control::installed(&server, &query).await {
        Ok(report) => Inspected::Ready { report },
        Err(reason) => Inspected::Unavailable { reason },
    }))
}
