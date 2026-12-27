use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::files::change;
use crate::http::dto::files::{FileChanged, StoreEntry, file_error};
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let directory = RemotePath::parse(&form.directory_path).map_err(file_error)?;
    let name = EntryName::parse(&form.file_name).map_err(file_error)?;
    let path = directory.join(&name).as_str().to_owned();
    change(
        user,
        server,
        "server.directory_created",
        path.clone(),
        |executor| async move { files::create_directory(&executor, &directory, &name).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}
