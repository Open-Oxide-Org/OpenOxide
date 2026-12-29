use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::service_files::target;
use crate::http::dto::files::{ContainerFileQuery, FileChanged, StoreEntry};
use crate::http::handlers::file_manager;
use crate::models::{Service, User};

pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, service, &query).await?;

    file_manager::create_directory(user, target, "service.directory_created", form).await
}
