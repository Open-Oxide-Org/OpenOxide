use laravel::auth::Authenticated;
use laravel::http::{Request, Response};
use laravel::prelude::*;

use crate::http::dto::files::FilePathQuery;
use crate::http::handlers::file_manager;
use crate::models::{Server, ServerPolicy, User};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<FilePathQuery>,
    request: Request,
) -> laravel::Result<Response> {
    user.authorize(ServerPolicy::administer, &server).await?;

    file_manager::download(server, query.file_path, query.inline, request).await
}
