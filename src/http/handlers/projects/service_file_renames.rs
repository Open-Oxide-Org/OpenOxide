use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::service_files::{change, target};
use crate::http::dto::files::{ContainerFileQuery, FileChanged, RenameEntry, container_file_error};
use crate::models::{Service, User};
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
    Valid(form): Valid<RenameEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, service, &query).await?;

    let source = RemotePath::parse(&form.file_path).map_err(container_file_error)?;
    source.ensure_removable().map_err(container_file_error)?;
    let name = EntryName::parse(&form.new_name).map_err(container_file_error)?;
    let parent = source.split().map_or("/", |(parent, _)| parent);
    let renamed = RemotePath::parse(parent).map_err(container_file_error)?.join(&name);
    let path = renamed.as_str().to_owned();
    let detail = format!("{} to {path}", source.as_str());
    change(user, target, "service.file_renamed", detail, |fs| async move {
        files::rename(&fs, &source, &name).await
    })
    .await?;

    Ok(Json(FileChanged { path }))
}
