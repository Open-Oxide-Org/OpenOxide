use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::service_files::{change, target};
use crate::http::dto::files::{ContainerFileQuery, FileContents, FileSaved, UpdateFileContent, container_file_error};
use crate::models::{Service, User};
use crate::services::server::file_policy::RemotePath;
use crate::services::server::files;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
) -> laravel::Result<Json<FileContents>> {
    let target = target(&user, service, &query).await?;

    let path = RemotePath::parse(query.file_path.as_deref().unwrap_or_default()).map_err(container_file_error)?;
    let fs = target.open().await?;
    let view = files::read(&fs, &path).await.map_err(container_file_error)?;

    Ok(Json(view.into()))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
    Valid(form): Valid<UpdateFileContent>,
) -> laravel::Result<Json<FileSaved>> {
    let target = target(&user, service, &query).await?;

    let path = RemotePath::parse(&form.file_path).map_err(container_file_error)?;
    path.ensure_writable().map_err(container_file_error)?;
    let text = form.file_text.unwrap_or_default();
    let expected = form.expected_sha256;
    let detail = format!("{} ({} bytes)", path.as_str(), text.len());
    let sha256 = change(user, target, "service.file_updated", detail, |fs| async move {
        files::save(&fs, &path, &expected, &text).await
    })
    .await?;

    Ok(Json(FileSaved { sha256 }))
}
