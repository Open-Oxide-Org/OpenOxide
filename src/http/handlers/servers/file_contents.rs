use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::files::{FileContents, FilePathQuery, FileSaved, UpdateFileContent};
use crate::http::handlers::file_manager;
use crate::models::{Server, ServerPolicy, User};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FileContents>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    file_manager::contents(server, query.file_path).await
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<UpdateFileContent>,
) -> laravel::Result<Json<FileSaved>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    file_manager::save(user, server, "server.file_updated", form).await
}
