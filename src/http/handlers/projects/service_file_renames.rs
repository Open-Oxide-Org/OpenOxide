use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::service_files::target;
use crate::http::dto::files::{ContainerFileQuery, FileChanged, RenameEntry};
use crate::http::handlers::file_manager;
use crate::models::{Service, User};

pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
    Valid(form): Valid<RenameEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, service, &query).await?;

    file_manager::rename(user, target, "service.file_renamed", form).await
}
