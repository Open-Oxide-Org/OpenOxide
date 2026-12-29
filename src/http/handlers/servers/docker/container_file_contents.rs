use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::container_files::target;
use crate::http::dto::files::{FileContents, FilePathQuery, FileSaved, UpdateFileContent};
use crate::http::handlers::file_manager;
use crate::models::User;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FileContents>> {
    let target = target(&user, server_id, &container).await?;

    file_manager::contents(target, query.file_path).await
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Valid(form): Valid<UpdateFileContent>,
) -> laravel::Result<Json<FileSaved>> {
    let target = target(&user, server_id, &container).await?;

    file_manager::save(user, target, "server.container_file_updated", form).await
}
