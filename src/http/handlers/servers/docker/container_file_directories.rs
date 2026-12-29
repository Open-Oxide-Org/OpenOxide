use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::container_files::target;
use crate::http::dto::files::{FileChanged, StoreEntry};
use crate::http::handlers::file_manager;
use crate::models::User;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, server_id, &container).await?;

    file_manager::create_directory(user, target, "server.container_directory_created", form).await
}
