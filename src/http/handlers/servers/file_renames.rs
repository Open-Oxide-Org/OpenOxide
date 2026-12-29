use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::files::{FileChanged, RenameEntry};
use crate::http::handlers::file_manager;
use crate::models::{Server, ServerPolicy, User};

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<RenameEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    file_manager::rename(user, server, "server.file_renamed", form).await
}
