use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::service_files::target;
use crate::http::dto::files::{ContainerFileQuery, FileContents, FileSaved, UpdateFileContent};
use crate::http::handlers::file_manager;
use crate::models::{Service, User};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
) -> laravel::Result<Json<FileContents>> {
    let target = target(&user, service, &query).await?;

    file_manager::contents(target, query.file_path).await
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
    Valid(form): Valid<UpdateFileContent>,
) -> laravel::Result<Json<FileSaved>> {
    let target = target(&user, service, &query).await?;

    file_manager::save(user, target, "service.file_updated", form).await
}
