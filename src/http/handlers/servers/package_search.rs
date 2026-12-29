use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use os::package::{PackageCandidate, PackageQuery};

use crate::http::dto::errors::ApiError;
use crate::http::dto::packages::FindPackages;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server;
use crate::services::server::inspection::Inspected;

/// Suggestions while a package name is typed, for those who may install it.
pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(find): Query<FindPackages>,
) -> laravel::Result<Json<Inspected<Vec<PackageCandidate>>>> {
    user.authorize(ServerPolicy::administer, &server).await?;
    let Some(query) = PackageQuery::parse(find.q.as_deref().unwrap_or_default()) else {
        return Err(ApiError::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_search",
            "Type at least two characters of a package name.",
        ));
    };

    Ok(Json(match server::packages::matches(&server, query).await {
        Ok(report) => Inspected::Ready { report },
        Err(reason) => Inspected::Unavailable { reason },
    }))
}
