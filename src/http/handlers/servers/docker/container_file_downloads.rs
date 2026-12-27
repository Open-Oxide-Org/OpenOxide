use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::{Download, IntoResponse, Request, Response};
use laravel::prelude::*;
use os::dir::PinnedFailure;

use super::container_files::target;
use crate::http::dto::files::{FilePathQuery, container_file_error};
use crate::http::dto::preview::{PreviewType, inline_bytes, too_large};
use crate::models::User;
use crate::services::server::file_policy::RemotePath;
use crate::services::server::files;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Query(query): Query<FilePathQuery>,
    request: Request,
) -> laravel::Result<Response> {
    let target = target(&user, server_id, &container).await?;

    let path = RemotePath::parse(query.file_path.as_deref().unwrap_or_default()).map_err(container_file_error)?;
    let fs = target.open().await?;
    let name = path.split().map_or("download", |(_, name)| name);

    let preview = query.inline.unwrap_or(false).then(|| PreviewType::from_path(name));
    if let Some(kind) = preview.flatten() {
        let max = kind.max_bytes().min(files::MAX_DOWNLOAD_BYTES);
        let bytes = files::download_within(&fs, &path, max)
            .await
            .map_err(|error| match error.failure() {
                Some(PinnedFailure::TooLarge) => too_large(max),
                _ => container_file_error(error),
            })?;
        return Ok(inline_bytes(kind, name, bytes, request.headers()));
    }

    let bytes = files::download(&fs, &path).await.map_err(container_file_error)?;

    // Never a type the browser would render: the file is whatever the container holds.
    Ok(Download::new(name, bytes)
        .content_type("application/octet-stream")
        .into_response())
}
