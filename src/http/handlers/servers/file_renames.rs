use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::files::change;
use crate::http::dto::files::{FileChanged, RenameEntry, file_error};
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<RenameEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let source = RemotePath::parse(&form.file_path).map_err(file_error)?;
    source.ensure_removable().map_err(file_error)?;
    let name = EntryName::parse(&form.new_name).map_err(file_error)?;
    let parent = source.split().map_or("/", |(parent, _)| parent);
    let target = RemotePath::parse(parent).map_err(file_error)?.join(&name);
    let path = target.as_str().to_owned();
    let detail = format!("{} to {path}", source.as_str());
    change(user, server, "server.file_renamed", detail, |executor| async move {
        files::rename(&executor, &source, &name).await
    })
    .await?;

    Ok(Json(FileChanged { path }))
}
