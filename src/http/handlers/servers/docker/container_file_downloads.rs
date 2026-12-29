use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Request, Response};
use laravel::prelude::*;

use super::container_files::target;
use crate::http::dto::files::FilePathQuery;
use crate::http::handlers::file_manager;
use crate::models::User;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Query(query): Query<FilePathQuery>,
    request: Request,
) -> laravel::Result<Response> {
    let target = target(&user, server_id, &container).await?;

    file_manager::download(target, query.file_path, query.inline, request).await
}
