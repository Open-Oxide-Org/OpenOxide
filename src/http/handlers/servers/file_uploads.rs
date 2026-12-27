use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::files::change;
use crate::http::dto::files::{FileChanged, UploadEntry, file_error};
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<UploadEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let directory = RemotePath::parse(&form.directory_path).map_err(file_error)?;
    // The client's name only ever names a new file inside `directory`, never a path.
    let name = EntryName::parse(form.upload.client_name()).map_err(file_error)?;
    let bytes = form.upload.bytes().await?;
    let path = directory.join(&name).as_str().to_owned();
    let detail = format!("{path} ({} bytes)", bytes.len());
    change(user, server, "server.file_uploaded", detail, |executor| async move {
        files::upload(&executor, &directory, &name, &bytes).await
    })
    .await?;

    Ok(Json(FileChanged { path }))
}
