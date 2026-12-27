use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::container_files::{change, target};
use crate::http::dto::files::{FileChanged, UploadEntry, container_file_error};
use crate::models::User;
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Valid(form): Valid<UploadEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, server_id, &container).await?;

    let directory = RemotePath::parse(&form.directory_path).map_err(container_file_error)?;
    // The client's name only ever names a new file inside `directory`, never a path.
    let name = EntryName::parse(form.upload.client_name()).map_err(container_file_error)?;
    let bytes = form.upload.bytes().await?;
    let path = directory.join(&name).as_str().to_owned();
    let detail = format!("{path} ({} bytes)", bytes.len());
    change(
        user,
        target,
        "server.container_file_uploaded",
        detail,
        |fs| async move { files::upload(&fs, &directory, &name, &bytes).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}
