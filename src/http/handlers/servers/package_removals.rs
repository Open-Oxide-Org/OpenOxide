use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use os::package::PackageName;

use crate::http::dto::errors::ApiError;
use crate::models::{Server, ServerPolicy, User};
use crate::services::package_control::{self, Removal};
use crate::services::server_inspection::Inspected;

/// What removing a package would take with it. Nothing is changed.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, name)): Path<(u64, String)>,
) -> laravel::Result<Json<Inspected<Removal>>> {
    let server = Server::query().find_or_fail(server_id).await?;
    user.authorize(ServerPolicy::administer, &server).await?;
    let Some(name) = PackageName::parse(&name) else {
        return Err(ApiError::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_package",
            "That is not a package name.",
        ));
    };

    let preview = async {
        let executor = package_control::executor(&server).await?;
        let manager = package_control::support(&executor).await?;
        package_control::preview_removal(&executor, manager, &name).await
    };
    Ok(Json(match preview.await {
        Ok(report) => Inspected::Ready { report },
        Err(reason) => Inspected::Unavailable { reason },
    }))
}
