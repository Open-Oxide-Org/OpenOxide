use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::files::{FileChanged, UploadEntry};
use crate::http::handlers::file_manager;
use crate::models::{Server, ServerPolicy, User};

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<UploadEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    file_manager::upload(user, server, "server.file_uploaded", form).await
}
