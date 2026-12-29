use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::container_files::target;
use crate::http::dto::files::{FileChanged, UploadEntry};
use crate::http::handlers::file_manager;
use crate::models::User;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Valid(form): Valid<UploadEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, server_id, &container).await?;

    file_manager::upload(user, target, "server.container_file_uploaded", form).await
}
