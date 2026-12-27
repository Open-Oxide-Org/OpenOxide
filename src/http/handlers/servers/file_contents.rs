use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::files::change;
use crate::http::dto::files::{FileContents, FilePathQuery, FileSaved, UpdateFileContent, file_error};
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::file_policy::RemotePath;
use crate::services::server::files;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FileContents>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let path = RemotePath::parse(query.file_path.as_deref().unwrap_or_default()).map_err(file_error)?;
    let executor = files::connect(&server).await.map_err(file_error)?;
    let view = files::read(&executor, &path).await.map_err(file_error)?;

    Ok(Json(view.into()))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<UpdateFileContent>,
) -> laravel::Result<Json<FileSaved>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let path = RemotePath::parse(&form.file_path).map_err(file_error)?;
    path.ensure_writable().map_err(file_error)?;
    let text = form.file_text.unwrap_or_default();
    let expected = form.expected_sha256;
    let detail = format!("{} ({} bytes)", path.as_str(), text.len());
    let sha256 = change(user, server, "server.file_updated", detail, |executor| async move {
        files::save(&executor, &path, &expected, &text).await
    })
    .await?;

    Ok(Json(FileSaved { sha256 }))
}
