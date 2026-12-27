use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::container_files::{change, target};
use crate::http::dto::files::{FileChanged, StoreEntry, container_file_error};
use crate::models::User;
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, server_id, &container).await?;

    let directory = RemotePath::parse(&form.directory_path).map_err(container_file_error)?;
    let name = EntryName::parse(&form.file_name).map_err(container_file_error)?;
    let path = directory.join(&name).as_str().to_owned();
    change(
        user,
        target,
        "server.container_directory_created",
        path.clone(),
        |fs| async move { files::create_directory(&fs, &directory, &name).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}
