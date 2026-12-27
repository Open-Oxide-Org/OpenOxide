use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use os::package::PackageName;

use crate::http::dto::errors::ApiError;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server;
use crate::services::server::inspection::Inspected;
use crate::services::server::packages::Removal;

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
        let executor = server::packages::executor(&server).await?;
        let manager = server::packages::support(&executor).await?;
        server::packages::preview_removal(&executor, manager, &name).await
    };
    Ok(Json(match preview.await {
        Ok(report) => Inspected::Ready { report },
        Err(reason) => Inspected::Unavailable { reason },
    }))
}
